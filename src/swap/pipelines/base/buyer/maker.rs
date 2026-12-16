use std::sync::Arc;
use tokio::sync::Mutex;
use tracing::warn;

use crate::swap::context::SwapContext;
use crate::swap::tru::claim::TruClaim;
use super::beneficiary::resolve_base_beneficiary;

pub async fn lock_maker_buyer(
    ctx: &SwapContext,
    beneficiary: String,
    amount_usdc: f64,
    hash160: [u8; 20],
    timelock: u32,
    secret: [u8; 32],
) {
    if amount_usdc <= 0.0 || !amount_usdc.is_finite() {
        warn!("[BASE-BUYER] Invalid amount_usdc: {}", amount_usdc);
        return;
    }
    if hash160 == [0u8; 20] {
        warn!("[BASE-BUYER] Invalid zero hash160");
        return;
    }
    if secret == [0u8; 32] {
        warn!("[BASE-BUYER] Invalid zero secret");
        return;
    }
    if crate::core::keys::hash160(&secret) != hash160 {
        warn!("[BASE-BUYER] Secret preimage does not match hash160");
        return;
    }

    let hash_hex = hex::encode(hash160).to_lowercase();
    {
        let mut guards = ctx.active_maker_base_guards.lock().await;
        if !guards.insert(hash_hex.clone()) {
            return;
        }
    }

    let ctx_clone = ctx.clone();
    let guard_hash = hash_hex.clone();
    let secret = zeroize::Zeroizing::new(secret);

    tokio::spawn(async move {
        struct MakerBaseGuard {
            guards: Arc<Mutex<std::collections::HashSet<String>>>,
            hash: String,
        }
        impl Drop for MakerBaseGuard {
            fn drop(&mut self) {
                let g = self.guards.clone();
                let h = self.hash.clone();
                tokio::spawn(async move {
                    let mut guards = g.lock().await;
                    guards.remove(&h);
                });
            }
        }
        let _guard = MakerBaseGuard {
            guards: ctx_clone.active_maker_base_guards.clone(),
            hash: guard_hash.clone(),
        };

        // Check if already locked on Base or already settled/aborted
        let gate = {
            let v = ctx_clone.vault.lock().await;
            let recs = v.load_records().unwrap_or_default();
            crate::swap::pipelines::evaluate_maker_lock_gate(&recs, &hash160)
        };
        match gate {
            crate::swap::pipelines::MakerLockGate::AbortNonActive(status) => {
                tracing::warn!(
                    "[BASE-BUYER] Aborting maker USDC lock for 0x{}: swap record already has non-active status={}",
                    &hash_hex[..8],
                    status
                );
                return;
            }
            crate::swap::pipelines::MakerLockGate::ResumeWatch(_) => {
                TruClaim::watch_and_sweep(
                    ctx_clone.vault.clone(),
                    ctx_clone.block_scanner.clone(),
                    ctx_clone.tru_client.clone(),
                    ctx_clone.orderbook.clone(),
                    ctx_clone.tui.clone(),
                    ctx_clone.active_sweep_guards.clone(),
                    hash160,
                    *secret,
                )
                .await;
                return;
            }
            crate::swap::pipelines::MakerLockGate::Proceed(_) => {}
        }

        let now_sec = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as u32;
        let onchain_timelock = crate::core::script::normalize_first_lock_timelock(timelock, now_sec);
        // Persist normalized first-lock timelock BEFORE broadcast so retry swap_id stays deterministic
        if onchain_timelock != timelock {
            let mut v = ctx_clone.vault.lock().await;
            if let Ok(mut recs) = v.load_records() {
                let mut changed = false;
                for r in &mut recs {
                    if r.hash160 == hash160 && r.status == 0 && r.step < 3 && r.timelock != onchain_timelock {
                        r.timelock = onchain_timelock;
                        changed = true;
                    }
                }
                if changed {
                    let _ = v.save_records(&recs);
                }
            }
        }

        let target_beneficiary = resolve_base_beneficiary(&ctx_clone, &hash_hex, &beneficiary).await;

        if !target_beneficiary.starts_with("0x") {
            warn!(
                "[BASE-BUYER] Aborting lock: Beneficiary is not an EVM address: {}",
                target_beneficiary
            );
            return;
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
                        "[BASE-BUYER] Recovered existing active BaseHTLC lock {} for 0x{} without duplicate lock",
                        existing_sid,
                        &hash_hex[..8]
                    );
                    TruClaim::watch_and_sweep(
                        ctx_clone.vault.clone(),
                        ctx_clone.block_scanner.clone(),
                        ctx_clone.tru_client.clone(),
                        ctx_clone.orderbook.clone(),
                        ctx_clone.tui.clone(),
                        ctx_clone.active_sweep_guards.clone(),
                        hash160,
                        *secret,
                    )
                    .await;
                    return;
                }
                match signer
                    .create_swap(&target_beneficiary, amount_usdc, hash160, onchain_timelock)
                    .await
                {
                    Ok((swap_id, tx_hash)) => {
                        let clean_sid = swap_id.trim_start_matches("0x");
                        ctx_clone
                            .tui
                            .log(format!(
                                "[Maker Buyer] USDC Locked on Base! (0x{}...) SwapId: 0x{}... TX: {}",
                                &hash_hex[..8],
                                &clean_sid[..clean_sid.len().min(8)],
                                tx_hash
                            ))
                            .await;
                        ctx_clone.orderbook.record_confirmed_base_swap_id(&hash_hex, &swap_id).await;
                        ctx_clone.orderbook.record_base_lock_tx(&hash_hex, &tx_hash).await;
                        ctx_clone.orderbook.record_base_lock_tx(&swap_id, &tx_hash).await;

                        {
                            let mut v = ctx_clone.vault.lock().await;
                            if let Ok(mut recs) = v.load_records() {
                                for r in &mut recs {
                                    if r.hash160 == hash160 {
                                        if let Ok(b) = hex::decode(
                                            swap_id.strip_prefix("0x").unwrap_or(&swap_id),
                                        ) {
                                            if b.len() == 32 {
                                                r.swap_id.copy_from_slice(&b);
                                            }
                                        }
                                        r.secret.copy_from_slice(&*secret);
                                        r.beneficiary = target_beneficiary.clone();
                                        r.account_index = used_acc_idx;
                                        r.step = 3; // Base USDC locked
                                        r.timelock = onchain_timelock;
                                        r.status = 0; // Active
                                    }
                                }
                                let _ = v.save_records(&recs);
                            }
                        }

                        // Monitor for Seller TRU lock, then sweep
                        TruClaim::watch_and_sweep(
                            ctx_clone.vault.clone(),
                            ctx_clone.block_scanner.clone(),
                            ctx_clone.tru_client.clone(),
                            ctx_clone.orderbook.clone(),
                            ctx_clone.tui.clone(),
                            ctx_clone.active_sweep_guards.clone(),
                            hash160,
                            *secret,
                        )
                        .await;
                    }
                    Err(e) => {
                        warn!("[EVM-LOCK] Maker Buyer Base USDC lock failed: {}", e);
                        ctx_clone
                            .tui
                            .log(format!("Base lock error (0x{}...): {}", &hash_hex[..8], e))
                            .await;
                    }
                }
            }
            Err(e) => {
                warn!("[EVM-LOCK] Failed to acquire EVM signer for maker buyer: {}", e);
                ctx_clone
                    .tui
                    .log(format!("Base signer error (0x{}...): {}", &hash_hex[..8], e))
                    .await;
            }
        }
    });
}

