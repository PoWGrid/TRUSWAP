use std::sync::Arc;
use tokio::sync::{Mutex, RwLock};
use crate::swap::orderbook::Orderbook;
use crate::tru_p2p::scanner::BlockScanner;
use crate::tui::TuiManager;
use crate::wallet::keystore::EncryptedVault;
use crate::wallet::vault::TruLiteClient;
use super::sweep::sweep_claim;

/// Watches for Seller TRU lock on-chain (up to 6 confs), then autonomously sweeps TRU using secret.
#[allow(clippy::too_many_arguments)]
pub async fn watch_and_sweep(
    vault: Arc<Mutex<EncryptedVault>>,
    block_scanner: Arc<RwLock<Option<Arc<BlockScanner>>>>,
    tru_client: Arc<TruLiteClient>,
    orderbook: Arc<Orderbook>,
    tui: Arc<TuiManager>,
    active_sweep_guards: Arc<Mutex<std::collections::HashSet<String>>>,
    hash160: [u8; 20],
    secret: [u8; 32],
) {
    if hash160 == [0u8; 20] || secret == [0u8; 32] || crate::core::keys::hash160(&secret) != hash160 {
        return;
    }
    let hash_hex = hex::encode(hash160).to_lowercase();
    {
        let mut guards = active_sweep_guards.lock().await;
        if !guards.insert(hash_hex.clone()) {
            return;
        }
    }

    let guard_hash = hash_hex.clone();
    let guards_ref = active_sweep_guards.clone();
    let secret = zeroize::Zeroizing::new(secret);

    tokio::spawn(async move {
        struct SweepGuard {
            guards: Arc<Mutex<std::collections::HashSet<String>>>,
            hash: String,
        }
        impl Drop for SweepGuard {
            fn drop(&mut self) {
                let g = self.guards.clone();
                let h = self.hash.clone();
                tokio::spawn(async move {
                    let mut guards = g.lock().await;
                    guards.remove(&h);
                });
            }
        }
        let _guard = SweepGuard {
            guards: guards_ref,
            hash: guard_hash.clone(),
        };

        let mut last_confs = 0;
        let mut logged_detected = false;
        for _ in 0..600 {
            // Exit if settled or cancelled
            {
                let v = vault.lock().await;
                if let Ok(recs) = v.load_records() {
                    if recs
                        .iter()
                        .any(|r| r.hash160 == hash160 && (r.step >= 4 || r.status != 0))
                    {
                        break;
                    }
                }
            }

            if !logged_detected {
                let tru_tx = orderbook.get_tru_lock_tx(&hash_hex).await;
                let found_tx = if tru_tx.is_some() {
                    tru_tx
                } else if let Some(scanner) = block_scanner.read().await.as_ref() {
                    scanner.get_swap_txid(&hash_hex).await
                } else {
                    None
                };
                if let Some(ref tid) = found_tx {
                    logged_detected = true;
                    tui.log(format!(
                        "Seller TRU lock detected on chain! TXID: {} (Hash160: 0x{}...)",
                        tid,
                        &hash_hex[..8]
                    ))
                    .await;
                }
            }

            let expected_atoms = {
                let v = vault.lock().await;
                v.load_records()
                    .ok()
                    .and_then(|recs| {
                        recs.iter()
                            .find(|r| r.hash160 == hash160)
                            .map(|r| r.tru_atoms)
                    })
                    .unwrap_or(0)
            };
            let expected_atoms = if expected_atoms > 0 {
                expected_atoms
            } else if let Some(order) = orderbook.get_order_by_hash(&hash_hex).await {
                crate::core::units::tru_to_atoms(order.amount_tru).unwrap_or(0)
            } else {
                0
            };

            let (is_safe, confs) = crate::swap::tru::validator::TruValidator::validated_seller_swap_safety(
                &vault,
                &block_scanner,
                hash160,
                expected_atoms,
            )
            .await;

            if confs > last_confs && confs <= 6 {
                last_confs = confs;
                if !is_safe {
                    tui.log(format!(
                        "ConfirmationGuard (0x{}...): Seller TRU lock confirmed ({} / 6 blocks)...",
                        &hash_hex[..8],
                        confs
                    ))
                    .await;
                }
            }

            if is_safe {
                let min_tl = super::safe_claim_min_timelock(&orderbook, &hash_hex).await;
                match crate::swap::tru::validator::TruValidator::validate_seller_lock(
                    &vault,
                    &block_scanner,
                    hash160,
                    expected_atoms,
                    min_tl,
                )
                .await
                {
                    Ok(verified_swap) => {
                        tracing::info!(
                            "✓ [SECURITY DEFENSE] Seller TRU lock validated! Sweeping {:.4} TRU with secret (TXID: {}:{})...",
                            verified_swap.amount_tru, verified_swap.txid, verified_swap.vout
                        );
                        tui.log(format!(
                            "Seller TRU Finalized (6/6 SAFE, 0x{}...)! Sweeping TRU to vault using secret...",
                            &hash_hex[..8]
                        ))
                        .await;
                        match sweep_claim(
                            &vault,
                            &block_scanner,
                            &tru_client,
                            &orderbook,
                            &tui,
                            &hash_hex,
                            &*secret,
                        )
                        .await
                        {
                            Ok(txid) => {
                                tracing::info!(
                                    "[TRU-WATCH] Broadcast TRU claim TXID {} for 0x{}; keeping watcher active until on-chain confirmation.",
                                    txid, &hash_hex[..8]
                                );
                                // Do NOT mark status=1/step=4 on unconfirmed broadcast; wait and re-check
                                // `classify_buyer_spent_htlc` / vault record status on the next iteration.
                                tokio::time::sleep(std::time::Duration::from_secs(15)).await;
                            }
                            Err(e) => {
                                tracing::warn!("TRU sweep claim attempt failed: {}", e);
                                tui.log(format!(
                                    "Sweep TRU error (0x{}...): {}",
                                    &hash_hex[..8],
                                    e
                                ))
                                .await;
                            }
                        }
                    }
                    Err(e) => {
                        tracing::warn!(
                            "[SECURITY DEFENSE] Validation skipped for 0x{}: {}",
                            &hash_hex[..8],
                            e
                        );
                        if e.contains("Timelock expired or too short") {
                            tui.log(format!(
                                "[SECURITY DEFENSE] Aborting TRU sweep (0x{}...): {}. Keeping preimage secret for safe USDC refund.",
                                &hash_hex[..8],
                                e
                            ))
                            .await;
                            break;
                        }
                    }
                }
            }

            tokio::time::sleep(tokio::time::Duration::from_secs(5)).await;
        }
    });
}

