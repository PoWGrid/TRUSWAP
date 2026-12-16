pub mod balance_check;
pub mod validate_inputs;
pub mod verify_sig;

use std::time::{SystemTime, UNIX_EPOCH};
use tracing::info;

use super::types::{boxed_relay_err, RelayResult, RelayServerContext};
use crate::relay::protocol::{RelayOrder, SignedOrderPayload};
use balance_check::validate_maker_balances;
use validate_inputs::validate_order_inputs;
use verify_sig::{verify_order_signature, VerifiedMakerAuth};

/// Validates and adds a new signed order to the orderbook
pub async fn handle_submit_order(
    ctx: &RelayServerContext,
    payload: SignedOrderPayload,
) -> RelayResult<()> {
    handle_submit_order_with_auth(ctx, payload).await.map(|_| ())
}

/// Validates and adds a signed order, returning which maker chain identities were verified.
/// When `session_id` is supplied and a valid signed republish hits `DUPLICATE_ORDER`,
/// the verified maker identities are still bound to the reconnected session.
pub async fn handle_submit_order_with_auth(
    ctx: &RelayServerContext,
    payload: SignedOrderPayload,
) -> RelayResult<VerifiedMakerAuth> {
    handle_submit_order_for_session(ctx, None, payload).await
}

pub async fn handle_submit_order_for_session(
    ctx: &RelayServerContext,
    session_id: Option<u64>,
    payload: SignedOrderPayload,
) -> RelayResult<VerifiedMakerAuth> {
    // 1. Validate format and domain constraints
    let validated = validate_order_inputs(ctx, &payload)?;

    // 2. Cryptographic signature verification (must happen before rate-limit state mutation)
    let relay_dom = ctx.relay_domain();
    let auth = verify_order_signature(&payload, validated.is_solana, &validated.clean_hash, &relay_dom)?;

    // 3. Anti-spam rate limiting keyed on verified spending-asset maker wallet
    let rate_limit_base = format!("0x{}", validated.clean_base);
    let rate_limit_key: &str = match payload.side {
        crate::relay::protocol::RelayOrderSide::SellTru => &validated.clean_maker_tru,
        crate::relay::protocol::RelayOrderSide::BuyTru if validated.is_solana => validated
            .clean_solana
            .as_deref()
            .unwrap_or(&validated.clean_maker_tru),
        crate::relay::protocol::RelayOrderSide::BuyTru => &rate_limit_base,
    };
    if let Err(reason) = ctx.guard.check_submission_rate(rate_limit_key) {
        return Err(boxed_relay_err("RATE_LIMITED", reason));
    }

    // Serialize concurrent submissions from the same maker asset wallet to eliminate TOCTOU balance over-allocation
    let lock_key = crate::relay::state::matching::maker_lock::maker_submit_lock_key(
        &payload.side,
        validated.is_solana,
        &payload.maker_tru_address,
        &payload.maker_base_address,
        payload.maker_solana_address.as_deref(),
    );
    let _submit_guard = ctx.orderbook.acquire_maker_submit_lock(&lock_key).await;

    // Reject submissions whose order_id or hash160 was already confirmed on-chain (prevents zombie resurrection).
    if ctx
        .orderbook
        .is_onchain_confirmed(&validated.clean_hash)
        .await
        || ctx
            .orderbook
            .is_onchain_confirmed(&payload.order_id)
            .await
    {
        return Err(boxed_relay_err(
            "ORDER_CONFIRMED_ONCHAIN",
            format!(
                "Order {} (hash160 0x{}) is already confirmed on-chain",
                payload.order_id, validated.clean_hash
            ),
        ));
    }

    // Reject duplicate order_id or hash160 before costly balance RPC checks.
    // P0-2 defense: only bind the reconnected session to the existing order if the authenticated
    // signer's verified TRU AND counter-chain identities match the existing order's maker!
    if ctx
        .orderbook
        .has_order_or_hash(&payload.order_id, &validated.clean_hash)
        .await
    {
        if let Some(sid) = session_id {
            let matched_existing_id: Option<String> = {
                let norm_id = crate::core::strip_0x_prefix(&payload.order_id).to_lowercase();
                let orders_lock = ctx.orderbook.orders.read().await;
                orders_lock.values().find(|o| {
                    crate::core::strip_0x_prefix(&o.order_id).eq_ignore_ascii_case(&norm_id)
                        || crate::core::strip_0x_prefix(&o.hash160_hex).eq_ignore_ascii_case(&validated.clean_hash)
                }).and_then(|existing| {
                    let existing_tru = crate::relay::crypto::normalize_to_tru_address(&existing.maker_tru_address);
                    let tru_matches = auth.tru && existing_tru == validated.clean_maker_tru;
                    let counter_matches = if validated.is_solana {
                        auth.solana
                            && existing.chain.eq_ignore_ascii_case("solana")
                            && existing.maker_solana_address.as_deref().map(str::trim)
                                == validated.clean_solana.as_deref()
                    } else {
                        let existing_base = crate::core::strip_0x_prefix(&existing.maker_base_address).to_lowercase();
                        auth.base
                            && existing.chain.eq_ignore_ascii_case("base")
                            && existing_base == validated.clean_base
                    };
                    (tru_matches && counter_matches).then(|| existing.order_id.clone())
                })
            };
            if let Some(existing_order_id) = matched_existing_id {
                let verified_base = if auth.base { payload.maker_base_address.as_str() } else { "" };
                let verified_tru = if auth.tru { payload.maker_tru_address.as_str() } else { "" };
                // Pass canonical `existing_order_id` (not untrusted duplicate payload.order_id) to avoid order_heartbeats leak.
                ctx.orderbook
                    .register_session_order(sid, &existing_order_id, verified_base, verified_tru)
                    .await;
                if auth.solana {
                    if let Some(ref sol) = payload.maker_solana_address {
                        ctx.orderbook.associate_session_maker_solana(sid, sol).await;
                    }
                }
                ctx.orderbook.touch_session(sid).await;
            }
        }
        return Err(boxed_relay_err(
            "DUPLICATE_ORDER",
            format!(
                "Order {} or hash160 is already active in the orderbook",
                payload.order_id
            ),
        ));
    }

    // 3. Pre-trade Balance Validation (Cumulative TRU & Base/Solana check across active orders)
    validate_maker_balances(ctx, &payload, validated.is_solana).await?;

    // 4. Store verified order into in-memory hot orderbook
    let now_sec = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    let price = payload.amount_usdc / payload.amount_tru;

    let (maker_tru_address, maker_tru_pubkey) = match crate::core::keys::resolve_and_bind_tru_pubkey(
        &payload.maker_tru_address,
        payload.maker_tru_pubkey.as_deref(),
    ) {
        Ok(res) => res,
        Err(msg) => {
            return Err(boxed_relay_err("INVALID_TRU_PUBKEY", msg));
        }
    };

    let formatted_base = if !validated.clean_base.is_empty() {
        format!("0x{}", validated.clean_base.to_lowercase())
    } else {
        payload.maker_base_address.clone()
    };

    let order = RelayOrder {
        order_id: payload.order_id,
        side: payload.side,
        amount_tru: payload.amount_tru,
        amount_usdc: payload.amount_usdc,
        price,
        hash160_hex: validated.clean_hash.to_lowercase(),
        timelock: payload.timelock,
        maker_tru_address,
        maker_tru_pubkey,
        maker_base_address: if !validated.is_solana {
            formatted_base
        } else {
            String::new()
        },
        maker_solana_address: validated.clean_solana,
        chain: if validated.is_solana {
            "solana".to_string()
        } else {
            "base".to_string()
        },
        created_at: now_sec,
        is_matched: false,
    };

    let accepted_id = order.order_id.clone();
    let accepted_side = order.side;
    let accepted_tru = order.amount_tru;
    let accepted_price = order.price;
    let accepted_maker = order.maker_base_address.clone();

    ctx.orderbook
        .try_add_order(order)
        .await
        .map_err(|msg| {
            let code = if msg.contains("already active") {
                "DUPLICATE_ORDER"
            } else {
                "ORDER_LIMIT_EXCEEDED"
            };
            boxed_relay_err(code, msg)
        })?;

    info!(
        "[RELAY-ORDERBOOK] Order {} accepted: {:?} {:.4} TRU @ {:.4} USDC (Maker: {})",
        accepted_id, accepted_side, accepted_tru, accepted_price, accepted_maker
    );

    Ok(auth)
}

