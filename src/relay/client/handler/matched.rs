use std::sync::Arc;
use tracing::{info, warn};

use crate::swap::engine::SwapEngine;
use crate::swap::orderbook::Orderbook;
use crate::tui::TuiManager;

#[allow(clippy::too_many_arguments)]
pub async fn handle_order_matched(
    order_id: String,
    taker_base: String,
    taker_solana: Option<String>,
    chain: String,
    taker_tru: String,
    taker_tru_pubkey: Option<String>,
    signature_base: Option<String>,
    signature_solana: Option<String>,
    signature_tru: Option<String>,
    orderbook: &Arc<Orderbook>,
    swap_engine: &Arc<SwapEngine>,
    tui: &Arc<TuiManager>,
    ui_events: &tokio::sync::broadcast::Sender<serde_json::Value>,
) {
    info!(
        "[RELAY-CLIENT-BG] OrderMatched: id={}, chain={}, taker_base={}, taker_sol={:?}, taker_tru={}, taker_pubkey={:?}, sig_base={:?}, sig_sol={:?}, sig_tru={:?}",
        order_id,
        chain,
        taker_base,
        taker_solana,
        taker_tru,
        taker_tru_pubkey,
        signature_base.as_deref().map(|s| super::safe_str_prefix(s, 8)),
        signature_solana.as_deref().map(|s| super::safe_str_prefix(s, 8)),
        signature_tru.as_deref().map(|s| super::safe_str_prefix(s, 8))
    );
    let canonical_tru = crate::relay::crypto::normalize_to_tru_address(&taker_tru);
    let expected_addr = crate::core::keys::tru_address_to_pkh(&canonical_tru).map(|_| canonical_tru.as_str());
    let verified_taker_pk = taker_tru_pubkey
        .as_deref()
        .and_then(|pk| crate::core::keys::validate_compressed_tru_pubkey_hex(pk, expected_addr))
        .or_else(|| crate::core::keys::validate_compressed_tru_pubkey_hex(&taker_tru, expected_addr));

    // Strictly verify taker signature via SwapEngine BEFORE committing taker info or logging to TUI
    let match_status = swap_engine
        .on_order_matched_status(
            &order_id,
            &canonical_tru,
            verified_taker_pk.as_deref(),
            &taker_base,
            taker_solana.as_deref(),
            signature_base.as_deref(),
            signature_solana.as_deref(),
            signature_tru.as_deref(),
        )
        .await;

    match match_status {
        crate::swap::matching::RelayMatchStatus::MakerStarted
        | crate::swap::matching::RelayMatchStatus::BroadcastVerified => {
            let id_short = super::safe_str_prefix(&order_id, 8);
            let taker_display = taker_solana.as_deref().unwrap_or(&taker_base);
            let counter_short = super::safe_str_prefix(taker_display, 8);
            if let Some(order) = orderbook.get_order_by_hash(&order_id).await {
                let h_short = super::safe_str_prefix(&order.hash160_hex, 8);
                tui.log(format!(
                    "Relay Match: {:.2} TRU ↔ {:.2} USDC (Order 0x{}... Hash160: 0x{}... taken by {} {})",
                    order.amount_tru, order.amount_usdc, id_short, h_short, chain, counter_short
                ))
                .await;
            } else {
                tui.log(format!(
                    "Relay Match: Order 0x{}... taken by {} {}",
                    id_short, chain, counter_short
                ))
                .await;
            }
            let eff_taker = if chain.to_lowercase() == "solana" {
                taker_solana.as_deref().unwrap_or(&taker_base)
            } else {
                &taker_base
            };
            orderbook.set_taker_base(&order_id, eff_taker).await;
            if let Some(order) = orderbook.get_order_by_hash(&order_id).await {
                orderbook
                    .set_taker_base(&order.hash160_hex, eff_taker)
                    .await;
                if let Some(ref sol) = taker_solana {
                    orderbook.set_taker_solana(&order.hash160_hex, sol).await;
                }
                if let Some(ref pk) = verified_taker_pk {
                    orderbook.set_taker_pubkey(&order.hash160_hex, pk).await;
                }
                orderbook.mark_matched(&order.hash160_hex).await;
            }
            if let Some(ref sol) = taker_solana {
                orderbook.set_taker_solana(&order_id, sol).await;
            }
            if let Some(ref pk) = verified_taker_pk {
                orderbook.set_taker_pubkey(&order_id, pk).await;
            }
            orderbook.mark_matched(&order_id).await;
            let _ = ui_events.send(serde_json::json!({
                "type": "order_matched",
                "data": {
                    "order_id": order_id,
                    "chain": chain,
                    "taker_base": taker_base,
                    "taker_solana": taker_solana,
                    "taker_tru": taker_tru,
                    "taker_tru_pubkey": verified_taker_pk,
                    "signature_base": signature_base,
                    "signature_solana": signature_solana,
                    "signature_tru": signature_tru,
                }
            }));
        }
        crate::swap::matching::RelayMatchStatus::NotApplicable => {}
        crate::swap::matching::RelayMatchStatus::Rejected => {
            warn!(
                "[RELAY-CLIENT-BG] OrderMatched for {} discarded: Cryptographic signature verification failed!",
                order_id
            );
        }
    }
}

