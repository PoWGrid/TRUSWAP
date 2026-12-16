use std::sync::Arc;
use tokio::sync::Mutex;
use tracing::{info, warn};

use crate::swap::context::SwapContext;

/// Claims USDC on Solana HTLC program using the secret preimage.
pub async fn claim_usdc_on_solana(
    ctx: &SwapContext,
    hash160: [u8; 20],
    swap_id: [u8; 32],
    secret: [u8; 32],
) {
    if hash160 == [0u8; 20] || secret == [0u8; 32] || crate::core::keys::hash160(&secret) != hash160 {
        warn!("[SOLANA-CLAIM] Rejected claim_usdc_on_solana: secret preimage does not match hash160 or is zero");
        return;
    }
    if swap_id == [0u8; 32] {
        warn!("[SOLANA-CLAIM] Rejected claim_usdc_on_solana: swap_id cannot be all zeroes");
        return;
    }
    let hash_hex = hex::encode(hash160).to_lowercase();
    let swap_id_hex = hex::encode(swap_id);
    let guard_key = format!("sol_claim:{}:{}", swap_id_hex, hash_hex);
    {
        let mut guards = ctx.active_claim_guards.lock().await;
        if !guards.insert(guard_key.clone()) {
            return;
        }
    }
    let ctx_clone = ctx.clone();
    let key_clone = guard_key.clone();
    let secret = zeroize::Zeroizing::new(secret);

    tokio::spawn(async move {
        struct SolClaimGuard {
            guards: Arc<Mutex<std::collections::HashSet<String>>>,
            key: String,
        }
        impl Drop for SolClaimGuard {
            fn drop(&mut self) {
                let g = self.guards.clone();
                let k = self.key.clone();
                tokio::spawn(async move {
                    let mut guards = g.lock().await;
                    guards.remove(&k);
                });
            }
        }
        let _guard = SolClaimGuard {
            guards: ctx_clone.active_claim_guards.clone(),
            key: key_clone,
        };

        let expected_usdc_atomic = {
            let v = ctx_clone.vault.lock().await;
            let recs = v.load_records().unwrap_or_default();
            let Some(exp) = crate::swap::pipelines::expected_seller_usdc_atomic(&recs, &hash160) else {
                warn!("[SECURITY DEFENSE] Aborting claim_usdc_on_solana for 0x{}: missing active Seller record or zero expected USDC", &hash_hex[..8]);
                return;
            };
            exp
        };

async fn settle_solana_claim_record(
    ctx: &SwapContext,
    swap_id: [u8; 32],
    swap_id_hex: &str,
    hash160: [u8; 20],
    hash_hex: &str,
    secret: &[u8; 32],
    is_pending: bool,
) {
    ctx.orderbook.record_confirmed_base_swap_id(hash_hex, swap_id_hex).await;
    ctx.orderbook.mark_base_swap_claimed(swap_id_hex).await;
    ctx.orderbook.purge_secret(hash_hex).await;
    ctx.orderbook.purge_secret(swap_id_hex).await;
    let mut v = ctx.vault.lock().await;
    if let Ok(mut recs) = v.load_records() {
        for r in &mut recs {
            if r.hash160 == hash160 {
                r.step = 4;
                r.status = if is_pending { 4 } else { 1 };
                r.swap_id = swap_id;
                r.secret.copy_from_slice(secret);
            }
        }
        let _ = v.save_records(&recs);
    }
}

enum PendingClaimState {
    OwnClaimFreeze,
    BuyerRefundOrForeignFreeze,
    NotPending,
}

async fn check_own_claim_pending_withdrawal(
    ctx: &SwapContext,
    watcher: &crate::chains::solana::SolanaWatcher,
    swap_id: [u8; 32],
) -> PendingClaimState {
    let Some((owner_bytes, is_claim_withdrawal)) = watcher
        .get_pending_withdrawal_info(swap_id)
        .await
        .ok()
        .flatten()
    else {
        return PendingClaimState::NotPending;
    };
    if !is_claim_withdrawal {
        return PendingClaimState::BuyerRefundOrForeignFreeze;
    }
    let owner_b58 = crate::core::keys::base58_encode(&owner_bytes);
    let is_own = {
        let mut v = ctx.vault.lock().await;
        v.get_accounts()
            .unwrap_or_default()
            .into_iter()
            .any(|a| a.solana_address == owner_b58)
    };
    if is_own {
        PendingClaimState::OwnClaimFreeze
    } else {
        PendingClaimState::BuyerRefundOrForeignFreeze
    }
}

async fn has_own_unspent_tru_htlc(ctx: &SwapContext, hash160: &[u8; 20]) -> bool {
    let Some(scanner) = ctx.block_scanner.read().await.clone() else {
        return false;
    };
    let own_pks = crate::swap::tru::TruValidator::load_all_vault_tru_pubkeys(&ctx.vault).await;
    if own_pks.is_empty() {
        return false;
    }
    let swaps = scanner.get_all_swaps().await;
    let mem = scanner.get_mempool().await;
    crate::swap::tru::lock::has_existing_own_tru_htlc(&swaps, hash160, &own_pks, None, 1)
        || crate::swap::tru::lock::has_verified_mempool_own_tru_htlc(&mem, hash160, &own_pks, None, 1)
}

        let mut last_claim_sig: Option<String> = None;
        let mut not_found_streak: u32 = 0;

        for _ in 0..600 {
            let watcher_opt = ctx_clone.solana_watcher.read().await.clone();
            if let Some(watcher) = watcher_opt.as_ref() {
                let secret_public =
                    crate::swap::pipelines::is_tru_secret_already_public(&ctx_clone, &hash160, &hash_hex)
                        .await;
                let (receiver_bytes, amount_atomic, onchain_h160, onchain_tl) = match watcher.get_swap_claim_terms(swap_id).await {
                    Ok(terms) => {
                        not_found_streak = 0;
                        terms
                    }
                    Err(e) => {
                        if e.contains("token mint does not match") {
                            warn!("[SECURITY DEFENSE] Aborting SolanaHTLC claim for 0x{}: {}", &hash_hex[..8], e);
                            return;
                        }
                        match check_own_claim_pending_withdrawal(&ctx_clone, watcher, swap_id).await {
                            PendingClaimState::OwnClaimFreeze => {
                                settle_solana_claim_record(&ctx_clone, swap_id, &swap_id_hex, hash160, &hash_hex, &secret, true).await;
                                break;
                            }
                            PendingClaimState::BuyerRefundOrForeignFreeze => {
                                warn!(
                                    "[SOLANA-CLAIM] Swap PDA 0x{} is in Buyer Refund or foreign PendingWithdrawal; aborting claim loop without marking Settled.",
                                    &swap_id_hex[..8]
                                );
                                break;
                            }
                            PendingClaimState::NotPending => {}
                        }
                        if e.contains("account not found") {
                            if let Some(ref sig) = last_claim_sig {
                                if watcher.confirm_transaction(sig, 5).await.is_ok() {
                                    settle_solana_claim_record(&ctx_clone, swap_id, &swap_id_hex, hash160, &hash_hex, &secret, false).await;
                                    break;
                                }
                            }
                            // Restart fallback: if a previous process claimed this PDA, verify via PDA tx history.
                            if let Some((_, rec_sec)) = watcher.recover_secret_for_swap(&ctx_clone.orderbook, swap_id, &hash160).await {
                                if hex::decode(crate::core::strip_0x_prefix(&rec_sec))
                                    .map(|b| b.len() == 32 && crate::core::keys::hash160(&b) == hash160)
                                    .unwrap_or(false)
                                {
                                    settle_solana_claim_record(&ctx_clone, swap_id, &swap_id_hex, hash160, &hash_hex, &secret, false).await;
                                    break;
                                }
                            }
                            not_found_streak += 1;
                            if not_found_streak >= 12 {
                                warn!("[SOLANA-CLAIM] Swap PDA 0x{} absent across {} checks; stopping claim loop", &swap_id_hex[..8], not_found_streak);
                                break;
                            }
                        } else {
                            not_found_streak = 0;
                        }
                        tokio::time::sleep(tokio::time::Duration::from_secs(5)).await;
                        continue;
                    }
                };
                if let Err(reason) = crate::swap::pipelines::verify_counterchain_claim_terms_with_options(
                    expected_usdc_atomic,
                    amount_atomic as u128,
                    &hash160,
                    &onchain_h160,
                    true,
                    onchain_tl,
                    secret_public,
                ) {
                    warn!("[SECURITY DEFENSE] Aborting SolanaHTLC claim for 0x{}: {}", &hash_hex[..8], reason);
                    ctx_clone.tui.log(format!("[SECURITY DEFENSE] Aborted SolanaHTLC claim (0x{}...): {}", &hash_hex[..8], reason)).await;
                    if crate::swap::pipelines::is_timelock_safety_backoff_reason(&reason) {
                        tokio::time::sleep(tokio::time::Duration::from_secs(60)).await;
                    }
                    return;
                }
                let onchain_receiver_b58 = Some(crate::core::keys::base58_encode(&receiver_bytes));

                let keypair_res = {
                    let mut v = ctx_clone.vault.lock().await;
                    let recs = v.load_records().unwrap_or_default();
                    let target_acc_idx = recs
                        .iter()
                        .find(|r| r.swap_id == swap_id || r.hash160 == hash160)
                        .map(|r| r.account_index)
                        .unwrap_or_else(|| v.get_active_account_index());

                    let mut matched_kp = None;
                    if let Some(ref receiver_b58) = onchain_receiver_b58 {
                        if let Ok(accounts) = v.get_accounts() {
                            for a in accounts {
                                if a.solana_address == *receiver_b58 {
                                    if let Ok(mut priv_bytes) = v.get_account_solana_priv_key(a.index) {
                                        let p = zeroize::Zeroizing::new(priv_bytes);
                                        zeroize::Zeroize::zeroize(&mut priv_bytes);
                                        let signing_key = ed25519_dalek::SigningKey::from_bytes(&p);
                                        matched_kp = Some((zeroize::Zeroizing::new(signing_key.to_keypair_bytes()), a.index));
                                        break;
                                    }
                                }
                            }
                        }
                    }

                    if let Some((kp, matched_idx)) = matched_kp {
                        if matched_idx != target_acc_idx {
                            if let Ok(mut records) = v.load_records() {
                                for r in &mut records {
                                    if r.swap_id == swap_id || r.hash160 == hash160 {
                                        r.account_index = matched_idx;
                                    }
                                }
                                let _ = v.save_records(&records);
                            }
                        }
                        Ok(kp)
                    } else if let Some(ref receiver_b58) = onchain_receiver_b58 {
                        warn!("[SOLANA-CLAIM] Aborting: on-chain receiver {} does not match any vault account", receiver_b58);
                        Err(true)
                    } else {
                        match v.get_account_solana_priv_key(target_acc_idx) {
                            Ok(mut priv_bytes) => {
                                let p = zeroize::Zeroizing::new(priv_bytes);
                                zeroize::Zeroize::zeroize(&mut priv_bytes);
                                let signing_key = ed25519_dalek::SigningKey::from_bytes(&p);
                                Ok(zeroize::Zeroizing::new(signing_key.to_keypair_bytes()))
                            }
                            Err(e) => {
                                warn!("[SOLANA-CLAIM] Failed to load Solana keypair for account {}: {}", target_acc_idx, e);
                                Err(false)
                            }
                        }
                    }
                };

                let keypair_bytes = match keypair_res {
                    Ok(kp) => kp,
                    Err(true) => {
                        // P0-5 defense: never purge secret or mark swap Failed on receiver mismatch,
                        // because an attacker can lock a decoy PDA under our public hash160 to another receiver.
                        warn!(
                            "[SECURITY DEFENSE] Skipping SolanaHTLC claim for 0x{} (swap_id 0x{}): on-chain receiver not in vault; preserving local secret/state",
                            &hash_hex[..8],
                            &swap_id_hex[..8]
                        );
                        ctx_clone.tui.log(format!("[SolanaHTLC] Claim skipped: on-chain receiver not in vault (0x{}...)", &hash_hex[..8])).await;
                        tokio::time::sleep(tokio::time::Duration::from_secs(30)).await;
                        break;
                    }
                    Err(false) => {
                        tokio::time::sleep(tokio::time::Duration::from_secs(5)).await;
                        continue;
                    }
                };

                info!(
                    "[SOLANA-CLAIM] Attempting Solana claim for 0x{} swap_id 0x{}...",
                    &hash_hex[..8],
                    &swap_id_hex[..8]
                );
                let signer_min_buf = if secret_public {
                    0
                } else {
                    crate::core::script::MIN_SIGNER_CLAIM_BUFFER_SECS
                };
                match watcher
                    .claim_htlc_swap_with_min_buffer(&keypair_bytes, swap_id, *secret, signer_min_buf)
                    .await
                {
                    Ok(tx_sig) => {
                        last_claim_sig = Some(tx_sig.clone());
                        info!("[SOLANA-CLAIM] Awaiting on-chain confirmation for claim tx {}...", tx_sig);
                        match watcher.confirm_transaction(&tx_sig, 60).await {
                            Ok(_) => {
                                let is_pending = matches!(
                                    check_own_claim_pending_withdrawal(&ctx_clone, watcher, swap_id).await,
                                    PendingClaimState::OwnClaimFreeze
                                );
                                if is_pending {
                                    ctx_clone
                                        .tui
                                        .log(format!(
                                            "USDC Claim on Solana (0x{}...): Account frozen! Moved to PendingWithdrawal. Sig: {}",
                                            &hash_hex[..8],
                                            tx_sig
                                        ))
                                        .await;
                                } else {
                                    ctx_clone
                                        .tui
                                        .log(format!(
                                            "USDC Claimed on Solana (0x{}...)! Sig: {}",
                                            &hash_hex[..8],
                                            tx_sig
                                        ))
                                        .await;
                                }
                                settle_solana_claim_record(&ctx_clone, swap_id, &swap_id_hex, hash160, &hash_hex, &secret, is_pending).await;
                                break;
                            }
                            Err(e) => {
                                warn!("[SOLANA-CLAIM] Claim tx {} confirmation wait failed: {}", tx_sig, e);
                            }
                        }
                    }
                    Err(e) => {
                        // Check account-not-found / already-closed BEFORE already-claimed so ambiguous
                        // closed-PDA messages never falsely settle a refunded swap as Claimed.
                        if e.contains("account not found") || e.contains("already closed") {
                            if let Some(ref sig) = last_claim_sig {
                                if watcher.confirm_transaction(sig, 30).await.is_ok() {
                                    let is_pending = matches!(
                                        check_own_claim_pending_withdrawal(&ctx_clone, watcher, swap_id).await,
                                        PendingClaimState::OwnClaimFreeze
                                    );
                                    settle_solana_claim_record(&ctx_clone, swap_id, &swap_id_hex, hash160, &hash_hex, &secret, is_pending).await;
                                    break;
                                }
                            }
                            if let Some((_, rec_sec)) = watcher.recover_secret_for_swap(&ctx_clone.orderbook, swap_id, &hash160).await {
                                if hex::decode(crate::core::strip_0x_prefix(&rec_sec))
                                    .map(|b| b.len() == 32 && crate::core::keys::hash160(&b) == hash160)
                                    .unwrap_or(false)
                                {
                                    settle_solana_claim_record(&ctx_clone, swap_id, &swap_id_hex, hash160, &hash_hex, &secret, false).await;
                                    break;
                                }
                            }
                            warn!(
                                "[SOLANA-CLAIM] Swap PDA 0x{} already closed without confirmed claim proof; stopping claim loop without marking Settled",
                                &swap_id_hex[..8]
                            );
                            break;
                        }
                        if e.contains("already claimed")
                            || e.contains("AlreadyClaimed")
                            || e.contains("PendingWithdrawal")
                        {
                            match check_own_claim_pending_withdrawal(&ctx_clone, watcher, swap_id).await {
                                PendingClaimState::OwnClaimFreeze => {
                                    settle_solana_claim_record(&ctx_clone, swap_id, &swap_id_hex, hash160, &hash_hex, &secret, true).await;
                                }
                                PendingClaimState::BuyerRefundOrForeignFreeze => {
                                    warn!(
                                        "[SOLANA-CLAIM] Swap PDA 0x{} PendingWithdrawal is a Buyer Refund or foreign freeze; not settling as Claimed",
                                        &swap_id_hex[..8]
                                    );
                                }
                                PendingClaimState::NotPending => {
                                    if e.contains("already claimed") || e.contains("AlreadyClaimed") {
                                        settle_solana_claim_record(&ctx_clone, swap_id, &swap_id_hex, hash160, &hash_hex, &secret, false).await;
                                    }
                                }
                            }
                            break;
                        }
                        let e_low = e.to_lowercase();
                        // Timelock safety buffer is a transient guard, NEVER a fatal abort!
                        if e_low.contains("safety buffer") || e_low.contains("imminently expiring") {
                            warn!("[SOLANA-CLAIM] Claim deferred by timelock safety buffer (0x{}...): {}", &hash_hex[..8], e);
                            tokio::time::sleep(tokio::time::Duration::from_secs(60)).await;
                            continue;
                        }
                        if e_low.contains("already refunded")
                            || e_low.contains("timelock has expired")
                            || e_low.contains("cannot claim expired")
                            || e_low.contains("timelockexpired")
                            || e_low.contains("invalidsecret")
                            || e_low.contains("invalidauthority")
                        {
                            // Preserve active Seller state if own TRU HTLC is still unspent on-chain
                            // so `sweep_expired_refunds` refunds Seller's TRU safely.
                            let keep_for_tru_refund = has_own_unspent_tru_htlc(&ctx_clone, &hash160).await;
                            if keep_for_tru_refund {
                                warn!(
                                    "[SOLANA-CLAIM] Claim failed ({}) for 0x{}, but Seller TRU HTLC is still unspent; preserving status=0 step=3 for autonomous TRU refund.",
                                    e, &hash_hex[..8]
                                );
                                ctx_clone.tui.log(format!("[SolanaHTLC] Claim stopped ({}); waiting for TRU timelock refund (0x{}...)", e, &hash_hex[..8])).await;
                            } else {
                                ctx_clone.orderbook.purge_secret(&hash_hex).await;
                                ctx_clone.orderbook.purge_secret(&swap_id_hex).await;
                                let mut v = ctx_clone.vault.lock().await;
                                if let Ok(mut recs) = v.load_records() {
                                    for r in &mut recs {
                                        if r.hash160 == hash160 {
                                            if r.step < 4 { r.step = 4; }
                                            r.status = 3;
                                            zeroize::Zeroize::zeroize(&mut r.secret);
                                        }
                                    }
                                    let _ = v.save_records(&recs);
                                }
                                ctx_clone.tui.log(format!("[SolanaHTLC] Swap 0x{}... claim aborted ({})", &hash_hex[..8], e)).await;
                            }
                            break;
                        }
                        warn!(
                            "[SOLANA-CLAIM] Claim attempt pending (0x{}...): {}",
                            &hash_hex[..8],
                            e
                        );
                    }
                }
            }
            tokio::time::sleep(tokio::time::Duration::from_secs(5)).await;
        }
    });
}

