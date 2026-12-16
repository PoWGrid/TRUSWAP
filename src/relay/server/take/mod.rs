pub mod balance_check;
pub mod verify_sig;

use tracing::info;
use super::types::{boxed_relay_err, RelayResult, RelayServerContext};
use crate::relay::protocol::TakeOrderPayload;
use balance_check::verify_taker_balance;
use verify_sig::verify_taker_signature;

/// Handles order execution lock when a taker initiates a swap
pub async fn handle_take_order(
    ctx: &RelayServerContext,
    payload: TakeOrderPayload,
) -> RelayResult<()> {
    handle_take_order_inner(ctx, payload, None, false).await
}

/// Handles order execution lock with optional non-loopback client IP grief tracking.
pub async fn handle_take_order_with_ip(
    ctx: &RelayServerContext,
    payload: TakeOrderPayload,
    client_ip: Option<std::net::IpAddr>,
) -> RelayResult<()> {
    handle_take_order_inner(ctx, payload, client_ip, false).await
}

/// WebSocket-edge entrypoint enforcing per-wallet take rate limits only AFTER cryptographic signature verification.
pub async fn handle_take_order_ws(
    ctx: &RelayServerContext,
    payload: TakeOrderPayload,
    client_ip: Option<std::net::IpAddr>,
) -> RelayResult<()> {
    handle_take_order_inner(ctx, payload, client_ip, true).await
}

fn canonical_ecdsa_rs_hex(sig_opt: Option<&str>) -> String {
    let raw = sig_opt.unwrap_or("").trim();
    let clean = raw
        .strip_prefix("0x")
        .or_else(|| raw.strip_prefix("0X"))
        .unwrap_or(raw);
    // Strip recovery-id `v` byte (last 2 hex chars of 65-byte compact sig) so `v` variants
    // (0/1 vs 27/28 vs 31/32) always produce the exact same canonical fingerprint.
    if clean.len() == 130 && clean.bytes().all(|b| b.is_ascii_hexdigit()) {
        clean[..128].to_ascii_lowercase()
    } else {
        clean.to_ascii_lowercase()
    }
}

fn compute_take_sig_fingerprint(
    payload: &TakeOrderPayload,
    is_order_solana: bool,
    canonical_taker_tru: &str,
    canonical_counter: &str,
) -> [u8; 32] {
    let oid = payload.order_id.trim();
    let clean_oid = oid
        .strip_prefix("0x")
        .or_else(|| oid.strip_prefix("0X"))
        .unwrap_or(oid)
        .to_ascii_lowercase();
    let counter_sig = if is_order_solana {
        payload.signature_solana.as_deref().unwrap_or("").trim().to_string()
    } else {
        canonical_ecdsa_rs_hex(payload.signature_base.as_deref())
    };
    let s_tru = canonical_ecdsa_rs_hex(payload.signature_tru.as_deref());
    let preimage = format!(
        "take_sig_v2|{}|{}|{}|{}|{}|{}",
        clean_oid,
        if is_order_solana { "solana" } else { "base" },
        canonical_taker_tru,
        canonical_counter,
        counter_sig,
        s_tru
    );
    crate::core::keys::sha256(preimage.as_bytes())
}

