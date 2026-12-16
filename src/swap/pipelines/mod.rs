pub mod base;
pub mod solana;

pub use base::BasePipeline;
pub use solana::SolanaPipeline;

/// Returns expected minimum USDC atoms for an active Seller SwapRecord (`direction == 1, status == 0`), failing closed otherwise.
pub(crate) fn expected_seller_usdc_atomic(
    recs: &[crate::wallet::keystore::SwapRecord],
    hash160: &[u8; 20],
) -> Option<u64> {
    recs.iter()
        .find(|r| r.hash160 == *hash160 && r.direction == 1 && r.status == 0)
        .and_then(|r| (r.usdc_atomic > 0).then_some(r.usdc_atomic))
}

/// Returns `true` when the secret preimage for `hash160` is already publicly exposed on the
/// Lock-free variant for callers that already hold `ctx.vault` and have loaded `records` + `own_pks`.
/// NEVER locks `ctx.vault`, eliminating any possibility of non-reentrant tokio Mutex self-deadlock.
pub(crate) async fn is_tru_secret_already_public_with_pubkeys(
    ctx: &crate::swap::context::SwapContext,
    records: &[crate::wallet::keystore::SwapRecord],
    own_pks: &[[u8; 33]],
    hash160: &[u8; 20],
    hash_hex: &str,
) -> bool {
    let is_responder_seller = records
        .iter()
        .any(|r| r.hash160 == *hash160 && r.direction == 1 && r.status == 0 && r.secret == [0u8; 32]);
    if is_responder_seller {
        return true;
    }
    if let Some(scanner) = ctx.block_scanner.read().await.clone() {
        if scanner.get_swap_secret(hash_hex).await.is_some() {
            return true;
        }
        if scanner.get_all_swaps().await.into_iter().any(|s| {
            s.hash160_hex.eq_ignore_ascii_case(hash_hex)
                && s.is_spent
                && (s.status == crate::tru_p2p::scanner::SwapStatus::Claimed || s.secret_hex.is_some())
                && hex::decode(s.raw_script.trim())
                    .ok()
                    .and_then(|raw| crate::core::script::inspect_canonical_htlc_script(&raw))
                    .map(|p| p.hash160 == *hash160 && own_pks.contains(&p.refund_pubkey))
                    .unwrap_or(false)
        }) {
            return true;
        }
    }
    false
}

/// Checks if the swap's secret is already public on the TRU chain (mempool/block reveal or
/// Responder Seller record that only learns `secret` from TRU).
pub(crate) async fn is_tru_secret_already_public(
    ctx: &crate::swap::context::SwapContext,
    hash160: &[u8; 20],
    hash_hex: &str,
) -> bool {
    let (records, own_pks) = {
        let mut v = ctx.vault.lock().await;
        let recs = v.load_records().unwrap_or_default();
        let pks = crate::swap::tru::TruValidator::collect_vault_tru_pubkeys(&mut v);
        (recs, pks)
    };
    is_tru_secret_already_public_with_pubkeys(ctx, &records, &own_pks, hash160, hash_hex).await
}

/// Validates on-chain counter-chain HTLC terms before allowing Seller to publish `secret`.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn verify_counterchain_claim_terms(
    expected_usdc_atomic: u64,
    onchain_amount_atomic: u128,
    expected_hash160: &[u8; 20],
    onchain_hash160: &[u8; 20],
    token_matches: bool,
    onchain_timelock: u64,
) -> Result<(), String> {
    verify_counterchain_claim_terms_with_options(
        expected_usdc_atomic,
        onchain_amount_atomic,
        expected_hash160,
        onchain_hash160,
        token_matches,
        onchain_timelock,
        false,
    )
}

