use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tracing::{debug, info, warn};

use crate::relay::protocol::{ClientMessage, RelayOrderSide, SignedOrderPayload};
use crate::swap::engine::SwapEngine;
use crate::wallet::keystore::SwapRecord;

struct RestingOrderBundle {
    rec: SwapRecord,
    tru_key: Option<zeroize::Zeroizing<[u8; 32]>>,
    tru_addr: String,
    tru_pk_hex: String,
    base_key: Option<zeroize::Zeroizing<[u8; 32]>>,
    base_addr: String,
    sol_key: Option<zeroize::Zeroizing<[u8; 32]>>,
    sol_addr: String,
}

/// Minimum remaining order timelock accepted by the Relay (`validate_inputs.rs` 15-minute floor).
const MIN_RELAY_REMAINING_SECS: u64 = 900;

/// Refreshes `created_at` on active resting maker orders (step == 1 && status == 0)
/// synchronously on reconnect so an immediate `OrderbookSnapshot` reconciliation cannot
/// prune them before the background republish task dispatches `SubmitOrder`.
pub async fn refresh_resting_order_grace_timestamps(swap_engine: &Arc<SwapEngine>) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let mut v = swap_engine.vault.lock().await;
    if let Ok(mut recs) = v.load_records() {
        let mut modified = false;
        for r in &mut recs {
            if r.step == 1 && r.status == 0 {
                if (r.timelock > 0 && (r.timelock as u64) <= now.saturating_add(MIN_RELAY_REMAINING_SECS))
                    || r.tru_atoms == 0
                    || r.usdc_atomic == 0
                {
                    r.status = 2; // Expired / Cancelled
                    zeroize::Zeroize::zeroize(&mut r.secret);
                    modified = true;
                    continue;
                }
                if r.created_at != now {
                    r.created_at = now;
                    modified = true;
                }
            }
        }
        if modified {
            let _ = v.save_records(&recs);
        }
    }
}

