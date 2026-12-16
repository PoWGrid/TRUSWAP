use tracing::info;

use super::types::{boxed_relay_err, RelayResult, RelayServerContext};
use crate::relay::crypto::{
    canonical_cancel_message, recover_personal_sign_address, recover_tru_address,
    verify_solana_signature,
};
use crate::relay::protocol::SignedCancelPayload;
use crate::relay::state::ORDER_RESERVATION_TTL_SECS;

fn norm_hex_id(raw: &str) -> String {
    let t = raw.trim();
    t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")).unwrap_or(t).to_lowercase()
}

/// Handles cancellation request signed by maker
pub async fn handle_cancel_order(
    ctx: &RelayServerContext,
    payload: SignedCancelPayload,
) -> RelayResult<()> {
    let clean_target_id = norm_hex_id(&payload.order_id);
    if clean_target_id.is_empty() {
        return Err(boxed_relay_err(
            "INVALID_ORDER_ID",
            "Order ID cannot be empty",
        ));
    }
    let orders_lock = ctx.orderbook.orders.read().await;
    let order_opt = orders_lock.get(&clean_target_id).cloned()
        .or_else(|| {
            orders_lock.values().find(|o| {
                norm_hex_id(&o.order_id) == clean_target_id
                    || norm_hex_id(&o.hash160_hex) == clean_target_id
            }).cloned()
        });
    drop(orders_lock);

    let order = match order_opt {
        Some(o) => o,
        None => {
            return Err(boxed_relay_err(
                "ORDER_NOT_FOUND",
                "Order does not exist or has already been filled/removed",
            ));
        }
    };

    if ctx.orderbook.is_onchain_confirmed(&order.hash160_hex).await
        || ctx.orderbook.is_onchain_confirmed(&order.order_id).await
    {
        return Err(boxed_relay_err(
            "ORDER_CONFIRMED_ONCHAIN",
            "Cannot cancel an order whose HTLC swap is already confirmed on-chain",
        ));
    }

    if order.is_matched {
        let is_active_res = {
            let res_lock = ctx.orderbook.matched_reservations.read().await;
            res_lock.get(&order.order_id).map(|(matched_at, _, _, _)| {
                std::time::Instant::now().duration_since(*matched_at) < std::time::Duration::from_secs(ORDER_RESERVATION_TTL_SECS)
            }).unwrap_or(false)
        };
        if is_active_res {
            return Err(boxed_relay_err(
                "ORDER_MATCHED",
                "Cannot cancel an order that is currently matched and executing a trade reservation",
            ));
        }
    }

    let mut verified = false;
    let domain = ctx.relay_domain();
    let canonical_tru_maker = crate::relay::crypto::normalize_to_tru_address(&order.maker_tru_address);

    // 1. First priority: TRU signature authorization (Primary protocol identity)
    if let Some(ref sig_tru) = payload.signature_tru {
        let clean_sig = sig_tru.trim();
        if !clean_sig.is_empty() && !canonical_tru_maker.is_empty() {
            let canon_order = canonical_cancel_message(&order.order_id, &canonical_tru_maker, &domain);
            let canon_payload = canonical_cancel_message(&payload.order_id, &canonical_tru_maker, &domain);
            let canon_clean = canonical_cancel_message(&clean_target_id, &canonical_tru_maker, &domain);
            let canon_raw = canonical_cancel_message(&order.order_id, order.maker_tru_address.trim(), &domain);
            if [
                &canon_order,
                &canon_payload,
                &canon_clean,
                &canon_raw,
            ]
            .iter()
            .any(|msg| recover_tru_address(msg, clean_sig).is_ok_and(|rec| rec == canonical_tru_maker))
            {
                verified = true;
                info!("[RELAY-CANCEL] Order {} verified by TRU maker signature {}", order.order_id, canonical_tru_maker);
            }
        }
    }

    let is_solana = order.chain.eq_ignore_ascii_case("solana");

    // 2. Second priority: Base EVM personal_sign authorization (strictly for Base orders)
    if !is_solana && !verified {
        let clean_sig = payload.signature_base.trim();
        let base_maker = order.maker_base_address.trim();
        if !clean_sig.is_empty() && !base_maker.is_empty() {
            let canon_order = canonical_cancel_message(&order.order_id, base_maker, &domain);
            let canon_payload = canonical_cancel_message(&payload.order_id, base_maker, &domain);
            let canon_clean = canonical_cancel_message(&clean_target_id, base_maker, &domain);
            let clean_base = norm_hex_id(base_maker);
            if [&canon_order, &canon_payload, &canon_clean].iter().any(|msg| {
                recover_personal_sign_address(msg, clean_sig)
                    .is_ok_and(|rec| norm_hex_id(&rec) == clean_base)
            }) {
                verified = true;
                info!("[RELAY-CANCEL] Order {} verified by EVM maker signature {}", order.order_id, base_maker);
            }
        }
    }

    // 3. Third priority: Solana Ed25519 authorization (strictly for Solana orders)
    if is_solana && !verified {
        if let Some(ref sig_sol) = payload.signature_solana {
            let clean_sig = sig_sol.trim();
            if !clean_sig.is_empty() {
                if let Some(sol_maker) = order.maker_solana_address.as_deref().map(|s| s.trim()).filter(|s| !s.is_empty()) {
                    let canon_order = canonical_cancel_message(&order.order_id, sol_maker, &domain);
                    let canon_payload = canonical_cancel_message(&payload.order_id, sol_maker, &domain);
                    let canon_clean = canonical_cancel_message(&clean_target_id, sol_maker, &domain);
                    if [&canon_order, &canon_payload, &canon_clean]
                        .iter()
                        .any(|msg| verify_solana_signature(msg, clean_sig, sol_maker).unwrap_or(false))
                    {
                        verified = true;
                        info!("[RELAY-CANCEL] Order {} verified by Solana maker signature {}", order.order_id, sol_maker);
                    }
                }
            }
        }
    }

    if !verified {
        return Err(boxed_relay_err(
            "UNAUTHORIZED",
            "Cancellation must be authorized with maker TRU, Solana or EVM cryptographic signature",
        ));
    }

    ctx.orderbook
        .try_cancel_order(&order.order_id, "Cancelled by maker")
        .await
        .map_err(|(code, msg)| boxed_relay_err(code, msg))?;
    info!("[RELAY-ORDERBOOK] Order {} successfully cancelled by maker", order.order_id);
    Ok(())
}