/// Validates on-chain counter-chain HTLC terms before Seller claims USDC.
/// When `secret_already_public_on_tru` is `true` (e.g., Responder Seller after Buyer claimed TRU),
/// bypasses `MIN_COUNTERCHAIN_CLAIM_BUFFER_SECS` so Seller can claim right up to expiry.
pub(crate) fn verify_counterchain_claim_terms_with_options(
    expected_usdc_atomic: u64,
    onchain_amount_atomic: u128,
    expected_hash160: &[u8; 20],
    onchain_hash160: &[u8; 20],
    token_matches: bool,
    onchain_timelock: u64,
    secret_already_public_on_tru: bool,
) -> Result<(), String> {
    if expected_usdc_atomic == 0 {
        return Err("Expected USDC atomic amount is zero".to_string());
    }
    if !token_matches {
        return Err("On-chain HTLC token does not match configured USDC".to_string());
    }
    if *expected_hash160 == [0u8; 20] || *onchain_hash160 != *expected_hash160 {
        return Err("On-chain HTLC hash160 does not match swap hash160".to_string());
    }
    if onchain_amount_atomic < expected_usdc_atomic as u128 {
        return Err(format!(
            "Underfunded counter-chain HTLC: got {} atomic USDC, expected at least {} atomic USDC",
            onchain_amount_atomic, expected_usdc_atomic
        ));
    }
    let now_sec = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    if secret_already_public_on_tru {
        if onchain_timelock <= now_sec {
            return Err(format!(
                "Counter-chain HTLC timelock {} has expired (now={})",
                onchain_timelock, now_sec
            ));
        }
        return Ok(());
    }
    let min_buffer = crate::core::script::MIN_COUNTERCHAIN_CLAIM_BUFFER_SECS as u64;
    if onchain_timelock <= now_sec.saturating_add(min_buffer) {
        return Err(format!(
            "Counter-chain HTLC timelock {} expires in <= {}s (minimum safety margin is {}s before revealing preimage)",
            onchain_timelock,
            onchain_timelock.saturating_sub(now_sec),
            min_buffer
        ));
    }
    Ok(())
}

/// Marks a Taker Buyer swap permanently aborted (`status = 2`) when pre-lock verification hits an
/// unrecoverable asymmetric timelock/address violation so the 2s worker loop stops re-spawning.
pub(crate) async fn mark_taker_buyer_permanent_abort(
    ctx: &crate::swap::context::SwapContext,
    hash160: [u8; 20],
) {
    let mut v = ctx.vault.lock().await;
    if let Ok(mut recs) = v.load_records() {
        let mut modified = false;
        for r in &mut recs {
            if r.hash160 == hash160 && r.direction == 2 && r.status == 0 && r.step < 3 {
                r.status = 2;
                zeroize::Zeroize::zeroize(&mut r.secret);
                modified = true;
            }
        }
        if modified {
            let _ = v.save_records(&recs);
        }
    }
}

/// Returns true when `verify_counterchain_claim_terms` rejected a claim due to an expired
/// or insufficient timelock safety margin, so claim loops back off for 60s instead of spamming RPCs.
pub(crate) fn is_timelock_safety_backoff_reason(reason: &str) -> bool {
    let low = reason.to_ascii_lowercase();
    low.contains("expire") || low.contains("safety margin") || low.contains("safety buffer")
}

pub(crate) async fn promote_recovered_buyer_lock(
    ctx: &crate::swap::context::SwapContext,
    hash160: [u8; 20],
    hash_hex: &str,
    swap_id: &str,
    beneficiary: &str,
    timelock: u32,
    account_index: u32,
) {
    ctx.orderbook.record_confirmed_base_swap_id(hash_hex, swap_id).await;
    let clean_sid = crate::core::strip_0x_prefix(swap_id);
    if let Ok(b) = hex::decode(clean_sid) {
        if b.len() == 32 && !b.iter().all(|&x| x == 0) {
            let mut v = ctx.vault.lock().await;
            if let Ok(mut recs) = v.load_records() {
                let mut dirty = false;
                for r in &mut recs {
                    if r.hash160 == hash160 && r.status == 0 {
                        r.swap_id.copy_from_slice(&b);
                        if !beneficiary.is_empty() {
                            r.beneficiary = beneficiary.to_string();
                        }
                        r.account_index = account_index;
                        r.step = 3;
                        if timelock > 0 {
                            r.timelock = timelock;
                        }
                        dirty = true;
                    }
                }
                if dirty {
                    let _ = v.save_records(&recs);
                }
            }
        }
    }
}

