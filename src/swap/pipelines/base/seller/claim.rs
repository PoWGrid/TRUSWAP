use std::sync::Arc;
use tokio::sync::Mutex;
use tracing::{info, warn};

use crate::swap::context::SwapContext;

/// Claims USDC on BaseHTLC contract using the secret.
pub async fn claim_usdc_on_base(
    ctx: &SwapContext,
    hash160: [u8; 20],
    base_swap_id: String,
    secret: [u8; 32],
) {
    if hash160 == [0u8; 20] || secret == [0u8; 32] || crate::core::keys::hash160(&secret) != hash160 {
        warn!("[EVM-CLAIM] Rejected claim_usdc_on_base: secret preimage does not match hash160 or is zero");
        return;
    }
    let clean_swap_id = crate::api::handlers::htlc_lock_common::normalize_hex_hash(&base_swap_id);
    if clean_swap_id.len() != 64 || clean_swap_id.chars().all(|c| c == '0') || hex::decode(&clean_swap_id).is_err() {
        warn!("[EVM-CLAIM] Rejected claim_usdc_on_base: invalid or zero base_swap_id {:?}", base_swap_id);
        return;
    }
    let hash_hex = hex::encode(hash160).to_lowercase();
    let guard_key = format!("{}:{}", clean_swap_id, hash_hex);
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
        struct ClaimGuard {
            guards: Arc<Mutex<std::collections::HashSet<String>>>,
            key: String,
        }
        impl Drop for ClaimGuard {
            fn drop(&mut self) {
                let g = self.guards.clone();
                let k = self.key.clone();
                tokio::spawn(async move {
                    let mut guards = g.lock().await;
                    guards.remove(&k);
                });
            }
        }
        let _guard = ClaimGuard {
            guards: ctx_clone.active_claim_guards.clone(),
            key: key_clone,
        };

        let (mut target_acc_idx, expected_usdc_atomic) = {
            let v = ctx_clone.vault.lock().await;
            let recs = v.load_records().unwrap_or_default();
            let Some(exp) = crate::swap::pipelines::expected_seller_usdc_atomic(&recs, &hash160) else {
                warn!("[SECURITY DEFENSE] Aborting claim_usdc_on_base for 0x{}: missing active Seller record or zero expected USDC", &hash_hex[..8]);
                return;
            };
            let idx = recs.iter()
                .find(|r| r.hash160 == hash160 && r.direction == 1 && r.status == 0)
                .map(|r| r.account_index)
                .unwrap_or_else(|| v.get_active_account_index());
            (idx, exp)
        };

        for _ in 0..600 {
            let mut signer_opt = ctx_clone.get_evm_signer_for_account(target_acc_idx).await.ok();
            let Some(check_signer) = signer_opt.clone() else {
                tokio::time::sleep(tokio::time::Duration::from_secs(5)).await;
                continue;
            };
            let secret_public =
                crate::swap::pipelines::is_tru_secret_already_public(&ctx_clone, &hash160, &hash_hex)
                    .await;
            match check_signer.query_swap_claim_terms(&base_swap_id).await {
                Ok(Some((bene_addr, onchain_tok, amount_atomic, onchain_h160, onchain_tl))) => {
                    if let Err(reason) = crate::swap::pipelines::verify_counterchain_claim_terms_with_options(
                        expected_usdc_atomic,
                        amount_atomic,
                        &hash160,
                        &onchain_h160,
                        onchain_tok.eq_ignore_ascii_case(check_signer.usdc_contract()),
                        onchain_tl,
                        secret_public,
                    ) {
                        warn!("[SECURITY DEFENSE] Aborting BaseHTLC claim for 0x{}: {}", &hash_hex[..8], reason);
                        ctx_clone.tui.log(format!("[SECURITY DEFENSE] Aborted BaseHTLC claim (0x{}...): {}", &hash_hex[..8], reason)).await;
                        // Back off holding ClaimGuard on timelock safety margin failure to avoid 2s RPC spam
                        if crate::swap::pipelines::is_timelock_safety_backoff_reason(&reason) {
                            tokio::time::sleep(tokio::time::Duration::from_secs(60)).await;
                        }
                        return;
                    }
                    let mut matched_bene = false;
                    {
                        let mut v = ctx_clone.vault.lock().await;
                        if let Ok(accounts) = v.get_accounts() {
                            for a in accounts {
                                if a.base_address.eq_ignore_ascii_case(&bene_addr) {
                                    target_acc_idx = a.index;
                                    matched_bene = true;
                                    break;
                                }
                            }
                        }
                    }
                    if !matched_bene {
                        // P0-5 defense: never purge secret or mark swap Failed on beneficiary mismatch,
                        // because an attacker can lock a decoy HTLC under our public hash160 to another beneficiary.
                        warn!(
                            "[SECURITY DEFENSE] Aborting BaseHTLC claim for 0x{} (swap_id {}): on-chain beneficiary {} not in vault; preserving local secret/state",
                            &hash_hex[..8],
                            &clean_swap_id[..8],
                            bene_addr
                        );
                        ctx_clone.tui.log(format!("[BaseHTLC] Claim skipped: on-chain beneficiary {} not in vault", bene_addr)).await;
                        tokio::time::sleep(tokio::time::Duration::from_secs(30)).await;
                        return;
                    }
                    signer_opt = ctx_clone.get_evm_signer_for_account(target_acc_idx).await.ok();
                }
                Ok(None) | Err(_) => {
                    tokio::time::sleep(tokio::time::Duration::from_secs(5)).await;
                    continue;
                }
            }
            if let Some(ref s) = signer_opt {
                let wei = s.get_eth_balance_wei(None).await.unwrap_or(0);
                if wei < 50_000_000_000_000 {
                    // Release vault mutex BEFORE calling get_evm_signer_for_account (prevents non-reentrant self-deadlock).
                    let alt_indices: Vec<u32> = {
                        let mut v = ctx_clone.vault.lock().await;
                        v.get_accounts()
                            .map(|accs| {
                                accs.into_iter()
                                    .filter(|a| a.index != target_acc_idx)
                                    .map(|a| a.index)
                                    .collect()
                            })
                            .unwrap_or_default()
                    };
                    for idx in alt_indices {
                        if let Ok(alt_s) = ctx_clone.get_evm_signer_for_account(idx).await {
                            if alt_s.get_eth_balance_wei(None).await.unwrap_or(0) >= 50_000_000_000_000 {
                                signer_opt = Some(alt_s);
                                break;
                            }
                        }
                    }
                }
            }

            if let Some(signer) = signer_opt {
                let signer_min_buf = if secret_public {
                    0
                } else {
                    crate::core::script::MIN_SIGNER_CLAIM_BUFFER_SECS
                };
                match signer
                    .claim_swap_with_min_buffer(&base_swap_id, &secret, signer_min_buf)
                    .await
                {
                    Ok(tx_hash) => {
                        info!("[EVM-CLAIM] Awaiting on-chain confirmation for claim tx {}...", tx_hash);
                        match signer.wait_for_receipt(&tx_hash, 60).await {
                            Ok(_) => {
                                ctx_clone
                                    .tui
                                    .log(format!(
                                        "USDC Claimed on Base (0x{}...)! TX: {}",
                                        &hash_hex[..hash_hex.len().min(8)],
                                        tx_hash
                                    ))
                                    .await;
                                ctx_clone
                                    .orderbook
                                    .record_confirmed_base_swap_id(&hash_hex, &base_swap_id)
                                    .await;
                                ctx_clone
                                    .orderbook
                                    .mark_base_swap_claimed(&base_swap_id)
                                    .await;
                                ctx_clone.orderbook.purge_secret(&hash_hex).await;
                                ctx_clone.orderbook.purge_secret(&clean_swap_id).await;
                                let mut v = ctx_clone.vault.lock().await;
                                if let Ok(mut recs) = v.load_records() {
                                    for r in &mut recs {
                                        if r.hash160 == hash160 {
                                            r.step = 4;
                                            r.status = 1;
                                            r.account_index = target_acc_idx;
                                            r.secret.copy_from_slice(&*secret);
                                            let clean_id = base_swap_id.strip_prefix("0x").unwrap_or(&base_swap_id);
                                            if let Ok(b) = hex::decode(clean_id) {
                                                if b.len() == 32 {
                                                    r.swap_id.copy_from_slice(&b);
                                                }
                                            }
                                        }
                                    }
                                    let _ = v.save_records(&recs);
                                }
                                break;
                            }
                            Err(e) => {
                                warn!("[EVM-CLAIM] Claim tx {} receipt wait failed or reverted: {}", tx_hash, e);
                                tokio::time::sleep(tokio::time::Duration::from_secs(5)).await;
                            }
                        }
                    }
                    Err(e) => {
                        if e.contains("already claimed") || e.contains("AlreadyClaimed") {
                            ctx_clone
                                .orderbook
                                .record_confirmed_base_swap_id(&hash_hex, &base_swap_id)
                                .await;
                            ctx_clone
                                .orderbook
                                .mark_base_swap_claimed(&base_swap_id)
                                .await;
                            ctx_clone.orderbook.purge_secret(&hash_hex).await;
                            ctx_clone.orderbook.purge_secret(&clean_swap_id).await;
                            let mut v = ctx_clone.vault.lock().await;
                            if let Ok(mut recs) = v.load_records() {
                                for r in &mut recs {
                                    if r.hash160 == hash160 {
                                        r.step = 4;
                                        r.status = 1;
                                        r.account_index = target_acc_idx;
                                        r.secret.copy_from_slice(&*secret);
                                        let clean_id = base_swap_id.strip_prefix("0x").unwrap_or(&base_swap_id);
                                        if let Ok(b) = hex::decode(clean_id) {
                                            if b.len() == 32 {
                                                r.swap_id.copy_from_slice(&b);
                                            }
                                        }
                                    }
                                }
                                let _ = v.save_records(&recs);
                            }
                            break;
                        }
                        let e_low = e.to_lowercase();
                        // Timelock safety buffer is a transient guard, NEVER a fatal abort!
                        if e_low.contains("safety buffer") || e_low.contains("imminently expiring") {
                            warn!("[EVM-CLAIM] Claim deferred by timelock safety buffer (0x{}...): {}", &hash_hex[..hash_hex.len().min(8)], e);
                            tokio::time::sleep(tokio::time::Duration::from_secs(60)).await;
                            continue;
                        }
                        if e_low.contains("already refunded")
                            || e_low.contains("does not exist")
                            || e_low.contains("timelock expired")
                            || e_low.contains("timelock has expired")
                            || e_low.contains("invalid preimage secret")
                        {
                            let keep_for_tru_refund = if let Some(scanner) = ctx_clone.block_scanner.read().await.clone() {
                                let own_pks = crate::swap::tru::TruValidator::load_all_vault_tru_pubkeys(&ctx_clone.vault).await;
                                if own_pks.is_empty() {
                                    false
                                } else {
                                    let swaps = scanner.get_all_swaps().await;
                                    let mem = scanner.get_mempool().await;
                                    crate::swap::tru::lock::has_existing_own_tru_htlc(&swaps, &hash160, &own_pks, None, 1)
                                        || crate::swap::tru::lock::has_verified_mempool_own_tru_htlc(&mem, &hash160, &own_pks, None, 1)
                                }
                            } else {
                                false
                            };
                            if keep_for_tru_refund {
                                warn!(
                                    "[EVM-CLAIM] Base claim stopped ({}) for 0x{}, but Seller TRU HTLC is still unspent; preserving status=0 step=3 for autonomous TRU refund.",
                                    e, &hash_hex[..hash_hex.len().min(8)]
                                );
                                ctx_clone.tui.log(format!("[BaseHTLC] Claim stopped ({}); waiting for TRU timelock refund (0x{}...)", e, &hash_hex[..hash_hex.len().min(8)])).await;
                            } else {
                                ctx_clone.orderbook.purge_secret(&hash_hex).await;
                                ctx_clone.orderbook.purge_secret(&clean_swap_id).await;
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
                                ctx_clone.tui.log(format!("[BaseHTLC] Swap 0x{}... claim aborted ({})", &hash_hex[..hash_hex.len().min(8)], e)).await;
                            }
                            break;
                        }
                        warn!("[EVM-CLAIM] Claim on Base attempt failed: {}", e);
                        tokio::time::sleep(tokio::time::Duration::from_secs(5)).await;
                    }
                }
            } else {
                tokio::time::sleep(tokio::time::Duration::from_secs(5)).await;
            }
        }
    });
}

