use tracing::{info, warn};

use crate::swap::context::SwapContext;
use super::beneficiary::resolve_solana_beneficiary;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SolanaTakerLockOutcome {
    LockedOrRecovered,
    PermanentAbort,
    RetryLater,
}

#[allow(clippy::too_many_arguments)]
pub async fn execute_solana_taker_lock(
    ctx: &SwapContext,
    beneficiary: &str,
    hash_hex: &str,
    hash160: [u8; 20],
    amount_usdc: f64,
    verified_timelock: u32,
    precomputed_timelock: Option<u32>,
    now_sec: u32,
) -> SolanaTakerLockOutcome {
    let sol_timelock = if let Some(prev_tl) = precomputed_timelock.filter(|&tl| {
        tl > now_sec.saturating_add(3600)
            && verified_timelock.saturating_sub(tl) >= crate::core::script::MIN_TIMELOCK_DELTA_SECS
    }) {
        let max_sol_tl = now_sec + (7 * 86400) - 3600;
        prev_tl.min(max_sol_tl)
    } else {
        match crate::core::script::calculate_asymmetric_timelock(verified_timelock, now_sec) {
            Ok(tl) => {
                let max_sol_tl = now_sec + (7 * 86400) - 3600;
                tl.min(max_sol_tl)
            }
            Err(e) => {
                warn!(
                    "[SECURITY DEFENSE] Asymmetric timelock error for Solana 0x{}: {}. Aborting Solana lock!",
                    &hash_hex[..8], e
                );
                ctx.tui
                    .log(format!(
                        "[SECURITY DEFENSE] Timelock delta error (0x{}...): {}",
                        &hash_hex[..8], e
                    ))
                    .await;
                return SolanaTakerLockOutcome::PermanentAbort;
            }
        }
    };

    let (target_acc_idx, own_sol_addr) = {
        let mut v = ctx.vault.lock().await;
        let acc_idx = v.load_records().ok().and_then(|recs| {
            recs.iter().find(|r| r.hash160 == hash160).map(|r| r.account_index)
        }).unwrap_or_else(|| v.get_active_account_index());
        let addr = if let Ok(accounts) = v.get_accounts() {
            accounts.into_iter().find(|a| a.index == acc_idx).map(|a| a.solana_address).unwrap_or_default()
        } else {
            v.get_solana_address().unwrap_or_default()
        };
        (acc_idx, addr)
    };

    let target_beneficiary =
        match resolve_solana_beneficiary(ctx, beneficiary, hash_hex, &own_sol_addr).await {
            Some(addr) => addr,
            None => {
                warn!("[SOLANA-BUYER] Target beneficiary invalid base58: {}", beneficiary);
                return SolanaTakerLockOutcome::PermanentAbort;
            }
        };

    info!(
        "✓ [SECURITY DEFENSE] Seller TRU lock verified (TL: {}). Setting asymmetric Solana timelock: {} (Delta: {}s / {:.1}m)",
        verified_timelock,
        sol_timelock,
        verified_timelock.saturating_sub(sol_timelock),
        verified_timelock.saturating_sub(sol_timelock) as f64 / 60.0
    );
    ctx.tui
        .log(format!(
            "Seller TRU Finalized (6/6 SAFE, 0x{}...)! Locking {:.2} USDC on Solana (Safety Window: {}m)...",
            &hash_hex[..8],
            amount_usdc,
            verified_timelock.saturating_sub(sol_timelock) / 60
        ))
        .await;

    let (_priv_bytes, keypair_bytes) = {
        let mut v = ctx.vault.lock().await;
        match v.get_account_solana_priv_key(target_acc_idx) {
            Ok(mut priv_bytes) => {
                let p = zeroize::Zeroizing::new(priv_bytes);
                zeroize::Zeroize::zeroize(&mut priv_bytes);
                let signing_key = ed25519_dalek::SigningKey::from_bytes(&p);
                let kp = zeroize::Zeroizing::new(signing_key.to_keypair_bytes());
                (p, kp)
            }
            Err(e) => {
                warn!("[SOLANA-BUYER] Failed to load Solana keypair: {}", e);
                return SolanaTakerLockOutcome::RetryLater;
            }
        }
    };

    // Persist chosen Solana timelock BEFORE broadcast so retries/restarts use identical swap_id
    {
        let mut v = ctx.vault.lock().await;
        if let Ok(mut recs) = v.load_records() {
            let mut changed = false;
            for r in &mut recs {
                if r.hash160 == hash160 && r.status == 0 && r.step < 3 && r.timelock != sol_timelock {
                    r.timelock = sol_timelock;
                    changed = true;
                }
            }
            if changed {
                let _ = v.save_records(&recs);
            }
        }
    }

    let watcher_opt = ctx.solana_watcher.read().await.clone();
    if let Some(watcher) = watcher_opt.as_ref() {
        let expected_atomic = crate::core::units::usdc_to_atomic(amount_usdc).unwrap_or(0);
        if let Some(existing_sid) = crate::swap::pipelines::recover_existing_solana_lock(
            ctx,
            watcher,
            hash160,
            hash_hex,
            expected_atomic,
            &own_sol_addr,
            target_acc_idx,
        )
        .await
        {
            info!(
                "[SOLANA-BUYER] Recovered existing active SolanaHTLC lock {} for 0x{} without duplicate lock",
                existing_sid,
                &hash_hex[..8]
            );
            return SolanaTakerLockOutcome::LockedOrRecovered;
        }
        let lock_res = watcher
            .create_htlc_swap(
                &keypair_bytes,
                &target_beneficiary,
                amount_usdc,
                hash160,
                sol_timelock as i64,
            )
            .await;
        match lock_res
        {
            Ok((swap_id, tx_sig)) => {
                let clean_sid = swap_id.trim_start_matches("0x");
                ctx.tui
                    .log(format!(
                        "USDC Locked on Solana! (0x{}...) SwapId: 0x{}... Sig: {}",
                        &hash_hex[..8],
                        &clean_sid[..clean_sid.len().min(8)],
                        tx_sig
                    ))
                    .await;
                ctx.orderbook
                    .record_confirmed_base_swap_id(hash_hex, &swap_id)
                    .await;
                ctx.orderbook
                    .record_base_lock_tx(hash_hex, &tx_sig)
                    .await;
                ctx.orderbook
                    .record_base_lock_tx(&swap_id, &tx_sig)
                    .await;

                let mut v = ctx.vault.lock().await;
                if let Ok(mut recs) = v.load_records() {
                    for r in &mut recs {
                        if r.hash160 == hash160 {
                            if let Ok(b) = hex::decode(&swap_id) {
                                if b.len() == 32 {
                                    r.swap_id.copy_from_slice(&b);
                                }
                            }
                            r.beneficiary = target_beneficiary.clone();
                            r.account_index = target_acc_idx;
                            r.step = 3; // Solana USDC locked
                            r.timelock = sol_timelock;
                            r.status = 0; // Active
                        }
                    }
                    let _ = v.save_records(&recs);
                }
                SolanaTakerLockOutcome::LockedOrRecovered
            }
            Err(e) => {
                warn!("[SOLANA-BUYER] Solana lock attempt failed: {}", e);
                ctx.tui
                    .log(format!("Solana lock retry (0x{}...): {}", &hash_hex[..8], e))
                    .await;
                SolanaTakerLockOutcome::RetryLater
            }
        }
    } else {
        SolanaTakerLockOutcome::RetryLater
    }
}
