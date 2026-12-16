use std::sync::Arc;
use tokio::sync::Mutex;
use tracing::{info, warn};

use crate::swap::context::SwapContext;
use crate::swap::tru::validator::{SellerLockVerification, TruValidator};
use super::beneficiary::resolve_base_beneficiary;

pub async fn wait_tru_safe_and_lock(
    ctx: &SwapContext,
    beneficiary: String,
    amount_usdc: f64,
    hash160: [u8; 20],
    _timelock: u32,
) {
    if amount_usdc <= 0.0 || !amount_usdc.is_finite() {
        warn!("[BASE-TAKER] Invalid amount_usdc: {}", amount_usdc);
        return;
    }
    if hash160 == [0u8; 20] {
        warn!("[BASE-TAKER] Invalid zero hash160");
        return;
    }

    let hash_hex = hex::encode(hash160).to_lowercase();
    {
        let mut guards = ctx.active_buyer_guards.lock().await;
        if !guards.insert(hash_hex.clone()) {
            return;
        }
    }
    let ctx_clone = ctx.clone();
    let guard_hash = hash_hex.clone();

    tokio::spawn(async move {
        struct BuyerGuard {
            guards: Arc<Mutex<std::collections::HashSet<String>>>,
            hash: String,
        }
        impl Drop for BuyerGuard {
            fn drop(&mut self) {
                let g = self.guards.clone();
                let h = self.hash.clone();
                tokio::spawn(async move {
                    let mut guards = g.lock().await;
                    guards.remove(&h);
                });
            }
        }
        let _guard = BuyerGuard {
            guards: ctx_clone.active_buyer_guards.clone(),
            hash: guard_hash.clone(),
        };

        let mut last_confs = 0;
        let mut logged_detected = false;
        let mut last_validation_err: Option<String> = None;
        // P1-1: Seed chosen_base_timelock from persisted vault r.timelock so crash-recovery restarts
        // recompute the identical deterministic BaseHTLC swap_id rather than double-locking.
        let mut chosen_base_timelock: Option<u32> = {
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
            // Check if already locked on Base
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
                            tid,
                            &hash_hex[..8]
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
                            "Buyer Safety Guard: Seller TRU lock confirmed ({} / 6 blocks)...",
                            confs
                        ))
                        .await;
                }
            }

            if is_safe {
                match TruValidator::verify_seller_lock_step(&ctx_clone, hash160, &hash_hex, "BASE-BUYER").await {
                    SellerLockVerification::Valid { swap: verified_swap, now_sec } => {
                        let base_timelock = match crate::core::script::calculate_asymmetric_timelock(
                            verified_swap.timelock,
                            now_sec,
                        ) {
                            Ok(tl) => {
                                let max_base_tl = now_sec + (7 * 86400) - 3600;
                                let computed = tl.min(max_base_tl);
                                if let Some(prev_tl) = chosen_base_timelock {
                                    if prev_tl > now_sec.saturating_add(3600)
                                        && verified_swap.timelock.saturating_sub(prev_tl)
                                            >= crate::core::script::MIN_TIMELOCK_DELTA_SECS
                                    {
                                        prev_tl.min(max_base_tl)
                                    } else {
                                        chosen_base_timelock = Some(computed);
                                        computed
                                    }
                                } else {
                                    chosen_base_timelock = Some(computed);
                                    computed
                                }
                            }
                            Err(e) => {
                                warn!(
                                    "[SECURITY DEFENSE] Asymmetric timelock error for 0x{}: {}. Aborting Base lock!",
                                    &hash_hex[..8], e
                                );
                                ctx_clone.tui.log(format!("[SECURITY DEFENSE] Timelock delta error (0x{}...): {}", &hash_hex[..8], e)).await;
                                crate::swap::pipelines::mark_taker_buyer_permanent_abort(&ctx_clone, hash160).await;
                                break;
                            }
                        };

                        info!(
                            "✓ [SECURITY DEFENSE] Seller TRU lock verified (TL: {}). Setting asymmetric Base timelock: {} (Delta: {}s / {:.1}m)",
                            verified_swap.timelock,
                            base_timelock,
                            verified_swap.timelock.saturating_sub(base_timelock),
                            verified_swap.timelock.saturating_sub(base_timelock) as f64 / 60.0
                        );
                        ctx_clone.tui.log(format!(
                            "Seller TRU Finalized (6/6 SAFE, 0x{}...)! Locking {:.2} USDC on BaseHTLC (Safety Window: {}m)...",
                            &hash_hex[..8], amount_usdc, verified_swap.timelock.saturating_sub(base_timelock) / 60
                        )).await;

                        let target_beneficiary = resolve_base_beneficiary(&ctx_clone, &hash_hex, &beneficiary).await;

                        if !target_beneficiary.starts_with("0x") {
                            warn!(
                                "[BASE-BUYER] Beneficiary is not an EVM address: {}",
                                target_beneficiary
                            );
                            crate::swap::pipelines::mark_taker_buyer_permanent_abort(&ctx_clone, hash160).await;
                            break;
                        }

                        let target_acc_idx = {
                            let v = ctx_clone.vault.lock().await;
                            let recs = v.load_records().unwrap_or_default();
                            recs.iter()
                                .find(|r| r.hash160 == hash160)
                                .map(|r| r.account_index)
                                .unwrap_or_else(|| v.get_active_account_index())
                        };

                        let (signer_res, used_acc_idx) = match ctx_clone.get_evm_signer_for_account(target_acc_idx).await {
                            Ok(s) => (Ok(s), target_acc_idx),
                            Err(e) => {
                                warn!("[BASE-BUYER] Primary signer error for account {}: {}. Refusing active account fallback.", target_acc_idx, e);
                                (Err(e), target_acc_idx)
                            }
                        };

                        match signer_res {
                            Ok(signer) => {
                                let expected_atomic = crate::core::units::usdc_to_atomic(amount_usdc).unwrap_or(0);
                                if let Some(existing_sid) = crate::swap::pipelines::recover_existing_base_lock(
                                    &ctx_clone,
                                    &signer,
                                    hash160,
                                    &hash_hex,
                                    expected_atomic,
                                    &target_beneficiary,
                                    used_acc_idx,
                                )
                                .await
                                {
                                    tracing::info!(
                                        "[BASE-TAKER] Recovered existing active BaseHTLC lock {} for 0x{} without duplicate lock",
                                        existing_sid,
                                        &hash_hex[..8]
                                    );
                                    break;
                                }
                                // Persist chosen asymmetric Base timelock BEFORE broadcasting so retries/restarts use identical swap_id
                                {
                                    let mut v = ctx_clone.vault.lock().await;
                                    if let Ok(mut recs) = v.load_records() {
                                        let mut changed = false;
                                        for r in &mut recs {
                                            if r.hash160 == hash160 && r.status == 0 && r.step < 3 && r.timelock != base_timelock {
                                                r.timelock = base_timelock;
                                                changed = true;
                                            }
                                        }
                                        if changed {
                                            let _ = v.save_records(&recs);
                                        }
                                    }
                                }
                                match signer.create_swap(&target_beneficiary, amount_usdc, hash160, base_timelock).await {
                                    Ok((swap_id, tx_hash)) => {
                                        let clean_sid = swap_id.trim_start_matches("0x");
                                        ctx_clone.tui.log(format!("USDC Locked on Base! (0x{}...) SwapId: 0x{}... TX: {}", &hash_hex[..8], &clean_sid[..clean_sid.len().min(8)], tx_hash)).await;
                                        ctx_clone.orderbook.record_confirmed_base_swap_id(&hash_hex, &swap_id).await;
                                        ctx_clone.orderbook.record_base_lock_tx(&hash_hex, &tx_hash).await;
                                        ctx_clone.orderbook.record_base_lock_tx(&swap_id, &tx_hash).await;

                                        let mut v = ctx_clone.vault.lock().await;
                                        if let Ok(mut recs) = v.load_records() {
                                            for r in &mut recs {
                                                if r.hash160 == hash160 {
                                                    if let Ok(b) = hex::decode(swap_id.strip_prefix("0x").unwrap_or(&swap_id)) {
                                                        if b.len() == 32 {
                                                            r.swap_id.copy_from_slice(&b);
                                                        }
                                                    }
                                                    r.beneficiary = target_beneficiary.clone();
                                                    r.account_index = used_acc_idx;
                                                    r.step = 3; // Base USDC locked
                                                    r.timelock = base_timelock;
                                                    r.status = 0; // Active
                                                }
                                            }
                                            let _ = v.save_records(&recs);
                                        }
                                        break;
                                    }
                                    Err(e) => {
                                        warn!("[EVM-LOCK] Base lock attempt failed: {}", e);
                                        ctx_clone.tui.log(format!("Base lock retry (0x{}...): {}", &hash_hex[..8], e)).await;
                                    }
                                }
                            }
                            Err(e) => {
                                warn!("[BASE-BUYER] Failed to acquire EVM signer: {}", e);
                                ctx_clone.tui.log(format!("Base signer error (0x{}...): {}", &hash_hex[..8], e)).await;
                            }
                        }
                    }
                    SellerLockVerification::SpentAndArchived => break,
                    SellerLockVerification::InvalidOrPending(e) => {
                        if last_validation_err.as_deref() != Some(e.as_str()) {
                            ctx_clone.tui.log(format!("Buyer Safety Guard (0x{}...): {}", &hash_hex[..8], e)).await;
                            last_validation_err = Some(e);
                        }
                    }
                }
            }

            tokio::time::sleep(tokio::time::Duration::from_millis(2000)).await;
        }
    });
}

