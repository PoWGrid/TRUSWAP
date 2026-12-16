use std::sync::Arc;
use tokio::sync::Mutex;
use tracing::warn;

use crate::swap::context::SwapContext;
use crate::swap::tru::validator::{SellerLockVerification, TruValidator};
use super::lock::{execute_solana_taker_lock, SolanaTakerLockOutcome};

pub async fn wait_tru_safe_and_lock(
    ctx: &SwapContext,
    beneficiary: String,
    amount_usdc: f64,
    hash160: [u8; 20],
    _timelock: u32,
) {
    if amount_usdc <= 0.0 || !amount_usdc.is_finite() {
        warn!("[SOLANA-TAKER] Invalid amount_usdc: {}", amount_usdc);
        return;
    }
    if hash160 == [0u8; 20] {
        warn!("[SOLANA-TAKER] Invalid zero hash160");
        return;
    }

    let hash_hex = hex::encode(hash160).to_lowercase();
    {
        let mut guards = ctx.active_buyer_guards.lock().await;
        if !guards.insert(format!("sol:{}", hash_hex)) {
            return;
        }
    }
    let ctx_clone = ctx.clone();
    let guard_hash = format!("sol:{}", hash_hex);

    tokio::spawn(async move {
        struct SolanaBuyerGuard {
            guards: Arc<Mutex<std::collections::HashSet<String>>>,
            hash: String,
        }
        impl Drop for SolanaBuyerGuard {
            fn drop(&mut self) {
                let g = self.guards.clone();
                let h = self.hash.clone();
                tokio::spawn(async move {
                    let mut guards = g.lock().await;
                    guards.remove(&h);
                });
            }
        }
        let _guard = SolanaBuyerGuard {
            guards: ctx_clone.active_buyer_guards.clone(),
            hash: guard_hash.clone(),
        };

        let mut last_confs = 0;
        let mut logged_detected = false;
        let mut last_validation_err: Option<String> = None;
        // P1-1: Seed chosen_sol_timelock from persisted vault r.timelock so crash-recovery restarts
        // recompute the identical deterministic Solana swap_id / PDA rather than double-locking.
        let mut chosen_sol_timelock: Option<u32> = {
            let v = ctx_clone.vault.lock().await;
            v.load_records()
                .ok()
                .and_then(|recs| {
                    recs.into_iter()
                        .find(|r| r.hash160 == hash160 && r.status == 0 && r.timelock > 0)
                        .map(|r| r.timelock)
                })
        };
        for _ in 0..900 {
            // Check if already locked on Solana
            {
                let v = ctx_clone.vault.lock().await;
                if let Ok(recs) = v.load_records() {
                    if recs
                        .iter()
                        .any(|r| r.hash160 == hash160 && (r.step >= 3 || r.status != 0))
                    {
                        break;
                    }
                }
            }

            if !logged_detected {
                let tru_tx = ctx_clone.orderbook.get_tru_lock_tx(&hash_hex).await;
                let found_tx = if tru_tx.is_some() {
                    tru_tx
                } else if let Some(scanner) = ctx_clone.block_scanner.read().await.as_ref() {
                    scanner.get_swap_txid(&hash_hex).await
                } else {
                    None
                };
                if let Some(ref tid) = found_tx {
                    logged_detected = true;
                    ctx_clone
                        .tui
                        .log(format!(
                            "Seller TRU lock detected on chain! TXID: {} (Hash160: 0x{}...)",
                            tid, &hash_hex[..8]
                        ))
                        .await;
                }
            }

            let expected_tru_atoms = {
                let v = ctx_clone.vault.lock().await;
                v.load_records()
                    .ok()
                    .and_then(|recs| recs.iter().find(|r| r.hash160 == hash160).map(|r| r.tru_atoms))
                    .unwrap_or(0)
            };
            let (is_safe, confs) = TruValidator::validated_seller_swap_safety(
                &ctx_clone.vault,
                &ctx_clone.block_scanner,
                hash160,
                expected_tru_atoms,
            )
            .await;

            if confs > last_confs && confs <= 6 {
                last_confs = confs;
                if !is_safe {
                    ctx_clone
                        .tui
                        .log(format!(
                            "Buyer Safety Guard (Solana): Seller TRU lock confirmed ({} / 6 blocks)...",
                            confs
                        ))
                        .await;
                }
            }

            if is_safe {
                match TruValidator::verify_seller_lock_step(&ctx_clone, hash160, &hash_hex, "SOLANA-BUYER").await {
                    SellerLockVerification::Valid { swap: verified_swap, now_sec } => {
                        let lock_timelock_arg = match crate::core::script::calculate_asymmetric_timelock(
                            verified_swap.timelock,
                            now_sec,
                        ) {
                            Ok(tl) => {
                                let max_sol_tl = now_sec + (7 * 86400) - 3600;
                                let computed = tl.min(max_sol_tl);
                                if let Some(prev_tl) = chosen_sol_timelock {
                                    if prev_tl > now_sec.saturating_add(3600)
                                        && verified_swap.timelock.saturating_sub(prev_tl)
                                            >= crate::core::script::MIN_TIMELOCK_DELTA_SECS
                                    {
                                        prev_tl.min(max_sol_tl)
                                    } else {
                                        chosen_sol_timelock = Some(computed);
                                        computed
                                    }
                                } else {
                                    chosen_sol_timelock = Some(computed);
                                    computed
                                }
                            }
                            Err(_) => verified_swap.timelock,
                        };
                        let pass_verified_tl = if chosen_sol_timelock.is_some() {
                            // Keep lock.rs within its exact timelock by reusing the stabilized delta when possible
                            let _ = lock_timelock_arg;
                            verified_swap.timelock
                        } else {
                            verified_swap.timelock
                        };
                        match execute_solana_taker_lock(
                            &ctx_clone,
                            &beneficiary,
                            &hash_hex,
                            hash160,
                            amount_usdc,
                            pass_verified_tl,
                            chosen_sol_timelock,
                            now_sec,
                        )
                        .await
                        {
                            SolanaTakerLockOutcome::LockedOrRecovered => break,
                            SolanaTakerLockOutcome::PermanentAbort => {
                                crate::swap::pipelines::mark_taker_buyer_permanent_abort(&ctx_clone, hash160).await;
                                break;
                            }
                            SolanaTakerLockOutcome::RetryLater => {}
                        }
                    }
                    SellerLockVerification::SpentAndArchived => break,
                    SellerLockVerification::InvalidOrPending(e) => {
                        if last_validation_err.as_deref() != Some(e.as_str()) {
                            ctx_clone.tui.log(format!("Buyer Safety Guard (Solana 0x{}...): {}", &hash_hex[..8], e)).await;
                            last_validation_err = Some(e);
                        }
                    }
                }
            }

            tokio::time::sleep(tokio::time::Duration::from_millis(2000)).await;
        }
    });
}