async fn handle_take_order_inner(
    ctx: &RelayServerContext,
    payload: TakeOrderPayload,
    client_ip: Option<std::net::IpAddr>,
    enforce_wallet_rate_limit: bool,
) -> RelayResult<()> {
    if let Some(remaining_secs) = ctx.orderbook.is_ip_penalized(client_ip).await {
        let minutes = remaining_secs.div_ceil(60);
        return Err(boxed_relay_err(
            "TAKER_PENALIZED",
            format!(
                "Client IP temporarily throttled for repeated abandoned trade reservations. Cooldown remaining: {}s (~{} min).",
                remaining_secs, minutes
            ),
        ));
    }
    // 1. Retrieve order to check side and required amounts
    let order_opt = {
        let orders_lock = ctx.orderbook.orders.read().await;
        orders_lock.get(&payload.order_id).cloned()
    };

    let order = match order_opt {
        Some(o) => o,
        None => {
            return Err(boxed_relay_err(
                "ORDER_NOT_FOUND",
                "Order does not exist or has already been removed",
            ));
        }
    };

    if order.is_matched {
        return Err(boxed_relay_err(
            "ORDER_ALREADY_MATCHED",
            "Order is already matched or pending execution",
        ));
    }

    let now_sec = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    if order.timelock > 0 && (order.timelock as u64) <= now_sec.saturating_add(900) {
        return Err(boxed_relay_err(
            "ORDER_EXPIRED",
            "Order timelock has expired or has less than 15 minutes remaining",
        ));
    }

    // Anti-Griefing Defense: Check if taker is penalized for abandoning a prior reservation
    if let Some(remaining_secs) = ctx
        .orderbook
        .is_taker_penalized(
            &payload.taker_base_address,
            payload.taker_solana_address.as_deref(),
            &payload.taker_tru_address,
        )
        .await
    {
        let minutes = remaining_secs.div_ceil(60);
        return Err(boxed_relay_err(
            "TAKER_PENALIZED",
            format!(
                "Taker address is penalized for abandoning a prior trade reservation. Cooldown remaining: {}s (~{} min; 120s anti-griefing cooldown).",
                remaining_secs, minutes
            ),
        ));
    }

    // 2. Cryptographic signature verification using canonical TRU address
    let canonical_taker_tru = crate::relay::crypto::normalize_to_tru_address(&payload.taker_tru_address);
    let relay_dom = ctx.relay_domain();
    let taker_auth = verify_taker_signature(&order, &payload, &canonical_taker_tru, &relay_dom)?;

    // Anti-Wash-Trading / Self-Trade Prevention: maker cannot take their own order
    let is_order_solana = order.chain.eq_ignore_ascii_case("solana");
    let norm_base_addr = if is_order_solana {
        payload.taker_base_address.trim().to_string()
    } else {
        verify_sig::normalize_base_addr(&payload.taker_base_address)
    };

    // Enforce per-wallet take cooldown only AFTER cryptographic verification (prevents unauthenticated rate-limit poisoning)
    if enforce_wallet_rate_limit {
        if taker_auth.base {
            if let Err(reason) = ctx.guard.check_take_rate(&norm_base_addr) {
                return Err(boxed_relay_err("RATE_LIMIT_EXCEEDED", reason));
            }
        }
        if taker_auth.solana {
            if let Some(sol) = payload.taker_solana_address.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                if let Err(reason) = ctx.guard.check_take_rate(sol) {
                    return Err(boxed_relay_err("RATE_LIMIT_EXCEEDED", reason));
                }
            }
        }
        if taker_auth.tru {
            if let Err(reason) = ctx.guard.check_take_rate(&canonical_taker_tru) {
                return Err(boxed_relay_err("RATE_LIMIT_EXCEEDED", reason));
            }
        }
    }
    let is_self_trade = if is_order_solana {
        payload
            .taker_solana_address
            .as_deref()
            .map(|s| s.trim())
            == order.maker_solana_address.as_deref().map(|s| s.trim())
            || canonical_taker_tru
                == crate::relay::crypto::normalize_to_tru_address(&order.maker_tru_address)
    } else {
        norm_base_addr == verify_sig::normalize_base_addr(&order.maker_base_address)
            || canonical_taker_tru
                == crate::relay::crypto::normalize_to_tru_address(&order.maker_tru_address)
    };
    if is_self_trade {
        return Err(boxed_relay_err(
            "SELF_TRADE_PROHIBITED",
            "Cannot take your own order: maker and taker addresses cannot be identical",
        ));
    }

    // 3. Address format validation
    if !is_order_solana {
        let b = norm_base_addr.strip_prefix("0x").unwrap_or(&norm_base_addr);
        let usdc_norm = verify_sig::normalize_base_addr(&ctx.base_watcher.usdc_contract);
        let usdc_clean = usdc_norm.strip_prefix("0x").unwrap_or(&usdc_norm);
        if b.len() != 40 || b.chars().all(|c| c == '0') || hex::decode(b).is_err() || b.eq_ignore_ascii_case(usdc_clean) {
            return Err(boxed_relay_err(
                "INVALID_BASE_ADDRESS",
                "taker_base_address must be a valid non-zero 20-byte (40-hex) user EVM address, not the token contract",
            ));
        }
    } else {
        let sol_addr = payload
            .taker_solana_address
            .as_deref()
            .map(|s| s.trim())
            .unwrap_or("");
        let decoded = crate::core::keys::base58_decode(sol_addr);
        if sol_addr.len() < 32
            || sol_addr.len() > 44
            || decoded.as_ref().map(|b| b.len() != 32 || b.iter().all(|&x| x == 0)).unwrap_or(true)
            || sol_addr == ctx.solana_watcher.program_id
            || sol_addr == ctx.solana_watcher.usdc_mint
            || sol_addr == crate::chains::solana::types::TOKEN_PROGRAM_ID_B58
            || sol_addr == crate::chains::solana::types::ASSOCIATED_TOKEN_PROGRAM_ID_B58
            || sol_addr == crate::chains::solana::types::SYSTEM_PROGRAM_ID_B58
        {
            return Err(boxed_relay_err(
                "INVALID_SOLANA_ADDRESS",
                "taker_solana_address must be a valid non-zero 32-byte Base58 user wallet address, not a program or mint",
            ));
        }
    }

    if !crate::core::script::is_valid_tru_destination(&canonical_taker_tru) {
        return Err(boxed_relay_err(
            "INVALID_TRU_ADDRESS",
            "Invalid TRU address or quantum descriptor format",
        ));
    }

    let taker_tru_address = canonical_taker_tru;

    // 4. Validate and bind TRU pubkey before reserving tentative allocation
    let (_bound_tru, taker_pubkey_opt) = match crate::core::keys::resolve_and_bind_tru_pubkey(
        &payload.taker_tru_address,
        payload.taker_tru_pubkey.as_deref(),
    ) {
        Ok(res) => res,
        Err(msg) => {
            return Err(boxed_relay_err("INVALID_TRU_PUBKEY", msg));
        }
    };

    // 5. Serialize Submit + Take operations spending this same wallet asset, then reserve tentative allocation
    let asset_lock_key = crate::relay::state::matching::maker_lock::taker_asset_lock_key(
        &order.side,
        order.chain.eq_ignore_ascii_case("solana"),
        &taker_tru_address,
        &norm_base_addr,
        payload.taker_solana_address.as_deref(),
    );
    let _asset_guard = ctx.orderbook.acquire_maker_submit_lock(&asset_lock_key).await;
    let canonical_counter = if is_order_solana {
        payload.taker_solana_address.as_deref().map(str::trim).unwrap_or("")
    } else {
        norm_base_addr.as_str()
    };
    let take_sig_fp = compute_take_sig_fingerprint(
        &payload,
        is_order_solana,
        &taker_tru_address,
        canonical_counter,
    );

    // Re-check order state & remaining timelock inside per-wallet lock
    {
        let now_recheck = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let orders_lock = ctx.orderbook.orders.read().await;
        match orders_lock.get(&order.order_id) {
            None => {
                return Err(boxed_relay_err(
                    "ORDER_NOT_FOUND",
                    "Order does not exist or has already been removed",
                ));
            }
            Some(current) if current.is_matched => {
                return Err(boxed_relay_err(
                    "ORDER_ALREADY_MATCHED",
                    "Order is already matched or pending execution",
                ));
            }
            Some(current) if current.timelock > 0 && (current.timelock as u64) <= now_recheck.saturating_add(900) => {
                return Err(boxed_relay_err(
                    "ORDER_EXPIRED",
                    "Order timelock has expired or has less than 15 minutes remaining",
                ));
            }
            _ => {}
        }
    }
    if ctx.orderbook.is_take_sig_consumed(&take_sig_fp).await {
        return Err(boxed_relay_err(
            "REPLAYED_TAKER_SIGNATURE",
            "TakeOrder signatures cannot be reused; sign a fresh take request",
        ));
    }

    let amount_atoms = crate::core::units::tru_to_atoms(order.amount_tru).unwrap_or(0);
    ctx.orderbook
        .reserve_tentative_allocation(
            &order.order_id,
            &order.side,
            &order.chain,
            &norm_base_addr,
            payload.taker_solana_address.as_deref(),
            &taker_tru_address,
            order.amount_usdc,
            amount_atoms,
        )
        .await;

    let execution_result = async {
        verify_taker_balance(ctx, &order, &payload, &taker_tru_address).await?;

        ctx.orderbook
            .match_order(
                &order.order_id,
                &norm_base_addr,
                payload.taker_solana_address.as_deref(),
                &order.chain,
                &taker_tru_address,
                taker_pubkey_opt.as_deref(),
                payload.signature_base.as_deref(),
                payload.signature_solana.as_deref(),
                payload.signature_tru.as_deref(),
            )
            .await
            .map_err(|e| boxed_relay_err("MATCH_FAILED", e))
    }
    .await;

    match execution_result {
        Ok(matched_order) => {
            ctx.orderbook.record_consumed_take_sig(take_sig_fp).await;
            ctx.orderbook
                .record_verified_taker_penalty_scope(
                    &matched_order.order_id,
                    (taker_auth.base, taker_auth.solana, taker_auth.tru),
                )
                .await;
            ctx.orderbook
                .record_reservation_ip(&matched_order.order_id, client_ip)
                .await;
            info!(
                "[RELAY-MATCH] Order {} locked for swap: Taker Base {}, Taker TRU {}, Taker Pubkey {:?}",
                matched_order.order_id, norm_base_addr, taker_tru_address, taker_pubkey_opt
            );
            Ok(())
        }
        Err(err) => {
            ctx.orderbook
                .release_tentative_allocation(
                    &order.order_id,
                    &order.side,
                    &order.chain,
                    &norm_base_addr,
                    payload.taker_solana_address.as_deref(),
                    &taker_tru_address,
                )
                .await;
            Err(err)
        }
    }
}