/// Checks if TRU HTLC or counter-chain swap was already claimed/locked for `hash160` before locking again.
pub(crate) async fn recover_existing_base_lock(
    ctx: &crate::swap::context::SwapContext,
    signer: &crate::chains::evm::EvmSigner,
    hash160: [u8; 20],
    hash_hex: &str,
    min_amount_atomic: u64,
    fallback_beneficiary: &str,
    account_index: u32,
) -> Option<String> {
    let scanner_opt = ctx.block_scanner.read().await.clone();
    if let Some(scanner) = scanner_opt.as_ref() {
        let own_pks = crate::swap::tru::TruValidator::load_all_vault_tru_pubkeys(&ctx.vault).await;
        let all_swaps = scanner.get_all_swaps().await;
        if let Some(true) = crate::swap::tru::TruValidator::classify_buyer_spent_htlc(&all_swaps, &hash160, 1, &own_pks) {
            let mut v = ctx.vault.lock().await;
            if let Ok(mut recs) = v.load_records() {
                let mut modified = false;
                for r in &mut recs {
                    if r.hash160 == hash160 && r.direction == 2 && r.status == 0 {
                        r.status = 1;
                        r.step = 4;
                        modified = true;
                    }
                }
                if modified {
                    let _ = v.save_records(&recs);
                }
            }
            return Some(format!("tru_claimed:{}", hash_hex));
        }
    }
    let mut candidates = Vec::new();
    if let Some(sid) = ctx.orderbook.get_base_swap_id(hash_hex).await {
        candidates.push(sid);
    }
    if let Some(sid) = signer
        .resolve_onchain_swap_id_filtered(hash_hex, 302_400, min_amount_atomic.max(1), Some(signer.address()), None)
        .await
    {
        if !candidates.iter().any(|c| c.eq_ignore_ascii_case(&sid)) {
            candidates.push(sid);
        }
    }
    for sid in candidates {
        if let Ok(Some((claimed, refunded))) = signer.query_swap_status(&sid).await {
            if refunded {
                continue;
            }
            let Ok(Some(sender)) = signer.query_swap_sender(&sid).await else { continue; };
            if !sender.eq_ignore_ascii_case(signer.address()) {
                continue;
            }
            if claimed {
                ctx.orderbook.mark_base_swap_claimed(&sid).await;
                if let Ok(Some((ben, tok, amt, on_h160, on_tl))) = signer.query_swap_claim_terms(&sid).await {
                    if on_h160 == hash160 && tok.eq_ignore_ascii_case(signer.usdc_contract()) && amt >= min_amount_atomic as u128 {
                        let eff_ben = if ben.is_empty() { fallback_beneficiary } else { ben.as_str() };
                        promote_recovered_buyer_lock(ctx, hash160, hash_hex, &sid, eff_ben, on_tl.min(u32::MAX as u64) as u32, account_index).await;
                        return Some(sid);
                    }
                }
                continue;
            }
            if let Ok(Some((ben, tok, amt, on_h160, on_tl))) = signer.query_swap_claim_terms(&sid).await {
                if on_h160 == hash160
                    && tok.eq_ignore_ascii_case(signer.usdc_contract())
                    && amt >= min_amount_atomic as u128
                {
                    let eff_ben = if ben.is_empty() { fallback_beneficiary } else { ben.as_str() };
                    promote_recovered_buyer_lock(
                        ctx,
                        hash160,
                        hash_hex,
                        &sid,
                        eff_ben,
                        on_tl.min(u32::MAX as u64) as u32,
                        account_index,
                    )
                    .await;
                    return Some(sid);
                }
            }
        }
    }
    None
}

