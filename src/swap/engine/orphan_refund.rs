use std::collections::{HashMap, HashSet};

use crate::chains::solana::SolanaSwapOrder;
use crate::core::script::inspect_canonical_htlc_script;
use crate::swap::pipelines::base::{BaseRefund, BaseSeller};
use crate::swap::pipelines::solana::SolanaRefund;
use crate::swap::tru::refund::TruRefund;
use crate::tru_p2p::scanner::DiscoveredTruSwap;
use crate::wallet::keystore::SwapRecord;

use super::SwapEngine;

const BASE_DEEP_RECOVERY_LOOKBACK_BLOCKS: u64 = 43_200;
const BASE_MAX_RECOVERY_LOOKBACK_BLOCKS: u64 = 302_400; // ~7 days on Base (2s blocks)
const RECOVERY_COOLDOWN_SECS: u64 = 30;
const ORPHAN_REFUND_COOLDOWN_SECS: u64 = 120;

fn deep_recovery_lookback_blocks() -> u64 {
    std::env::var("BASE_DEEP_RECOVERY_LOOKBACK_BLOCKS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map(|v| v.clamp(150, BASE_MAX_RECOVERY_LOOKBACK_BLOCKS))
        .unwrap_or(BASE_DEEP_RECOVERY_LOOKBACK_BLOCKS)
}

/// Computes dynamic Base block lookback (~2s/block + 3600s safety buffer), bounded within `[min_blocks, max_blocks]`.
pub(crate) fn compute_base_lookback_blocks(
    created_at_sec: u64,
    now_sec: u64,
    min_blocks: u64,
    max_blocks: u64,
) -> u64 {
    let hi = max_blocks.max(min_blocks);
    if created_at_sec == 0 || created_at_sec > now_sec {
        return min_blocks.min(hi);
    }
    let age_secs = now_sec.saturating_sub(created_at_sec);
    let est_blocks = (age_secs / 2).saturating_add(1_800);
    est_blocks.clamp(min_blocks, hi)
}

fn unix_now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Returns `true` when `swap_id` holds a Maker SwapRecord's placeholder `order_id = sha256(secret)`
/// rather than a verified counter-chain `swap_id`.
/// Returns `true` when `swap_id` holds a Maker SwapRecord's placeholder `order_id = sha256(secret)`
/// rather than a verified counter-chain `swap_id`.
pub(crate) fn is_placeholder_order_swap_id(swap_id: &[u8; 32], secret: &[u8; 32]) -> bool {
    *secret != [0u8; 32] && *swap_id == crate::core::keys::sha256(secret)
}

pub(crate) fn is_placeholder_order_swap_id_for_record(r: &SwapRecord) -> bool {
    if r.swap_id == [0u8; 32] {
        return true;
    }
    if is_placeholder_order_swap_id(&r.swap_id, &r.secret) {
        return true;
    }
    r.direction == 2 && r.secret == [0u8; 32] && (r.step < 3 || r.timelock == 0)
}

/// Returns true and records `now_sec` if `key` has passed `cooldown_secs` since its last attempt.
pub(crate) fn should_attempt_with_cooldown(
    cooldowns: &mut HashMap<String, u64>,
    key: &str,
    now_sec: u64,
    cooldown_secs: u64,
) -> bool {
    if cooldowns.len() > 2048 {
        cooldowns.retain(|_, ts| now_sec.saturating_sub(*ts) < cooldown_secs.max(3600));
    }
    if let Some(&last_ts) = cooldowns.get(key) {
        if now_sec.saturating_sub(last_ts) < cooldown_secs {
            return false;
        }
    }
    cooldowns.insert(key.to_string(), now_sec);
    true
}

/// Selects expired, unspent TRU HTLCs owned by our local refund keys that are missing or non-active in vault.
pub(crate) fn find_tru_orphan_refund_candidates(
    swaps: &[DiscoveredTruSwap],
    vault_records: &[SwapRecord],
    own_pubkeys: &[(u32, [u8; 33])],
    mtp: u64,
) -> Vec<([u8; 20], u32)> {
    if own_pubkeys.is_empty() || mtp == 0 {
        return Vec::new();
    }

    let active_hashes: HashSet<[u8; 20]> = vault_records
        .iter()
        .filter(|r| r.status == 0)
        .map(|r| r.hash160)
        .collect();

    let mut seen = HashSet::new();
    let mut candidates = Vec::new();

    for s in swaps {
        if s.is_spent || s.block_height == 0 || s.confirmations == 0 || s.amount_atoms == 0 {
            continue;
        }
        let Ok(h160_vec) = hex::decode(s.hash160_hex.trim_start_matches("0x")) else {
            continue;
        };
        let Ok(h160) = <[u8; 20]>::try_from(h160_vec.as_slice()) else {
            continue;
        };
        if active_hashes.contains(&h160) || seen.contains(&h160) {
            continue;
        }
        let Ok(script_bytes) = hex::decode(s.raw_script.trim()) else {
            continue;
        };
        let Some(parsed) = inspect_canonical_htlc_script(&script_bytes) else {
            continue;
        };
        if parsed.hash160 != h160 {
            continue;
        }
        if !own_pubkeys.iter().any(|(_, pk)| *pk == parsed.refund_pubkey) {
            continue;
        }
        let effective_tl = s.timelock.max(parsed.timelock);
        if effective_tl == 0 || mtp < effective_tl as u64 {
            continue;
        }
        seen.insert(h160);
        candidates.push((h160, effective_tl));
    }

    candidates
}

/// Selects expired, active Solana escrows sent by our local addresses that are absent/non-active in vault.
pub(crate) fn find_solana_orphan_refund_candidates(
    orders: &[SolanaSwapOrder],
    vault_records: &[SwapRecord],
    own_solana_addrs: &[String],
    now_sec: u64,
) -> Vec<[u8; 32]> {
    if own_solana_addrs.is_empty() || now_sec == 0 {
        return Vec::new();
    }

    let active_hashes: HashSet<[u8; 20]> = vault_records
        .iter()
        .filter(|r| r.status == 0)
        .map(|r| r.hash160)
        .collect();
    let active_sids: HashSet<[u8; 32]> = vault_records
        .iter()
        .filter(|r| r.status == 0 && r.swap_id != [0u8; 32])
        .map(|r| r.swap_id)
        .collect();

    let mut seen = HashSet::new();
    let mut candidates = Vec::new();

    for order in orders {
        if order.claimed || order.refunded || order.timelock == 0 || now_sec < order.timelock {
            continue;
        }
        if !own_solana_addrs.iter().any(|a| a == &order.sender) {
            continue;
        }
        let Ok(sid_vec) = hex::decode(order.swap_id.trim_start_matches("0x")) else {
            continue;
        };
        let Ok(sid) = <[u8; 32]>::try_from(sid_vec.as_slice()) else {
            continue;
        };
        if sid == [0u8; 32]
            || active_sids.contains(&sid)
            || active_hashes.contains(&order.hash160)
            || !seen.insert(sid)
        {
            continue;
        }
        candidates.push(sid);
    }

    candidates
}

impl SwapEngine {
    /// Recovers missed Base EVM `SwapCreated` locks or `SwapClaimed` preimages beyond short polling lookbacks.
    pub async fn recover_missed_base_locks(&self, cooldowns: &mut HashMap<String, u64>) {
        let (active_base, own_base_addrs): (Vec<SwapRecord>, Vec<String>) = {
            let mut v = self.ctx.vault.lock().await;
            let recs = v
                .load_records()
                .unwrap_or_default()
                .into_iter()
                // Only recover matched/locked swaps (step >= 2); never promote unmatched resting orders (step < 2)
                .filter(|r| r.status == 0 && r.step >= 2 && !r.is_solana() && r.hash160 != [0u8; 20])
                .collect();
            let addrs = v
                .get_accounts()
                .unwrap_or_default()
                .into_iter()
                .map(|a| a.base_address)
                .filter(|a| !a.is_empty())
                .collect();
            (recs, addrs)
        };
        if active_base.is_empty() {
            return;
        }

        let now_sec = unix_now_secs();
        for rec in active_base {
            let clean_hash = hex::encode(rec.hash160).to_lowercase();
            let cd_key = format!("base_rec:{}", clean_hash);
            if !should_attempt_with_cooldown(cooldowns, &cd_key, now_sec, RECOVERY_COOLDOWN_SECS) {
                continue;
            }

            let Ok(signer) = self.ctx.get_evm_signer_for_account(rec.account_index).await else {
                continue;
            };

            let has_real_swap_id = !is_placeholder_order_swap_id_for_record(&rec);
            let placeholder_hex =
                (rec.secret != [0u8; 32]).then(|| hex::encode(crate::core::keys::sha256(&rec.secret)));
            let cached_swap_id = if has_real_swap_id {
                None
            } else {
                self.ctx.orderbook.get_base_swap_id(&clean_hash).await.filter(|cached| {
                    let clean_cached = crate::core::strip_0x_prefix(cached).to_lowercase();
                    placeholder_hex.as_deref() != Some(clean_cached.as_str())
                })
            };

            let lookback = compute_base_lookback_blocks(
                rec.created_at,
                now_sec,
                deep_recovery_lookback_blocks(),
                BASE_MAX_RECOVERY_LOOKBACK_BLOCKS,
            );
            let min_usdc = rec.usdc_atomic.max(1);
            let (req_sender, req_bene) = match rec.direction {
                1 => (None, Some(signer.address())),
                2 => (Some(signer.address()), None),
                _ => (None, None),
            };
            let mut candidates: Vec<(String, bool)> = Vec::new();
            if has_real_swap_id {
                candidates.push((format!("0x{}", hex::encode(rec.swap_id)), false));
            }
            if let Some(cached) = cached_swap_id.clone() {
                let clean_c = format!("0x{}", crate::core::strip_0x_prefix(&cached).to_lowercase());
                if !candidates.iter().any(|(s, _)| s.eq_ignore_ascii_case(&clean_c)) {
                    candidates.push((clean_c, true));
                }
            } else if has_real_swap_id {
                if let Some(alt_sid) = self
                    .ctx
                    .orderbook
                    .get_base_swap_id(&clean_hash)
                    .await
                    .filter(|c| placeholder_hex.as_deref() != Some(crate::core::strip_0x_prefix(c).to_lowercase().as_str()))
                {
                    let clean_c = format!("0x{}", crate::core::strip_0x_prefix(&alt_sid).to_lowercase());
                    if !candidates.iter().any(|(s, _)| s.eq_ignore_ascii_case(&clean_c)) {
                        candidates.push((clean_c, true));
                    }
                }
            }

            // Helper: verifies a candidate swap_id against on-chain preflight, token, amount, and role.
            let mut verified: Option<(String, bool, bool, bool, u64)> = None;
            for (cand_hex, is_fb) in candidates {
                let clean_sid = crate::core::strip_0x_prefix(&cand_hex).to_lowercase();
                if clean_sid.len() != 64 || clean_sid.bytes().all(|b| b == b'0') {
                    continue;
                }
                if placeholder_hex.as_deref() == Some(clean_sid.as_str()) {
                    continue;
                }
                let formatted = format!("0x{}", clean_sid);
                let Ok(Some((claimed, refunded, onchain_tl, onchain_h160))) =
                    signer.query_swap_claim_preflight(&formatted).await
                else {
                    continue;
                };
                if onchain_h160 != rec.hash160 {
                    continue;
                }
                let Ok(Some((bene_addr, onchain_tok, amount_atomic, terms_h160, _))) =
                    signer.query_swap_claim_terms(&formatted).await
                else {
                    continue;
                };
                if terms_h160 != rec.hash160
                    || !onchain_tok.eq_ignore_ascii_case(signer.usdc_contract())
                    || amount_atomic < min_usdc as u128
                {
                    continue;
                }
                if rec.direction == 1 && !own_base_addrs.iter().any(|a| a.eq_ignore_ascii_case(&bene_addr)) {
                    continue;
                }
                if rec.direction == 2 {
                    let Ok(Some(sender_addr)) = signer.query_swap_sender(&formatted).await else {
                        continue;
                    };
                    if !own_base_addrs.iter().any(|a| a.eq_ignore_ascii_case(&sender_addr)) {
                        continue;
                    }
                }
                verified = Some((formatted, is_fb, claimed, refunded, onchain_tl));
                break;
            }

            // If cached / local candidate failed verification (e.g. decoy or placeholder), fall through to
            // filtered on-chain event discovery instead of aborting recovery.
            if verified.is_none() {
                if let Some(found) = signer
                    .resolve_onchain_swap_id_filtered(&clean_hash, lookback, min_usdc, req_sender, req_bene)
                    .await
                {
                    let clean_sid = crate::core::strip_0x_prefix(&found).to_lowercase();
                    if clean_sid.len() == 64
                        && !clean_sid.bytes().all(|b| b == b'0')
                        && placeholder_hex.as_deref() != Some(clean_sid.as_str())
                    {
                        let formatted = format!("0x{}", clean_sid);
                        if let Ok(Some((claimed, refunded, onchain_tl, onchain_h160))) =
                            signer.query_swap_claim_preflight(&formatted).await
                        {
                            if onchain_h160 == rec.hash160 {
                                if let Ok(Some((bene_addr, onchain_tok, amount_atomic, terms_h160, _))) =
                                    signer.query_swap_claim_terms(&formatted).await
                                {
                                    let role_ok = if rec.direction == 1 {
                                        own_base_addrs.iter().any(|a| a.eq_ignore_ascii_case(&bene_addr))
                                    } else if rec.direction == 2 {
                                        signer
                                            .query_swap_sender(&formatted)
                                            .await
                                            .ok()
                                            .flatten()
                                            .map(|s| own_base_addrs.iter().any(|a| a.eq_ignore_ascii_case(&s)))
                                            .unwrap_or(false)
                                    } else {
                                        true
                                    };
                                    if terms_h160 == rec.hash160
                                        && onchain_tok.eq_ignore_ascii_case(signer.usdc_contract())
                                        && amount_atomic >= min_usdc as u128
                                        && role_ok
                                    {
                                        verified = Some((formatted, true, claimed, refunded, onchain_tl));
                                    }
                                }
                            }
                        }
                    }
                }
            }

            let Some((swap_id_hex, resolved_via_fallback, claimed, refunded, onchain_tl)) = verified else {
                continue;
            };
            let clean_sid = crate::core::strip_0x_prefix(&swap_id_hex).to_lowercase();

            self.ctx
                .orderbook
                .record_confirmed_base_swap_id(&clean_hash, &swap_id_hex)
                .await;

            if !has_real_swap_id || resolved_via_fallback {
                if let Ok(sid_bytes_vec) = hex::decode(&clean_sid) {
                    if let Ok(sid_bytes) = <[u8; 32]>::try_from(sid_bytes_vec.as_slice()) {
                        let mut v = self.ctx.vault.lock().await;
                        if let Ok(mut recs) = v.load_records() {
                            let mut dirty = false;
                            for r in recs.iter_mut() {
                                let can_replace_id = resolved_via_fallback
                                    || is_placeholder_order_swap_id_for_record(r);
                                if r.hash160 == rec.hash160 && r.status == 0 && can_replace_id {
                                    r.swap_id = sid_bytes;
                                    // Only Buyer (direction == 2) reaches step=3 upon Base USDC lock;
                                    // Seller (direction == 1) must stay at step=2 until TRU HTLC lock succeeds.
                                    if r.direction == 2 && r.step < 3 {
                                        r.step = 3;
                                        if r.timelock == 0 && onchain_tl > 0 {
                                            r.timelock = onchain_tl.min(u32::MAX as u64) as u32;
                                        }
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

            if claimed {
                self.ctx.orderbook.mark_base_swap_claimed(&swap_id_hex).await;
                if rec.direction == 2 {
                    if rec.secret != [0u8; 32] && crate::core::keys::hash160(&rec.secret) == rec.hash160 {
                        // P0-7: After restart, repopulate in-memory orderbook secret so Buyer's TRU claim
                        // recognizes the secret is already public and bypasses the 30-min timelock buffer.
                        let sec_hex = zeroize::Zeroizing::new(hex::encode(rec.secret));
                        self.ctx.orderbook.register_secret(&clean_hash, &sec_hex).await;
                    } else if rec.secret == [0u8; 32] {
                        let lookback = compute_base_lookback_blocks(
                            rec.created_at,
                            now_sec,
                            deep_recovery_lookback_blocks(),
                            BASE_MAX_RECOVERY_LOOKBACK_BLOCKS,
                        );
                        match signer
                            .resolve_claimed_preimage(&swap_id_hex, &rec.hash160, lookback)
                            .await
                        {
                            Ok(Some(preimage)) => {
                                let sec_hex = zeroize::Zeroizing::new(hex::encode(preimage));
                                self.ctx
                                    .orderbook
                                    .register_secret(&clean_hash, &sec_hex)
                                    .await;
                                self.handle_base_preimage_revealed(&swap_id_hex, &preimage)
                                    .await;
                            }
                            Ok(None) => {}
                            Err(e) => {
                                tracing::warn!(
                                    "[RECOVERY] resolve_claimed_preimage failed for {}: {}",
                                    swap_id_hex,
                                    e
                                );
                            }
                        }
                    }
                }
            } else if !refunded && rec.direction == 1 && rec.step == 2 {
                // Responder Seller (or Maker Seller whose Base lock arrived before TRU lock completed) recovery:
                // if TRU lock is not yet active/confirmed, durably lock TRU even after process restarts or 15s timeout.
                let min_tru_atoms = rec.tru_atoms.max(1);
                let scanner_opt = self.ctx.block_scanner.read().await.clone();
                let tru_already_present = if let Some(scanner) = scanner_opt.as_ref() {
                    let own_pks = crate::swap::tru::TruValidator::load_all_vault_tru_pubkeys(&self.ctx.vault).await;
                    let swaps = scanner.get_all_swaps().await;
                    let mem = scanner.get_mempool().await;
                    crate::swap::tru::lock::has_existing_own_tru_htlc(&swaps, &rec.hash160, &own_pks, None, min_tru_atoms)
                        || crate::swap::tru::lock::has_verified_mempool_own_tru_htlc(&mem, &rec.hash160, &own_pks, None, min_tru_atoms)
                } else {
                    false
                };
                if !tru_already_present {
                    if let Ok(tru_tl) = crate::core::script::calculate_asymmetric_timelock(
                        onchain_tl.min(u32::MAX as u64) as u32,
                        now_sec.min(u32::MAX as u64) as u32,
                    ) {
                        let should_spawn = {
                            let mut guards = self.ctx.active_tru_lock_guards.lock().await;
                            guards.insert(clean_hash.clone())
                        };
                        if should_spawn {
                            let ctx_clone = self.ctx.clone();
                            let guard_key = clean_hash.clone();
                            let amt = crate::core::units::atoms_to_tru(rec.tru_atoms);
                            let h160 = rec.hash160;
                            let sid_claim = swap_id_hex.clone();
                            let sec = rec.secret;
                            tokio::spawn(async move {
                                if crate::swap::tru::TruLock::lock_htlc(
                                    &ctx_clone.vault,
                                    &ctx_clone.block_scanner,
                                    &ctx_clone.tru_client,
                                    &ctx_clone.orderbook,
                                    &ctx_clone.tui,
                                    &ctx_clone.tru_lock_mutex,
                                    amt,
                                    h160,
                                    tru_tl,
                                )
                                .await
                                .is_some()
                                    && sec != [0u8; 32]
                                {
                                    BaseSeller::claim_usdc_on_base(&ctx_clone, h160, sid_claim, sec).await;
                                }
                                ctx_clone.active_tru_lock_guards.lock().await.remove(&guard_key);
                            });
                        }
                    }
                }
            } else if !refunded && rec.direction == 1 && rec.secret != [0u8; 32] {
                let secret_public =
                    crate::swap::pipelines::is_tru_secret_already_public(&self.ctx, &rec.hash160, &clean_hash).await;
                let required_tl = if secret_public {
                    now_sec
                } else {
                    now_sec.saturating_add(crate::core::script::MIN_COUNTERCHAIN_CLAIM_BUFFER_SECS as u64)
                };
                if onchain_tl > required_tl {
                    BaseSeller::claim_usdc_on_base(&self.ctx, rec.hash160, swap_id_hex, rec.secret).await;
                }
            }
        }
    }

    /// Scans all 3 chains for expired orphaned HTLCs owned by any local vault account and refunds them autonomously.
    pub async fn sweep_orphan_htlcs(
        &self,
        cooldowns: &mut HashMap<String, u64>,
        scan_external_chains: bool,
    ) {
        let (vault_records, own_tru_pubkeys, own_base_addrs, own_solana_addrs, default_acc) = {
            let mut v = self.ctx.vault.lock().await;
            let recs = v.load_records().unwrap_or_default();
            let tru_pks = v.get_all_tru_pubkeys();
            let accs = v.get_accounts().unwrap_or_default();
            let default_idx = v.get_active_account_index();
            let base_addrs: Vec<String> = accs
                .iter()
                .map(|a| a.base_address.clone())
                .filter(|a| !a.is_empty())
                .collect();
            let sol_addrs: Vec<String> = accs
                .iter()
                .map(|a| a.solana_address.clone())
                .filter(|a| !a.is_empty())
                .collect();
            (recs, tru_pks, base_addrs, sol_addrs, default_idx)
        };

        let now_sec = unix_now_secs();

        // 1. Orphan TRU HTLC auto-refunds (in-memory BlockScanner lookup, zero network calls)
        if !own_tru_pubkeys.is_empty() {
            if let Some(scanner) = self.ctx.block_scanner.read().await.clone() {
                let all_swaps = scanner.get_all_swaps().await;
                let mtp = scanner.get_median_time_past().await;
                let tru_candidates =
                    find_tru_orphan_refund_candidates(&all_swaps, &vault_records, &own_tru_pubkeys, mtp);
                for (h160, effective_tl) in tru_candidates {
                    let h160_hex = hex::encode(h160);
                    let cd_key = format!("orphan_tru:{}", h160_hex);
                    if !should_attempt_with_cooldown(cooldowns, &cd_key, now_sec, ORPHAN_REFUND_COOLDOWN_SECS)
                    {
                        continue;
                    }
                    {
                        let mut guards = self.active_sweep_guards.lock().await;
                        if !guards.insert(h160_hex.clone()) {
                            continue;
                        }
                    }
                    let res = TruRefund::refund_htlc(
                        &self.ctx.vault,
                        &self.ctx.block_scanner,
                        &self.ctx.tru_client,
                        &self.ctx.tui,
                        h160,
                        effective_tl,
                    )
                    .await;
                    if let Err(e) = res {
                        tracing::debug!(
                            "[ORPHAN-SWEEP] TRU orphan refund skipped/deferred for {}: {}",
                            h160_hex,
                            e
                        );
                    }
                    self.active_sweep_guards.lock().await.remove(&h160_hex);
                }
            }
        }

        if !scan_external_chains {
            return;
        }

        // 2. Orphan Solana HTLC auto-refunds (single program-account scan)
        if !own_solana_addrs.is_empty() {
            if let Some(watcher) = self.ctx.solana_watcher.read().await.clone() {
                if let Ok(active_orders) = watcher.poll_active_deposits().await {
                    let sol_candidates = find_solana_orphan_refund_candidates(
                        &active_orders,
                        &vault_records,
                        &own_solana_addrs,
                        now_sec,
                    );
                    for sid in sol_candidates {
                        let sid_hex = hex::encode(sid);
                        let cd_key = format!("orphan_sol:{}", sid_hex);
                        if !should_attempt_with_cooldown(
                            cooldowns,
                            &cd_key,
                            now_sec,
                            ORPHAN_REFUND_COOLDOWN_SECS,
                        ) {
                            continue;
                        }
                        if let Err(e) = SolanaRefund::refund(&self.ctx, sid).await {
                            tracing::debug!(
                                "[ORPHAN-SWEEP] Solana orphan refund deferred for {}: {}",
                                sid_hex,
                                e
                            );
                        }
                    }
                }
            }
        }

        // 3. Orphan Base EVM HTLC auto-refunds (filtered by local sender addresses over 24h window)
        if !own_base_addrs.is_empty() {
            if let Ok(signer) = self.ctx.get_evm_signer_for_account(default_acc).await {
                let active_sids: HashSet<String> = vault_records
                    .iter()
                    .filter(|r| r.status == 0 && r.swap_id != [0u8; 32])
                    .map(|r| format!("0x{}", hex::encode(r.swap_id).to_lowercase()))
                    .collect();
                let active_hashes: HashSet<[u8; 20]> = vault_records
                    .iter()
                    .filter(|r| r.status == 0)
                    .map(|r| r.hash160)
                    .collect();

                // P1-2: Run a full 7-day (302,400 block) orphan scan every 10 minutes so default 24h+
                // expired Base HTLCs (which age past 43,200 blocks right when refundable) are never missed,
                // while keeping regular 60s sweeps lightweight at 43,200 blocks.
                let orphan_lookback = {
                    use std::sync::atomic::{AtomicU64, Ordering};
                    static LAST_DEEP_BASE_ORPHAN_SCAN: AtomicU64 = AtomicU64::new(0);
                    let prev = LAST_DEEP_BASE_ORPHAN_SCAN.load(Ordering::Relaxed);
                    if prev == 0 || now_sec.saturating_sub(prev) >= 600 {
                        LAST_DEEP_BASE_ORPHAN_SCAN.store(now_sec, Ordering::Relaxed);
                        BASE_MAX_RECOVERY_LOOKBACK_BLOCKS
                    } else {
                        deep_recovery_lookback_blocks()
                    }
                };
                let sender_sids = match signer
                    .scan_sender_created_swap_ids(&own_base_addrs, orphan_lookback)
                    .await
                {
                    Ok(sids) => sids,
                    Err(e) => {
                        tracing::warn!("[ORPHAN-REFUND] Base sender log scan failed: {}", e);
                        Vec::new()
                    }
                };
                for sid_hex in sender_sids {
                        let sid_lower = sid_hex.to_lowercase();
                        if active_sids.contains(&sid_lower) {
                            continue;
                        }
                        let cd_key = format!("orphan_base:{}", sid_lower);
                        if !should_attempt_with_cooldown(
                            cooldowns,
                            &cd_key,
                            now_sec,
                            ORPHAN_REFUND_COOLDOWN_SECS,
                        ) {
                            continue;
                        }
                        let Ok(Some((claimed, refunded, timelock, h160))) =
                            signer.query_swap_claim_preflight(&sid_lower).await
                        else {
                            continue;
                        };
                        if active_hashes.contains(&h160)
                            || claimed
                            || refunded
                            || timelock == 0
                            || now_sec < timelock
                        {
                            continue;
                        }
                        if let Err(e) = BaseRefund::refund(&self.ctx, &sid_lower).await {
                            tracing::debug!(
                                "[ORPHAN-SWEEP] Base orphan refund deferred for {}: {}",
                                sid_lower,
                                e
                            );
                        }
                    }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use crate::chains::solana::SolanaSwapOrder;
    use crate::core::script::build_canonical_htlc_script;
    use crate::tru_p2p::scanner::{DiscoveredTruSwap, SwapStatus};
    use crate::wallet::keystore::SwapRecord;

    use super::{
        find_solana_orphan_refund_candidates, find_tru_orphan_refund_candidates,
        should_attempt_with_cooldown,
    };

    fn dummy_record(hash160: [u8; 20], swap_id: [u8; 32], status: u8) -> SwapRecord {
        SwapRecord {
            hash160,
            swap_id,
            secret: [0u8; 32],
            tru_atoms: 1_000_000,
            usdc_atomic: 1_000_000,
            direction: 1,
            step: 2,
            status,
            timelock: 1_700_000_000,
            beneficiary: String::new(),
            created_at: 1_699_990_000,
            account_index: 0,
        }
    }

    #[test]
    fn should_attempt_with_cooldown_throttles_and_allows_after_expiry() {
        let mut map = HashMap::new();
        assert!(should_attempt_with_cooldown(&mut map, "k1", 1000, 60));
        assert!(!should_attempt_with_cooldown(&mut map, "k1", 1059, 60));
        assert!(should_attempt_with_cooldown(&mut map, "k1", 1060, 60));
    }

    #[test]
    fn find_tru_orphan_refund_candidates_matches_expired_untracked_or_nonactive() {
        let own_pk = [0x02u8; 33];
        let mut other_pk = [0x03u8; 33];
        other_pk[1] = 0x99;

        let h_orphan = [0x11u8; 20];
        let h_active = [0x22u8; 20];
        let h_unexpired = [0x33u8; 20];
        let h_other_owner = [0x44u8; 20];
        let h_status2 = [0x55u8; 20];

        let mk_swap = |h: [u8; 20], refund_pk: [u8; 33], tl: u32, spent: bool| DiscoveredTruSwap {
            txid: format!("tx_{}", hex::encode(&h[..4])),
            vout: 0,
            block_height: 100,
            confirmations: 10,
            is_safe: true,
            amount_atoms: 1_000_000,
            amount_tru: 0.01,
            hash160_hex: hex::encode(h),
            timelock: tl,
            hours_remaining: 0.0,
            is_spent: spent,
            spent_by_txid: None,
            status: SwapStatus::Active,
            raw_script: hex::encode(build_canonical_htlc_script(&h, &other_pk, &refund_pk, tl)),
            secret_hex: None,
        };

        let swaps = vec![
            mk_swap(h_orphan, own_pk, 1_700_000_100, false),
            mk_swap(h_active, own_pk, 1_700_000_100, false),
            mk_swap(h_unexpired, own_pk, 1_700_009_999, false),
            mk_swap(h_other_owner, other_pk, 1_700_000_100, false),
            mk_swap(h_status2, own_pk, 1_700_000_100, false),
            mk_swap([0x66u8; 20], own_pk, 1_700_000_100, true),
        ];

        let vault_records = vec![
            dummy_record(h_active, [0u8; 32], 0),
            dummy_record(h_status2, [0u8; 32], 2),
        ];

        let found = find_tru_orphan_refund_candidates(
            &swaps,
            &vault_records,
            &[(0, own_pk)],
            1_700_000_500,
        );
        assert_eq!(
            found,
            vec![(h_orphan, 1_700_000_100), (h_status2, 1_700_000_100)]
        );
    }

    #[test]
    fn find_solana_orphan_refund_candidates_filters_owner_expiry_and_active_vault() {
        let own_sol = "So11111111111111111111111111111111111111112".to_string();
        let other_sol = "Other111111111111111111111111111111111111111".to_string();

        let sid_orphan = [0x1au8; 32];
        let sid_active = [0x2bu8; 32];
        let sid_future = [0x3cu8; 32];
        let sid_other = [0x4du8; 32];

        let mk_order = |sid: [u8; 32], h: [u8; 20], sender: &str, tl: u64, claimed: bool| SolanaSwapOrder {
            swap_id: hex::encode(sid),
            sender: sender.to_string(),
            receiver: other_sol.clone(),
            token: "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v".to_string(),
            amount_usdc: 1.0,
            amount_atomic: 1_000_000,
            hash160: h,
            timelock: tl,
            claimed,
            refunded: false,
            created_at: 1_700_000_000,
            tx_signature: None,
        };

        let orders = vec![
            mk_order(sid_orphan, [0x01u8; 20], &own_sol, 1_700_000_100, false),
            mk_order(sid_active, [0x02u8; 20], &own_sol, 1_700_000_100, false),
            mk_order(sid_future, [0x03u8; 20], &own_sol, 1_700_005_000, false),
            mk_order(sid_other, [0x04u8; 20], &other_sol, 1_700_000_100, false),
        ];

        let vault_records = vec![dummy_record([0x02u8; 20], sid_active, 0)];
        let found = find_solana_orphan_refund_candidates(
            &orders,
            &vault_records,
            &[own_sol],
            1_700_000_500,
        );
        assert_eq!(found, vec![sid_orphan]);
    }

    #[test]
    fn compute_base_lookback_blocks_scales_with_age_and_clamps() {
        assert_eq!(super::compute_base_lookback_blocks(0, 1_700_000_000, 43_200, 302_400), 43_200);
        // 3 days old = 259_200s -> 129_600 + 1_800 = 131_400 blocks
        assert_eq!(
            super::compute_base_lookback_blocks(1_700_000_000 - 259_200, 1_700_000_000, 43_200, 302_400),
            131_400
        );
        // 30 days old clamps cleanly at 7-day ceiling (302_400)
        assert_eq!(
            super::compute_base_lookback_blocks(1_700_000_000 - 2_592_000, 1_700_000_000, 43_200, 302_400),
            302_400
        );
    }

    #[test]
    fn test_is_placeholder_order_swap_id_detects_maker_order_id() {
        let secret = [0x42u8; 32];
        let order_id = crate::core::keys::sha256(&secret);
        let real_onchain_sid = [0x99u8; 32];
        assert!(super::is_placeholder_order_swap_id(&order_id, &secret));
        assert!(!super::is_placeholder_order_swap_id(&real_onchain_sid, &secret));
        assert!(!super::is_placeholder_order_swap_id(&[0u8; 32], &[0u8; 32]));
        assert!(!super::is_placeholder_order_swap_id(&order_id, &[0u8; 32]));
    }
}