/// Republishes active resting maker orders (step == 1 && status == 0) to the Relay upon reconnect.
pub async fn republish_resting_maker_orders(
    swap_engine: &Arc<SwapEngine>,
    outbound_tx: &mpsc::Sender<ClientMessage>,
    is_connected: &Arc<AtomicBool>,
) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    let resting_orders: Vec<RestingOrderBundle> = {
        let mut v = swap_engine.vault.lock().await;
        if let Ok(mut recs) = v.load_records() {
            let mut modified = false;
            let mut resting = Vec::new();
            for r in &mut recs {
                if r.step == 1 && r.status == 0 {
                    if (r.timelock > 0 && (r.timelock as u64) <= now.saturating_add(MIN_RELAY_REMAINING_SECS))
                        || r.tru_atoms == 0
                        || r.usdc_atomic == 0
                    {
                        r.status = 2; // Expired / Cancelled
                        zeroize::Zeroize::zeroize(&mut r.secret);
                        modified = true;
                        continue;
                    }
                    // Refresh created_at to now to reset relay reconcile grace timer (65s)
                    r.created_at = now;
                    modified = true;
                    resting.push(r.clone());
                }
            }
            if modified {
                let _ = v.save_records(&recs);
            }

            let mut bundles = Vec::with_capacity(resting.len());
            for r in resting {
                let (tru_key, tru_addr, tru_pk_hex) = match v.get_account_tru_key(r.account_index) {
                    Ok((k, a, pk)) => (Some(zeroize::Zeroizing::new(k)), a, hex::encode(pk)),
                    Err(_) => (None, String::new(), String::new()),
                };
                let (base_key, base_addr) = match v.get_account_base_key(r.account_index) {
                    Ok((k, a)) => (Some(zeroize::Zeroizing::new(k)), a),
                    Err(_) => (None, String::new()),
                };
                let (sol_key, sol_addr) = match v.get_account_solana_key(r.account_index) {
                    Ok((k, a)) => (Some(zeroize::Zeroizing::new(k)), a),
                    Err(_) => (None, String::new()),
                };
                bundles.push(RestingOrderBundle {
                    rec: r,
                    tru_key,
                    tru_addr,
                    tru_pk_hex,
                    base_key,
                    base_addr,
                    sol_key,
                    sol_addr,
                });
            }
            bundles
        } else {
            return;
        }
    };

    if resting_orders.is_empty() {
        return;
    }

    info!(
        "[RELAY-REPUBLISH] Reconnection active. Republishing {} resting maker order(s) to Relay mesh...",
        resting_orders.len()
    );

    for bundle in resting_orders {
        if !is_connected.load(Ordering::Relaxed) {
            debug!("[RELAY-REPUBLISH] Republish aborted: disconnected from relay");
            return;
        }

        let rec = &bundle.rec;
        let is_buy = rec.direction == 2;
        let is_solana = rec.is_solana();

        let side_enum = if is_buy {
            RelayOrderSide::BuyTru
        } else {
            RelayOrderSide::SellTru
        };

        let chain_str = if is_solana {
            "solana".to_string()
        } else {
            "base".to_string()
        };

        let order_id = hex::encode(rec.swap_id);
        let hash160_hex = hex::encode(rec.hash160);
        let amount_tru = crate::core::units::atoms_to_tru(rec.tru_atoms);
        let amount_usdc = crate::core::units::atomic_to_usdc(rec.usdc_atomic);
        let relay_dom = swap_engine.ctx.relay_domain().await;
        let counter_addr = if is_solana {
            bundle.sol_addr.as_str()
        } else {
            bundle.base_addr.as_str()
        };
        let canonical_msg = crate::relay::crypto::canonical_order_message(
            &order_id,
            side_enum.as_str(),
            &chain_str,
            amount_tru,
            amount_usdc,
            &hash160_hex,
            rec.timelock,
            &bundle.tru_addr,
            counter_addr,
            &relay_dom,
        );

        let sig_tru = bundle
            .tru_key
            .as_ref()
            .and_then(|tpk| crate::relay::crypto::sign_tru_message(&canonical_msg, tpk).ok());

        let sig_base = if !is_solana {
            bundle
                .base_key
                .as_ref()
                .and_then(|bpk| crate::relay::crypto::sign_personal_message(&canonical_msg, bpk).ok())
                .unwrap_or_default()
        } else {
            String::new()
        };

        let sig_solana = if is_solana {
            bundle
                .sol_key
                .as_ref()
                .and_then(|spk| crate::relay::crypto::sign_solana_message(&canonical_msg, spk.as_slice()).ok())
        } else {
            None
        };

        let payload = SignedOrderPayload {
            order_id: order_id.clone(),
            side: side_enum,
            amount_tru,
            amount_usdc,
            hash160_hex,
            timelock: rec.timelock,
            maker_tru_address: bundle.tru_addr.clone(),
            maker_tru_pubkey: if bundle.tru_pk_hex.is_empty() {
                None
            } else {
                Some(bundle.tru_pk_hex.clone())
            },
            maker_base_address: if !is_solana {
                bundle.base_addr.clone()
            } else {
                String::new()
            },
            maker_solana_address: if is_solana {
                Some(bundle.sol_addr.clone())
            } else {
                None
            },
            chain: chain_str,
            signature_base: sig_base,
            signature_solana: sig_solana,
            signature_tru: sig_tru,
            created_at: Some(rec.created_at),
        };

        info!(
            "[RELAY-REPUBLISH] Dispatched resting order 0x{} (acc {}) to relay ({:?} {:.4} TRU)",
            &order_id[..order_id.len().min(8)],
            rec.account_index,
            payload.side,
            payload.amount_tru
        );

        if let Err(e) = outbound_tx.send(ClientMessage::SubmitOrder(payload)).await {
            warn!("[RELAY-REPUBLISH] Failed to enqueue SubmitOrder: {}", e);
            return;
        }

        tokio::time::sleep(Duration::from_millis(550)).await;
    }
}