/// Checks if TRU HTLC or Solana HTLC was already claimed/locked for `own_sol_addr` before locking again.
pub(crate) async fn recover_existing_solana_lock(
    ctx: &crate::swap::context::SwapContext,
    watcher: &crate::chains::solana::SolanaWatcher,
    hash160: [u8; 20],
    hash_hex: &str,
    min_amount_atomic: u64,
    own_sol_addr: &str,
    account_index: u32,
) -> Option<String> {
    let scanner_opt = ctx.block_scanner.read().await.clone();
    if let Some(scanner) = scanner_opt.as_ref() {
        let own_pks = crate::swap::tru::TruValidator::load_all_vault_tru_pubkeys(&ctx.vault).await;
        let all_swaps = scanner.get_all_swaps().await;
        if let Some(true) = crate::swap::tru::TruValidator::classify_buyer_spent_htlc(&all_swaps, &hash160, 1, &own_pks) {
            let mut v = ctx.vault.lock().await;
            if let Ok(mut recs) = v.load_records() {
                let mut modified = false;
                for r in &mut recs {
                    if r.hash160 == hash160 && r.direction == 2 && r.status == 0 {
                        r.status = 1;
                        r.step = 4;
                        modified = true;
                    }
                }
                if modified {
                    let _ = v.save_records(&recs);
                }
            }
            return Some(format!("tru_claimed:{}", hash_hex));
        }
    }
    let mut candidates = Vec::new();
    if let Some(sid) = ctx.orderbook.get_base_swap_id(hash_hex).await {
        candidates.push(sid);
    }
    if let Some(sid) = watcher
        .resolve_onchain_swap_id_filtered(hash_hex, min_amount_atomic.max(1), Some(own_sol_addr), None)
        .await
    {
        if !candidates.iter().any(|c| c.eq_ignore_ascii_case(&sid)) {
            candidates.push(sid);
        }
    }
    for sid in candidates {
        let Ok(b) = hex::decode(crate::core::strip_0x_prefix(&sid)) else { continue; };
        let Ok(sid_bytes) = <[u8; 32]>::try_from(b.as_slice()) else { continue; };
        if sid_bytes == [0u8; 32] {
            continue;
        }
        if let Ok((sender_bytes, recv_bytes)) = watcher.get_swap_parties(sid_bytes).await {
            if crate::core::keys::base58_encode(&sender_bytes) != own_sol_addr {
                continue;
            }
            if let Ok((_, amt, on_h160, on_tl)) = watcher.get_swap_claim_terms(sid_bytes).await {
                if on_h160 == hash160 && amt >= min_amount_atomic {
                    let recv_b58 = crate::core::keys::base58_encode(&recv_bytes);
                    promote_recovered_buyer_lock(
                        ctx,
                        hash160,
                        hash_hex,
                        &sid,
                        &recv_b58,
                        on_tl.min(u32::MAX as u64) as u32,
                        account_index,
                    )
                    .await;
                    return Some(sid);
                }
            }
        }
        if let Some((_, secret_hex)) = watcher.recover_secret_for_swap(&ctx.orderbook, sid_bytes, &hash160).await {
            ctx.orderbook.register_secret(hash_hex, &secret_hex).await;
            promote_recovered_buyer_lock(ctx, hash160, hash_hex, &sid, "", 0, account_index).await;
            return Some(sid);
        }
    }
    None
}

