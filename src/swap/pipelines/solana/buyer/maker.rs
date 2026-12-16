use std::sync::Arc;
use tokio::sync::Mutex;
use tracing::warn;

use crate::swap::context::SwapContext;
use crate::swap::tru::claim::TruClaim;
use super::beneficiary::resolve_solana_beneficiary;

pub async fn lock_maker_buyer(
    ctx: &SwapContext,
    beneficiary: String,
    amount_usdc: f64,
    hash160: [u8; 20],
    timelock: u32,
    secret: [u8; 32],
) {
    if amount_usdc <= 0.0 || !amount_usdc.is_finite() {
        warn!("[SOLANA-BUYER] Invalid amount_usdc: {}", amount_usdc);
        return;
    }
    if hash160 == [0u8; 20] {
        warn!("[SOLANA-BUYER] Invalid zero hash160");
        return;
    }
    if secret == [0u8; 32] {
        warn!("[SOLANA-BUYER] Invalid zero secret");
        return;
    }
    if crate::core::keys::hash160(&secret) != hash160 {
        warn!("[SOLANA-BUYER] Secret preimage does not match hash160");
        return;
    }

    let hash_hex = hex::encode(hash160).to_lowercase();
    {
        let mut guards = ctx.active_maker_solana_guards.lock().await;
        if !guards.insert(hash_hex.clone()) {
            return;
        }
    }

    let ctx_clone = ctx.clone();
    let guard_hash = hash_hex.clone();
    let secret = zeroize::Zeroizing::new(secret);

    tokio::spawn(async move {
        struct MakerSolanaGuard {
            guards: Arc<Mutex<std::collections::HashSet<String>>>,
            hash: String,
        }
        impl Drop for MakerSolanaGuard {
            fn drop(&mut self) {
                let g = self.guards.clone();
                let h = self.hash.clone();
                tokio::spawn(async move {
                    let mut guards = g.lock().await;
                    guards.remove(&h);
                });
            }
        }
        let _guard = MakerSolanaGuard {
            guards: ctx_clone.active_maker_solana_guards.clone(),
            hash: guard_hash.clone(),
        };

        // Check if already locked on Solana or already settled/aborted
        let (target_acc_idx, gate) = {
            let v = ctx_clone.vault.lock().await;
            let recs = v.load_records().unwrap_or_default();
            let g = crate::swap::pipelines::evaluate_maker_lock_gate(&recs, &hash160);
            let idx = match g {
                crate::swap::pipelines::MakerLockGate::Proceed(Some(acc))
                | crate::swap::pipelines::MakerLockGate::ResumeWatch(acc) => acc,
                _ => v.get_active_account_index(),
            };
            (idx, g)
        };

        if let crate::swap::pipelines::MakerLockGate::AbortNonActive(status) = gate {
            tracing::warn!(
                "[SOL-BUYER] Aborting maker USDC lock for 0x{}: swap record already has non-active status={}",
                &hash_hex[..8],
                status
            );
            return;
        }

        if matches!(gate, crate::swap::pipelines::MakerLockGate::ResumeWatch(_)) {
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

        let own_sol_addr = {
            let mut v = ctx_clone.vault.lock().await;
            if let Ok(accounts) = v.get_accounts() {
                accounts.into_iter().find(|a| a.index == target_acc_idx).map(|a| a.solana_address).unwrap_or_default()
            } else {
                v.get_solana_address().unwrap_or_default()
            }
        };

        let target_beneficiary = match resolve_solana_beneficiary(
            &ctx_clone,
            &beneficiary,
            &hash_hex,
            &own_sol_addr,
        )
        .await
        {
            Some(addr) => addr,
            None => {
                warn!(
                    "[SOLANA-BUYER] Cannot lock USDC: invalid or placeholder recipient ({}), waiting for matched counterparty...",
                    beneficiary
                );
                return;
            }
        };

        let (_priv_bytes, keypair_bytes) = {
            let mut v = ctx_clone.vault.lock().await;
            match v.get_account_solana_priv_key(target_acc_idx) {
                Ok(mut priv_bytes) => {
                    let p = zeroize::Zeroizing::new(priv_bytes);
                    zeroize::Zeroize::zeroize(&mut priv_bytes);
                    let signing_key = ed25519_dalek::SigningKey::from_bytes(&p);
                    let kp = zeroize::Zeroizing::new(signing_key.to_keypair_bytes());
                    (p, kp)
                }
                Err(e) => {
                    warn!("[SOLANA-BUYER] Failed to load Solana keypair from vault: {}", e);
                    return;
                }
            }
        };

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

        let watcher_opt = ctx_clone.solana_watcher.read().await.clone();
        if let Some(watcher) = watcher_opt.as_ref() {
            let expected_atomic = crate::core::units::usdc_to_atomic(amount_usdc).unwrap_or(0);
            if let Some(existing_sid) = crate::swap::pipelines::recover_existing_solana_lock(
                &ctx_clone,
                watcher,
                hash160,
                &hash_hex,
                expected_atomic,
                &own_sol_addr,
                target_acc_idx,
            )
            .await
            {
                tracing::info!(
                    "[SOLANA-BUYER] Recovered existing active SolanaHTLC lock {} for 0x{} without duplicate lock",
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
            let lock_res = watcher
                .create_htlc_swap(
                    &keypair_bytes,
                    &target_beneficiary,
                    amount_usdc,
                    hash160,
                    onchain_timelock as i64,
                )
                .await;
            match lock_res
            {
                Ok((swap_id, tx_sig)) => {
                    let clean_sid = swap_id.trim_start_matches("0x");
                    ctx_clone
                        .tui
                        .log(format!(
                            "[Maker Buyer] USDC Locked on Solana! (0x{}...) SwapId: 0x{}... Sig: {}",
                            &hash_hex[..8],
                            &clean_sid[..clean_sid.len().min(8)],
                            tx_sig
                        ))
                        .await;
                    ctx_clone.orderbook.record_confirmed_base_swap_id(&hash_hex, &swap_id).await;
                    ctx_clone.orderbook.record_base_lock_tx(&hash_hex, &tx_sig).await;
                    ctx_clone.orderbook.record_base_lock_tx(&swap_id, &tx_sig).await;

                    {
                        let mut v = ctx_clone.vault.lock().await;
                        if let Ok(mut recs) = v.load_records() {
                            for r in &mut recs {
                                if r.hash160 == hash160 {
                                    if let Ok(b) = hex::decode(&swap_id) {
                                        if b.len() == 32 {
                                            r.swap_id.copy_from_slice(&b);
                                        }
                                    }
                                    r.secret.copy_from_slice(&*secret);
                                    r.beneficiary = target_beneficiary.clone();
                                    r.account_index = target_acc_idx;
                                    r.step = 3; // Solana USDC locked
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
                    warn!("[SOLANA-BUYER] Maker Buyer Solana USDC lock failed: {}", e);
                    ctx_clone
                        .tui
                        .log(format!("Solana lock error (0x{}...): {}", &hash_hex[..8], e))
                        .await;
                }
            }
        } else {
            warn!("[SOLANA-BUYER] Solana watcher not initialized");
        }
    });
}

