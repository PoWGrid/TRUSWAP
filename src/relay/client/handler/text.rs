use std::sync::Arc;
use tracing::{info, warn};

use crate::relay::protocol::{RelayBroadcastEvent, RelayOrderSide};
use crate::swap::engine::SwapEngine;
use crate::swap::orderbook::{OrderSide, Orderbook, UnifiedOrder};
use crate::tui::TuiManager;
use super::super::types::PendingOrderWaiters;
use super::matched::handle_order_matched;

pub async fn handle_text_frame(
    text: &str,
    orderbook: &Arc<Orderbook>,
    swap_engine: &Arc<SwapEngine>,
    tui: &Arc<TuiManager>,
    ui_events: &tokio::sync::broadcast::Sender<serde_json::Value>,
    pending_orders: &PendingOrderWaiters,
) {
    if let Ok(event) = serde_json::from_str::<RelayBroadcastEvent>(text) {
        match event {
            RelayBroadcastEvent::OrderMatched {
                order_id,
                taker_base,
                taker_solana,
                chain,
                taker_tru,
                taker_tru_pubkey,
                signature_base,
                signature_solana,
                signature_tru,
            } => {
                let clean_id = crate::core::strip_0x_prefix(&order_id).to_lowercase();
                let evt_tru = crate::relay::crypto::normalize_to_tru_address(&taker_tru);
                let take_key = format!("take:{}:{}", clean_id, evt_tru);
                {
                    let mut pending = pending_orders.write().await;
                    if let Some(ack_tx) = pending.remove(&take_key) {
                        let _ = ack_tx.send(Ok(()));
                    }
                }

                handle_order_matched(
                    order_id,
                    taker_base,
                    taker_solana,
                    chain,
                    taker_tru,
                    taker_tru_pubkey,
                    signature_base,
                    signature_solana,
                    signature_tru,
                    orderbook,
                    swap_engine,
                    tui,
                    ui_events,
                )
                .await;
            }
            RelayBroadcastEvent::OrderAdded(order) => {
                let order_id = order.order_id.clone();
                let clean_id = crate::core::strip_0x_prefix(&order_id).to_lowercase();
                let clean_hash = crate::core::strip_0x_prefix(&order.hash160_hex).to_lowercase();

                // Check if there is an in-flight submit order awaiting ACK
                {
                    let mut pending = pending_orders.write().await;
                    let submit_id_key = format!("submit:{}", clean_id);
                    let submit_hash_key = format!("submit:{}", clean_hash);
                    if let Some(ack_tx) = pending
                        .remove(&submit_id_key)
                        .or_else(|| pending.remove(&submit_hash_key))
                        .or_else(|| pending.remove(&clean_id))
                        .or_else(|| pending.remove(&clean_hash))
                    {
                        let _ = ack_tx.send(Ok(()));
                    }
                }

                let hash160_hex = order.hash160_hex.clone();
                let is_sol = order.chain.to_lowercase() == "solana";
                let src_chain = if is_sol { "TRUSwap-Relay-Solana".to_string() } else { "TRUSwap-Relay".to_string() };
                let cnt_chain = if is_sol { "solana".to_string() } else { "base".to_string() };

                orderbook.upsert_unified_order(UnifiedOrder {
                    id: order.order_id.clone(),
                    side: match order.side {
                        RelayOrderSide::SellTru => OrderSide::SellTruForBaseUsdc,
                        RelayOrderSide::BuyTru => OrderSide::BuyTruWithBaseUsdc,
                    },
                    amount_tru: order.amount_tru,
                    amount_usdc: order.amount_usdc,
                    hash160_hex,
                    timelock: order.timelock,
                    source_chain: src_chain,
                    is_active: !order.is_matched,
                    is_matched: order.is_matched,
                    maker_base_address: (!order.maker_base_address.trim().is_empty())
                        .then(|| order.maker_base_address.clone()),
                    maker_solana_address: order.maker_solana_address.clone(),
                    maker_tru_pubkey: order.maker_tru_pubkey.clone(),
                    taker_tru_pubkey: None,
                    taker_base_address: None,
                    taker_solana_address: None,
                    counter_chain: Some(cnt_chain.clone()),
                    chain: Some(cnt_chain),
                }).await;
                let _ = ui_events.send(serde_json::json!({
                    "type": "order_added",
                    "data": order,
                }));
            }
            RelayBroadcastEvent::Error { code, message } => {
                let msg_lower = message.to_lowercase();
                if code == "BACKUP_UPSERT_REJECTED"
                    || code == "BACKUP_FETCH_REJECTED"
                    || code == "HEARTBEAT_AUTH_FAILED"
                    || code == "UNSUPPORTED_FRAME"
                    || code == "STREAM_LAGGED"
                    || (code == "RATE_LIMITED" && msg_lower.contains("backup"))
                    || (code == "INVALID_JSON"
                        && (msg_lower.contains("upsertswapbackup")
                            || msg_lower.contains("fetchswapbackups")))
                {
                    tracing::debug!(
                        "[RELAY-CLIENT-BG] Ignoring background control error [{}]: {}",
                        code, message
                    );
                    return;
                }
                warn!("[RELAY-CLIENT-BG] Relay broadcast error [{}]: {}", code, message);
                let mut pending = pending_orders.write().await;
                let matched_key = pending
                    .keys()
                    .find(|k| {
                        let id_part = k
                            .strip_prefix("take:")
                            .or_else(|| k.strip_prefix("submit:"))
                            .or_else(|| k.strip_prefix("cancel:"))
                            .and_then(|rest| rest.split(':').next())
                            .unwrap_or(k.as_str());
                        msg_lower.contains(&id_part.to_lowercase())
                    })
                    .cloned();
                let is_non_background = code != "INVALID_JSON"
                    && !code.starts_with("BACKUP_")
                    && !code.starts_with("HEARTBEAT_");
                if let Some(k) = matched_key {
                    if let Some(tx) = pending.remove(&k) {
                        let _ = tx.send(Err(format!("[{}]: {}", code, message)));
                    }
                } else if pending.len() == 1 && is_non_background {
                    // If the error message explicitly references a DIFFERENT 32+ hex order ID/hash
                    // (e.g., from background republishing of an old resting order), never poison
                    // an unrelated in-flight SubmitOrder / TakeOrder / CancelOrder waiter.
                    let msg_mentions_other_id = message.split(|c: char| !c.is_ascii_hexdigit()).any(|tok| {
                        tok.len() >= 32
                    });
                    if !msg_mentions_other_id {
                        if let Some(single_k) = pending.keys().next().cloned() {
                            let code_matches_kind = if single_k.starts_with("take:") {
                                code != "DUPLICATE_ORDER"
                                    && code != "ORDER_LIMIT_EXCEEDED"
                                    && !code.starts_with("INSUFFICIENT_")
                            } else if single_k.starts_with("cancel:") {
                                code != "DUPLICATE_ORDER"
                                    && !code.starts_with("TAKER_")
                                    && !code.starts_with("INSUFFICIENT_")
                            } else {
                                true
                            };
                            if code_matches_kind {
                                if let Some(tx) = pending.remove(&single_k) {
                                    let _ = tx.send(Err(format!("[{}]: {}", code, message)));
                                }
                            }
                        }
                    }
                } else {
                    warn!(
                        "[RELAY-CLIENT-BG] Unattributed Relay error [{}]: {} across {} pending requests; preserving pending channels",
                        code, message, pending.len()
                    );
                }
            }
            RelayBroadcastEvent::OrderRemoved { order_id, reason } => {
                let clean_id = crate::core::strip_0x_prefix(&order_id).to_lowercase();
                let was_locally_requested = {
                    let mut pending = pending_orders.write().await;
                    let cancel_key = format!("cancel:{}", clean_id);
                    let p0 = pending.remove(&cancel_key);
                    let p1 = pending.remove(&clean_id);
                    let p2 = pending.remove(&order_id);
                    if let Some(ack_tx) = p0.or(p1).or(p2) {
                        let _ = ack_tx.send(Ok(()));
                        true
                    } else {
                        false
                    }
                };
                let reason_lower = reason.to_lowercase();
                let is_trade_progress = reason_lower.contains("locked")
                    || reason_lower.contains("settled")
                    || reason_lower.contains("matched")
                    || reason_lower.contains("trade_active");

                if is_trade_progress {
                    orderbook.mark_matched(&order_id).await;
                    orderbook.mark_matched(&clean_id).await;
                } else {
                    orderbook.cancel_order(&order_id).await;
                    orderbook.cancel_order(&clean_id).await;
                }

                // Release matching local vault reservation if any (ONLY for unmatched maker limit orders that were either locally requested or legitimate relay expiry)
                {
                    let is_legit_expiry = was_locally_requested
                        || reason_lower.contains("heartbeat")
                        || reason_lower.contains("maker disconnected")
                        || reason_lower.contains("stale")
                        || reason_lower.contains("expired")
                        || reason_lower.contains("cancelled_by_maker")
                        || reason_lower.contains("cancelled by maker")
                        || reason_lower.contains("insufficient")
                        || reason_lower.contains("utxo spent");

                    if is_legit_expiry && !is_trade_progress {
                        let mut vault_lock = swap_engine.vault.lock().await;
                        if let Ok(mut records) = vault_lock.load_records() {
                            let mut modified = false;
                            for r in &mut records {
                                let rec_id = hex::encode(r.swap_id).to_lowercase();
                                let rec_hash = hex::encode(r.hash160).to_lowercase();
                                if rec_id == clean_id || rec_hash == clean_id {
                                    // Protect active trades: ONLY cancel if still unmatched at step 1 and status 0
                                    if r.status == 0 && r.step == 1 {
                                        r.status = 2; // Cancelled / refunded / released
                                        zeroize::Zeroize::zeroize(&mut r.secret);
                                        modified = true;
                                    }
                                }
                            }
                            if modified {
                                let _ = vault_lock.save_records(&records);
                                info!("[RELAY-CLIENT] Released local vault reservation for removed order {}", clean_id);
                            }
                        }
                    } else if !is_legit_expiry {
                        tracing::warn!(
                            "[RELAY-CLIENT] Ignored unverified relay OrderRemoved for order {} (reason: {}) to protect local vault record",
                            clean_id, reason
                        );
                    }
                }

                let _ = ui_events.send(serde_json::json!({
                    "type": "order_removed",
                    "data": {
                        "order_id": order_id,
                        "reason": reason,
                    }
                }));
            }
            RelayBroadcastEvent::OrderbookSnapshot { orders, .. } => {
                orderbook.reconcile_relay_snapshot(&orders).await;

                for order in &orders {
                    let hash160_hex = order.hash160_hex.clone();
                    let is_sol = order.chain.to_lowercase() == "solana";
                    let src_chain = if is_sol { "TRUSwap-Relay-Solana".to_string() } else { "TRUSwap-Relay".to_string() };
                    let cnt_chain = if is_sol { "solana".to_string() } else { "base".to_string() };

                    orderbook.upsert_unified_order(UnifiedOrder {
                        id: order.order_id.clone(),
                        side: match order.side {
                            RelayOrderSide::SellTru => OrderSide::SellTruForBaseUsdc,
                            RelayOrderSide::BuyTru => OrderSide::BuyTruWithBaseUsdc,
                        },
                        amount_tru: order.amount_tru,
                        amount_usdc: order.amount_usdc,
                        hash160_hex,
                        timelock: order.timelock,
                        source_chain: src_chain,
                        is_active: !order.is_matched,
                        is_matched: order.is_matched,
                        maker_base_address: (!order.maker_base_address.trim().is_empty())
                        .then(|| order.maker_base_address.clone()),
                        maker_solana_address: order.maker_solana_address.clone(),
                        maker_tru_pubkey: order.maker_tru_pubkey.clone(),
                        taker_tru_pubkey: None,
                        taker_base_address: None,
                        taker_solana_address: None,
                        counter_chain: Some(cnt_chain.clone()),
                        chain: Some(cnt_chain),
                    }).await;
                }
                swap_engine.reconcile_orders_with_relay(&orders).await;
                let _ = ui_events.send(serde_json::json!({
                    "type": "orderbook_snapshot",
                    "data": orders,
                }));
            }
            RelayBroadcastEvent::SwapBackupsSnapshot { owner_address, entries } => {
                crate::relay::client::sync_backups::apply_backup_snapshot_to_engine(
                    &owner_address,
                    &entries,
                    swap_engine,
                    ui_events,
                )
                .await;
            }
            RelayBroadcastEvent::SwapBackupAck { .. } => {}
            _ => {}
        }
    }
}