/// Verifies a counter-chain `swap_id` on-chain against `expected_usdc_atomic`, vault ownership, and `hash160`.
pub(crate) async fn verify_resolved_seller_swap_id(
    ctx: &crate::swap::context::SwapContext,
    account_index: u32,
    is_solana: bool,
    hash160: &[u8; 20],
    expected_usdc_atomic: u64,
    swap_id_str: &str,
) -> Result<(), String> {
    if expected_usdc_atomic == 0 {
        return Err("Expected USDC atomic amount is zero".to_string());
    }
    let hash_hex = hex::encode(hash160).to_lowercase();
    let secret_public = is_tru_secret_already_public(ctx, hash160, &hash_hex).await;
    if is_solana {
        let mut sid = [0u8; 32];
        let b = hex::decode(crate::core::strip_0x_prefix(swap_id_str)).map_err(|e| e.to_string())?;
        if b.len() != 32 { return Err("Invalid Solana swap_id length".to_string()); }
        sid.copy_from_slice(&b);
        let watcher = ctx.solana_watcher.read().await.clone().ok_or_else(|| "Solana watcher unavailable".to_string())?;
        let (recv_bytes, amount_atomic, onchain_h160, onchain_tl) = watcher.get_swap_claim_terms(sid).await?;
        let recv_b58 = crate::core::keys::base58_encode(&recv_bytes);
        let in_vault = {
            let mut v = ctx.vault.lock().await;
            v.get_accounts().unwrap_or_default().into_iter().any(|a| a.solana_address == recv_b58)
        };
        if !in_vault {
            return Err(format!("On-chain Solana receiver {} not in vault", recv_b58));
        }
        verify_counterchain_claim_terms_with_options(
            expected_usdc_atomic,
            amount_atomic as u128,
            hash160,
            &onchain_h160,
            true,
            onchain_tl,
            secret_public,
        )
    } else {
        let signer = ctx.get_evm_signer_for_account(account_index).await?;
        let (ben, tok, amount_atomic, onchain_h160, onchain_tl) = signer
            .query_swap_claim_terms(swap_id_str).await?
            .ok_or_else(|| "Swap not found on BaseHTLC".to_string())?;
        let in_vault = {
            let mut v = ctx.vault.lock().await;
            v.get_accounts().unwrap_or_default().into_iter().any(|a| a.base_address.eq_ignore_ascii_case(&ben))
        };
        if !in_vault {
            return Err(format!("On-chain Base beneficiary {} not in vault", ben));
        }
        verify_counterchain_claim_terms_with_options(
            expected_usdc_atomic,
            amount_atomic,
            hash160,
            &onchain_h160,
            tok.eq_ignore_ascii_case(signer.usdc_contract()),
            onchain_tl,
            secret_public,
        )
    }
}

/// Resolves and verifies a Seller counter-chain swap ID from orderbook or on-chain before saving or claiming.
pub(crate) async fn resolve_and_verify_seller_swap_id(
    ctx: &crate::swap::context::SwapContext,
    account_index: u32,
    is_solana: bool,
    hash160: &[u8; 20],
    swap_id_bytes: [u8; 32],
    has_real_swap_id: bool,
    expected_usdc_atomic: u64,
) -> Option<String> {
    let hash_hex = hex::encode(hash160).to_lowercase();
    if has_real_swap_id {
        let cand = hex::encode(swap_id_bytes);
        if verify_resolved_seller_swap_id(ctx, account_index, is_solana, hash160, expected_usdc_atomic, &cand).await.is_ok() {
            return Some(cand);
        }
    }
    if let Some(sid) = ctx.orderbook.get_base_swap_id(&hash_hex).await {
        if verify_resolved_seller_swap_id(ctx, account_index, is_solana, hash160, expected_usdc_atomic, &sid).await.is_ok() {
            return Some(sid);
        }
    }
    let resolved = if is_solana {
        let own_sol = {
            let mut v = ctx.vault.lock().await;
            v.get_account_solana_address(account_index).ok()
        };
        let watcher_opt = ctx.solana_watcher.read().await.clone();
        if let Some(w) = watcher_opt.as_ref() {
            w.resolve_onchain_swap_id_filtered(&hash_hex, expected_usdc_atomic.max(1), None, own_sol.as_deref())
                .await
                .unwrap_or_default()
        } else { String::new() }
    } else if let Ok(s) = ctx.get_evm_signer_for_account(account_index).await {
        s.resolve_onchain_swap_id_filtered(&hash_hex, 302_400, expected_usdc_atomic.max(1), None, Some(s.address()))
            .await
            .unwrap_or_default()
    } else { String::new() };
    if resolved.is_empty() { return None; }
    verify_resolved_seller_swap_id(ctx, account_index, is_solana, hash160, expected_usdc_atomic, &resolved).await.ok().map(|()| resolved)
}

/// Outcome of evaluating existing swap records before executing a maker USDC lock.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum MakerLockGate {
    /// No terminal or prior lock record prevents proceeding (`Option<u32>` = existing `account_index`).
    Proceed(Option<u32>),
    /// Swap was already locked at `step >= 3` while still active (`status == 0`); resume watch instead of re-locking.
    ResumeWatch(u32),
    /// Swap already reached a non-active state (`status != 0`); abort without locking USDC.
    AbortNonActive(u8),
}

/// Evaluates whether a maker pipeline may lock counter-chain USDC for `hash160`.
pub(crate) fn evaluate_maker_lock_gate(
    recs: &[crate::wallet::keystore::SwapRecord],
    hash160: &[u8; 20],
) -> MakerLockGate {
    if let Some(r) = recs.iter().find(|r| r.hash160 == *hash160) {
        if r.status != 0 {
            MakerLockGate::AbortNonActive(r.status)
        } else if r.step >= 3 {
            MakerLockGate::ResumeWatch(r.account_index)
        } else {
            MakerLockGate::Proceed(Some(r.account_index))
        }
    } else {
        MakerLockGate::Proceed(None)
    }
}

#[cfg(test)]
mod tests {
    use super::{evaluate_maker_lock_gate, MakerLockGate};
    use crate::wallet::keystore::SwapRecord;

    fn mk_rec(hash: u8, step: u8, status: u8, acc: u32) -> SwapRecord {
        SwapRecord {
            swap_id: [0; 32],
            secret: [0; 32],
            hash160: [hash; 20],
            direction: 2,
            step,
            status,
            tru_atoms: 100_000_000,
            usdc_atomic: 1_000_000,
            timelock: 1_900_000_000,
            created_at: 1_700_000_000,
            beneficiary: String::new(),
            account_index: acc,
        }
    }

    #[test]
    fn test_maker_lock_gate_blocks_non_active_and_resumes_step3() {
        let target = [0x42; 20];
        assert_eq!(evaluate_maker_lock_gate(&[], &target), MakerLockGate::Proceed(None));
        assert_eq!(
            evaluate_maker_lock_gate(&[mk_rec(0x42, 2, 0, 3)], &target),
            MakerLockGate::Proceed(Some(3))
        );
        assert_eq!(
            evaluate_maker_lock_gate(&[mk_rec(0x42, 3, 0, 2)], &target),
            MakerLockGate::ResumeWatch(2)
        );
        for term_status in [1u8, 2u8, 3u8, 4u8] {
            assert_eq!(
                evaluate_maker_lock_gate(&[mk_rec(0x42, 3, term_status, 1)], &target),
                MakerLockGate::AbortNonActive(term_status)
            );
            assert_eq!(
                evaluate_maker_lock_gate(&[mk_rec(0x42, 2, term_status, 1)], &target),
                MakerLockGate::AbortNonActive(term_status)
            );
        }
    }

    #[test]
    fn test_timelock_safety_backoff_matches_verify_counterchain_claim_terms_error() {
        let h = [0x11u8; 20];
        let now_sec = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let err = super::verify_counterchain_claim_terms(1_000_000, 1_000_000, &h, &h, true, now_sec + 60)
            .expect_err("near-expiry timelock must be rejected when secret not public");
        assert!(
            super::is_timelock_safety_backoff_reason(&err),
            "Backoff matcher must match verify_counterchain_claim_terms error: {}",
            err
        );
        assert!(
            super::verify_counterchain_claim_terms_with_options(
                1_000_000,
                1_000_000,
                &h,
                &h,
                true,
                now_sec + 60,
                true,
            )
            .is_ok(),
            "Responder Seller / already-public TRU secret must be allowed to claim USDC inside final 30m"
        );
        let expired_err = super::verify_counterchain_claim_terms_with_options(
            1_000_000,
            1_000_000,
            &h,
            &h,
            true,
            now_sec.saturating_sub(5),
            true,
        )
        .expect_err("expired timelock must still fail");
        assert!(super::is_timelock_safety_backoff_reason(&expired_err));
        assert!(!super::is_timelock_safety_backoff_reason("Underfunded counter-chain HTLC"));
    }
}

