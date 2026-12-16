use std::time::{SystemTime, UNIX_EPOCH};
use tracing::{debug, info, warn};

use super::types::SwapEngine;

/// Matches `TruRefund::refund_htlc` missing-HTLC errors (both legacy and owned-filtered wordings).
pub(super) fn is_no_unspent_tru_htlc_err(err: &str) -> bool {
    err.contains("No active unspent owned TRU HTLC found")
        || err.contains("No active unspent TRU HTLC found")
}

/// Decides whether a matched `step == 2` swap has exceeded its handshake / 6-block wait window.
pub(super) fn should_expire_step2_handshake(
    created_at: u64,
    timelock: u32,
    now_sec: u64,
    counterparty_locked: bool,
) -> bool {
    if timelock > 0 && now_sec >= (timelock as u64) {
        return true;
    }
    if created_at == 0 {
        return false;
    }
    let timeout_secs = if counterparty_locked { 1800 } else { 600 };
    now_sec >= created_at.saturating_add(timeout_secs)
}

impl SwapEngine {
    /// Autonomously checks and refunds expired HTLC locks across TRU, Base, and Solana.
    pub async fn sweep_expired_refunds(&self) {
        let now_sec = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        let pending_records = {
            let vault = self.ctx.vault.lock().await;
            vault.load_records().unwrap_or_default()
        };

        for mut r in pending_records {
            if r.status != 0 && !((r.step == 2 || r.step == 3) && (r.status == 2 || r.status == 3)) {
                continue;
            }

            let hash_hex = hex::encode(r.hash160).to_lowercase();
            let mut is_solana = r.is_solana();

            if !is_solana && !r.is_base() {
                if let Some(order) = self.ctx.orderbook.get_order_by_hash(&hash_hex).await {
                    let chain = order.chain.as_deref().unwrap_or("").to_lowercase();
                    let c_chain = order.counter_chain.as_deref().unwrap_or("").to_lowercase();
                    let s_chain = order.source_chain.to_lowercase();
                    if chain.contains("solana") || c_chain.contains("solana") || s_chain.contains("solana") {
                        is_solana = true;
                    }
                }
            }

            // Case 0: Matched swap timed out before on-chain lock was created (handshake timeout)
            let handshake_expired = r.created_at > 0 && now_sec >= r.created_at.saturating_add(600);
            let timelock_expired = r.timelock > 0 && now_sec >= (r.timelock as u64);
            if r.step == 2 && (handshake_expired || timelock_expired) {
                // P0-4: Never expire a step=2 record while any lock task is actively in flight for this hash160.
                let sol_guard_key = format!("sol:{}", hash_hex);
                let lock_in_flight = self.ctx.active_buyer_guards.lock().await.contains(&hash_hex)
                    || self.ctx.active_buyer_guards.lock().await.contains(&sol_guard_key)
                    || self.ctx.active_maker_base_guards.lock().await.contains(&hash_hex)
                    || self.ctx.active_maker_solana_guards.lock().await.contains(&hash_hex)
                    || self.ctx.active_tru_lock_guards.lock().await.contains(&hash_hex);
                if lock_in_flight {
                    continue;
                }
                if super::refund_recovery::recover_or_detect_step2_onchain_lock(&self.ctx, &mut r, is_solana, &hash_hex).await {
                    // Promoted to step 3 cleanly; handle under Case 1/Case 2 below
                } else {
                    let counterparty_locked = if timelock_expired {
                        false
                    } else if r.direction == 2 {
                        super::refund_recovery::has_tru_htlc_lock(&self.ctx, &r, &hash_hex).await
                    } else if r.direction == 1 {
                        // Reuse local counterchain hint / cooldown-throttled lookup without duplicate deep scan
                        super::refund_recovery::has_local_counterchain_hint(
                            &self.ctx,
                            &hash_hex,
                            (!super::refund_recovery::is_record_order_id_placeholder(&self.ctx, &r, &hash_hex).await)
                                .then(|| hex::encode(r.swap_id))
                                .as_deref(),
                        ).await
                            || super::refund_recovery::resolve_counterchain_swap_id(&self.ctx, &r, is_solana, &hash_hex).await.is_some()
                    } else {
                        false
                    };
                    if should_expire_step2_handshake(r.created_at, r.timelock, now_sec, counterparty_locked) {
                        info!("[SWEEPER] Matched swap 0x{} expired before lock was created. Marking expired (CAS step==2).", &hash_hex[..8.min(hash_hex.len())]);
                        self.mark_step2_handshake_expired(r.hash160).await;
                    }
                    continue;
                }
            }

            // Case 1: Buyer locked USDC on counter-chain (Base or Solana), but TRU was never delivered
            if r.direction == 2 && r.step == 3 {
                if super::refund_recovery::recover_tru_claim_or_secret(&self.ctx, &mut r, &hash_hex).await {
                    info!(
                        "[SWEEPER] Swap 0x{} shows TRU already claimed/settled; skipping buyer USDC auto-refund.",
                        &hash_hex[..8.min(hash_hex.len())]
                    );
                    continue;
                }
                let is_placeholder = super::refund_recovery::is_record_order_id_placeholder(&self.ctx, &r, &hash_hex).await;
                if is_placeholder {
                    // Only trust orderbook cached swap_id when locally confirmed (prevents unverified
                    // relay/watcher decoy entries from hijacking Buyer's real swap_id).
                    let confirmed_ob_sid = if !is_solana && self.ctx.orderbook.has_confirmed_base_swap_id(&hash_hex).await {
                        super::refund_recovery::parse_hex_swap_id_opt(
                            self.ctx.orderbook.get_base_swap_id(&hash_hex).await.as_deref(),
                        )
                    } else {
                        None
                    };
                    if let Some(ob_sid) = confirmed_ob_sid {
                        if r.swap_id != ob_sid {
                            r.swap_id = ob_sid;
                            super::refund_recovery::persist_resolved_swap_id(&self.ctx, r.hash160, ob_sid).await;
                        }
                    } else if let Some(sid) = super::refund_recovery::resolve_counterchain_swap_id(
                        &self.ctx,
                        &r,
                        is_solana,
                        &hash_hex,
                    ).await {
                        r.swap_id = sid;
                        super::refund_recovery::persist_resolved_swap_id(&self.ctx, r.hash160, sid).await;
                    } else {
                        let client_ready = if is_solana {
                            self.ctx.solana_watcher.read().await.is_some()
                        } else {
                            self.ctx.get_evm_signer_for_account(r.account_index).await.is_ok()
                        };
                        let past_grace = (r.timelock == 0 && handshake_expired)
                            || (r.timelock > 0 && now_sec >= (r.timelock as u64).saturating_add(86_400));
                        if client_ready
                            && past_grace
                            && !super::refund_recovery::has_local_or_tru_commitment(&self.ctx, &r, &hash_hex).await
                        {
                            info!("[SWEEPER] Swap 0x{} has no resolvable on-chain swap_id past expiry grace window. Marking expired.", &hash_hex[..8.min(hash_hex.len())]);
                            self.mark_record_status(r.hash160, 2).await;
                        }
                        continue;
                    }
                }
                if r.timelock == 0 && r.swap_id != [0u8; 32] {
                    let onchain_tl = if is_solana {
                        let watcher_opt = self.ctx.solana_watcher.read().await.clone();
                        if let Some(watcher) = watcher_opt.as_ref() {
                            watcher.get_swap_claim_terms(r.swap_id).await.ok().map(|t| t.3)
                        } else { None }
                    } else if let Ok(signer) = self.ctx.get_evm_signer_for_account(r.account_index).await {
                        signer.query_swap_timelock(&hex::encode(r.swap_id)).await.ok().flatten()
                    } else { None };
                    if let Some(tl) = onchain_tl.filter(|&v| v > 0) {
                        r.timelock = tl.min(u32::MAX as u64) as u32;
                        let mut vault = self.ctx.vault.lock().await;
                        if let Ok(mut recs) = vault.load_records() {
                            for vr in &mut recs {
                                if vr.hash160 == r.hash160 { vr.timelock = r.timelock; }
                            }
                            let _ = vault.save_records(&recs);
                        }
                    }
                }
                if r.timelock > 0 && now_sec >= (r.timelock as u64) {
                    if is_solana {
                        info!("[SWEEPER] Solana USDC HTLC expired for 0x{}. Attempting autonomous refund...", &hash_hex[..8]);
                        let watcher_opt = self.ctx.solana_watcher.read().await.clone();
                        match self.try_refund_solana(r.swap_id).await {
                            Ok(sig) => {
                                let pending_info = if let Some(ref w) = watcher_opt {
                                    w.get_pending_withdrawal_info(r.swap_id).await.ok().flatten()
                                } else {
                                    None
                                };
                                if let Some((_, false)) = pending_info {
                                    warn!("[SWEEPER] Solana refund moved to PendingWithdrawal due to frozen ATA (sig: {}). Preserving status=4.", sig);
                                    self.mark_record_status(r.hash160, 4).await;
                                } else {
                                    info!("[SWEEPER] Solana USDC refund confirmed! Sig: {}", sig);
                                    self.mark_record_status(r.hash160, 2).await;
                                }
                            }
                            Err(e) => {
                                let pending_info = if let Some(ref w) = watcher_opt {
                                    w.get_pending_withdrawal_info(r.swap_id).await.ok().flatten()
                                } else {
                                    None
                                };
                                if let Some((owner_bytes, is_claim_withdrawal)) = pending_info {
                                    if is_claim_withdrawal {
                                        // Seller claimed USDC and Seller's ATA was frozen (is_claim_withdrawal == true).
                                        // NEVER mark Buyer's record status=4! Recover the revealed secret and sweep TRU!
                                        warn!(
                                            "[SWEEPER] Solana swap 0x{} is in Seller Claim PendingWithdrawal; recovering secret for TRU sweep.",
                                            &hash_hex[..8]
                                        );
                                        if let Some(ref w) = watcher_opt {
                                            if let Some((_, sec_hex)) = w.recover_secret_for_swap(&self.ctx.orderbook, r.swap_id, &r.hash160).await {
                                                if let Ok(raw) = hex::decode(crate::core::strip_0x_prefix(&sec_hex)) {
                                                    let sec_bytes = zeroize::Zeroizing::new(raw);
                                                    if sec_bytes.len() == 32 && crate::core::keys::hash160(&sec_bytes) == r.hash160 {
                                                        let mut arr = zeroize::Zeroizing::new([0u8; 32]);
                                                        arr.copy_from_slice(&sec_bytes);
                                                        self.ctx.orderbook.register_secret(&hash_hex, &sec_hex).await;
                                                        self.handle_base_preimage_revealed(&hex::encode(r.swap_id), &*arr).await;
                                                    }
                                                }
                                            } else if r.secret != [0u8; 32] && crate::core::keys::hash160(&r.secret) == r.hash160 {
                                                let sec_hex = zeroize::Zeroizing::new(hex::encode(r.secret));
                                                self.ctx.orderbook.register_secret(&hash_hex, &sec_hex).await;
                                                self.handle_base_preimage_revealed(&hex::encode(r.swap_id), &r.secret).await;
                                            }
                                        }
                                    } else {
                                        let owner_b58 = crate::core::keys::base58_encode(&owner_bytes);
                                        let is_own_sol = {
                                            let mut v = self.ctx.vault.lock().await;
                                            v.get_accounts()
                                                .unwrap_or_default()
                                                .into_iter()
                                                .any(|a| a.solana_address == owner_b58)
                                        };
                                        if is_own_sol {
                                            warn!("[SWEEPER] Solana swap 0x{} is in Buyer Refund PendingWithdrawal; updating local status=4.", &hash_hex[..8]);
                                            self.mark_record_status(r.hash160, 4).await;
                                        } else {
                                            warn!("[SWEEPER] Solana swap 0x{} PendingWithdrawal belongs to foreign owner {}; ignoring.", &hash_hex[..8], owner_b58);
                                        }
                                    }
                                } else if e.contains("already closed") || e.contains("account not found") {
                                    // Security [H-1]: Check account-not-found/already-closed BEFORE already-claimed/refunded
                                    // because both claim and refund close the Solana PDA, and r.swap_id may still be a placeholder.
                                    if let Some(real_sid) = super::refund_recovery::resolve_counterchain_swap_id(
                                        &self.ctx, &r, true, &hash_hex,
                                    ).await {
                                        if real_sid != r.swap_id {
                                            super::refund_recovery::persist_resolved_swap_id(&self.ctx, r.hash160, real_sid).await;
                                            info!(
                                                "[SWEEPER] Replaced placeholder swap_id for Solana swap 0x{}; deferring refund to next tick.",
                                                &hash_hex[..8]
                                            );
                                            continue;
                                        }
                                    }
                                    // Always check whether Seller claimed the closed PDA before expiring!
                                    let recovered_claimed_sec = if let Some(ref w) = watcher_opt {
                                        w.recover_secret_for_swap(&self.ctx.orderbook, r.swap_id, &r.hash160).await
                                    } else {
                                        None
                                    };
                                    if let Some((_, sec_hex)) = recovered_claimed_sec {
                                        if let Ok(raw) = hex::decode(crate::core::strip_0x_prefix(&sec_hex)) {
                                            let sec_bytes = zeroize::Zeroizing::new(raw);
                                            if sec_bytes.len() == 32 && crate::core::keys::hash160(&sec_bytes) == r.hash160 {
                                                let mut arr = zeroize::Zeroizing::new([0u8; 32]);
                                                arr.copy_from_slice(&sec_bytes);
                                                self.ctx.orderbook.register_secret(&hash_hex, &sec_hex).await;
                                                self.handle_base_preimage_revealed(&hex::encode(r.swap_id), &*arr).await;
                                                continue;
                                            }
                                        }
                                    }
                                    if now_sec >= (r.timelock as u64).saturating_add(86_400) {
                                        info!(
                                            "[SWEEPER] Solana swap 0x{} closed/absent past 24h expiry grace window. Marking record status expired.",
                                            &hash_hex[..8]
                                        );
                                        self.mark_record_status(r.hash160, 2).await;
                                    } else {
                                        debug!("[SWEEPER] Solana PDA absent for 0x{} ({}); waiting for grace/re-resolution", &hash_hex[..8], e);
                                    }
                                } else if e.contains("already claimed") {
                                    info!(
                                        "[SWEEPER] Solana swap 0x{} already claimed by seller; preserving record and secret for TRU sweep.",
                                        &hash_hex[..8]
                                    );
                                } else if e.contains("already refunded") {
                                    info!(
                                        "[SWEEPER] Solana swap 0x{} already refunded on-chain. Marking record status expired.",
                                        &hash_hex[..8]
                                    );
                                    self.mark_record_status(r.hash160, 2).await;
                                } else {
                                    debug!("[SWEEPER] Solana refund attempt for 0x{}: {}", &hash_hex[..8], e);
                                }
                            }
                        }
                    } else {
                        let swap_id_hex = hex::encode(r.swap_id);
                        info!("[SWEEPER] Base USDC HTLC expired for 0x{}. Attempting autonomous refund...", &hash_hex[..8]);
                        match self.try_refund_base(&swap_id_hex).await {
                            Ok(tx_hash) => {
                                info!("[SWEEPER] Base USDC refund confirmed! TX: {}", tx_hash);
                                self.mark_record_status(r.hash160, 2).await;
                            }
                            Err(e) => {
                                if e.contains("already claimed") {
                                    info!(
                                        "[SWEEPER] Base swap 0x{} already claimed by seller; preserving record and secret for TRU sweep.",
                                        &hash_hex[..8]
                                    );
                                } else if e.contains("already refunded") {
                                    self.mark_record_status(r.hash160, 2).await;
                                } else {
                                    let state = self.query_base_swap_state_for_account(r.account_index, &swap_id_hex).await;
                                    match state {
                                        Some((true, _)) => {
                                            info!(
                                                "[SWEEPER] Base swap 0x{} state shows claimed on-chain; preserving record and secret for TRU sweep.",
                                                &hash_hex[..8]
                                            );
                                        }
                                        Some((false, true)) => {
                                            info!(
                                                "[SWEEPER] Base swap 0x{} already refunded on-chain. Marking record status expired.",
                                                &hash_hex[..8]
                                            );
                                            self.mark_record_status(r.hash160, 2).await;
                                        }
                                        None => {
                                            if let Some(real_sid) = super::refund_recovery::resolve_counterchain_swap_id(
                                                &self.ctx, &r, false, &hash_hex,
                                            ).await {
                                                if real_sid != r.swap_id {
                                                    super::refund_recovery::persist_resolved_swap_id(&self.ctx, r.hash160, real_sid).await;
                                                    info!(
                                                        "[SWEEPER] Replaced placeholder swap_id for Base swap 0x{}; deferring refund to next tick.",
                                                        &hash_hex[..8]
                                                    );
                                                    continue;
                                                }
                                            } else if e.contains("NotActive")
                                                && now_sec >= (r.timelock as u64).saturating_add(86_400)
                                            {
                                                info!(
                                                    "[SWEEPER] Base swap 0x{} inactive/absent past grace window. Marking record status expired.",
                                                    &hash_hex[..8]
                                                );
                                                self.mark_record_status(r.hash160, 2).await;
                                            } else {
                                                debug!("[SWEEPER] Base refund attempt for 0x{}: {}", &hash_hex[..8], e);
                                            }
                                        }
                                        _ => {
                                            debug!("[SWEEPER] Base refund attempt for 0x{}: {}", &hash_hex[..8], e);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // Case 2: Seller locked TRU on TRU chain, but counterparty never completed USDC payment
            if r.direction == 1 && r.step >= 3 {
                let scanner_opt = self.ctx.block_scanner.read().await.clone();
                let mtp = if let Some(scanner) = scanner_opt.as_ref() {
                    scanner.get_median_time_past().await
                } else {
                    0
                };

                if r.timelock == 0 {
                    if let Some(scanner) = scanner_opt.as_ref() {
                        let own_pks = crate::swap::tru::TruValidator::load_all_vault_tru_pubkeys(&self.ctx.vault).await;
                        let min_atoms = r.tru_atoms.max(1);
                        let swaps = scanner.get_all_swaps().await;
                        if let Some(parsed_tl) = swaps.iter().find_map(|s| {
                            if s.is_spent || s.amount_atoms < min_atoms {
                                return None;
                            }
                            let script_bytes = hex::decode(&s.raw_script).ok()?;
                            let parsed =
                                crate::core::script::inspect_canonical_htlc_script(&script_bytes)?;
                            if parsed.hash160 == r.hash160
                                && parsed.timelock > 0
                                && own_pks.contains(&parsed.refund_pubkey)
                            {
                                Some(parsed.timelock)
                            } else {
                                None
                            }
                        }) {
                            r.timelock = parsed_tl;
                            {
                                let mut v = self.ctx.vault.lock().await;
                                if let Ok(mut recs) = v.load_records() {
                                    if let Some(vr) = recs.iter_mut().find(|vr| {
                                        vr.hash160 == r.hash160
                                            && vr.direction == 1
                                            && vr.timelock == 0
                                    }) {
                                        vr.timelock = parsed_tl;
                                        let _ = v.save_records(&recs);
                                    }
                                }
                            }
                            info!(
                                "[SWEEPER] Recovered Seller TRU HTLC timelock {} for 0x{} from BlockScanner.",
                                parsed_tl,
                                &hex::encode(r.hash160)[..8]
                            );
                        }
                    }
                }

                if r.timelock > 0 && mtp >= (r.timelock as u64) {
                    // P0-2: Rate-limit repeated unconfirmed TRU refund P2P broadcasts (45s) and keep
                    // `status = 0` until `BlockScanner` confirms the refund on-chain (`own_refunded` below).
                    let allow_refund_broadcast = {
                        use std::collections::HashMap;
                        use std::sync::{Mutex as StdMutex, OnceLock};
                        static LAST_TRU_REFUND_BROADCAST: OnceLock<StdMutex<HashMap<String, u64>>> = OnceLock::new();
                        let map = LAST_TRU_REFUND_BROADCAST.get_or_init(|| StdMutex::new(HashMap::new()));
                        if let Ok(mut guard) = map.lock() {
                            if guard.get(&hash_hex).is_some_and(|&ts| now_sec.saturating_sub(ts) < 45) {
                                false
                            } else {
                                if guard.len() > 2048 {
                                    guard.retain(|_, ts| now_sec.saturating_sub(*ts) < 600);
                                }
                                guard.insert(hash_hex.clone(), now_sec);
                                true
                            }
                        } else {
                            true
                        }
                    };
                    if !allow_refund_broadcast {
                        continue;
                    }
                    info!("[SWEEPER] TRU HTLC timelock expired (MTP {} >= {}). Attempting autonomous TRU refund...", mtp, r.timelock);
                    let min_atoms = (r.tru_atoms > 0).then_some(r.tru_atoms);
                    match self.try_refund_tru_with_min_atoms(r.hash160, r.timelock, min_atoms).await {
                        Ok(txid) => {
                            info!("[SWEEPER] TRU refund broadcast (awaiting on-chain confirmation): TXID {}", txid);
                        }
                        Err(e) => {
                            if is_no_unspent_tru_htlc_err(&e) {
                                if let Some(scanner) = scanner_opt.as_ref() {
                                    let all = scanner.get_all_swaps().await;
                                    let own_pks = crate::swap::tru::TruValidator::load_all_vault_tru_pubkeys(&self.ctx.vault).await;
                                    let matching_spent: Vec<_> = all
                                        .iter()
                                        .filter(|s| s.is_spent && s.hash160_hex.eq_ignore_ascii_case(&hash_hex))
                                        .collect();
                                    let claimed_opt = matching_spent.iter().find(|s| {
                                        s.status == crate::tru_p2p::scanner::SwapStatus::Claimed
                                            || s.secret_hex.is_some()
                                    });
                                    if let Some(s) = claimed_opt {
                                        info!(
                                            "[SWEEPER] TRU HTLC for 0x{} was claimed on-chain! Keeping active for seller USDC claim.",
                                            &hash_hex[..8]
                                        );
                                        if let Some(ref sec_hex) = s.secret_hex {
                                            if let Ok(raw_sec) = hex::decode(sec_hex) {
                                                let sec_bytes = zeroize::Zeroizing::new(raw_sec);
                                                if sec_bytes.len() == 32 && crate::core::keys::hash160(&sec_bytes) == r.hash160 {
                                                    let mut vault = self.ctx.vault.lock().await;
                                                    if let Ok(mut recs) = vault.load_records() {
                                                        for vr in &mut recs {
                                                            if vr.hash160 == r.hash160 && vr.secret == [0u8; 32] {
                                                                vr.secret.copy_from_slice(&sec_bytes);
                                                            }
                                                        }
                                                        let _ = vault.save_records(&recs);
                                                    }
                                                }
                                            }
                                        }
                                    } else {
                                        let own_refunded = matching_spent.iter().any(|s| {
                                            hex::decode(&s.raw_script)
                                                .ok()
                                                .and_then(|raw| crate::core::script::inspect_canonical_htlc_script(&raw))
                                                .map(|p| p.hash160 == r.hash160 && own_pks.contains(&p.refund_pubkey))
                                                .unwrap_or(false)
                                        });
                                        if own_refunded {
                                            info!(
                                                "[SWEEPER] TRU HTLC for 0x{} was already refunded on-chain. Marking record status expired/closed.",
                                                &hash_hex[..8]
                                            );
                                            self.mark_record_status(r.hash160, 2).await;
                                        }
                                    }
                                }
                            }
                            debug!("[SWEEPER] TRU refund attempt for 0x{}: {}", &hash_hex[..8], e);
                        }
                    }
                }
            }
        }
    }

    pub(super) async fn query_base_swap_state_for_account(&self, account_index: u32, swap_id_hex: &str) -> Option<(bool, bool)> {
        let signer = self.ctx.get_evm_signer_for_account(account_index).await.ok()?;
        signer.query_swap_status(swap_id_hex).await.ok().flatten()
    }

    /// CAS-checked expiry for unmatched/pre-lock `step == 2` handshakes: refuses to overwrite
    /// if a concurrent lock already promoted the record to `step >= 3` or finalized `status != 0`.
    pub(super) async fn mark_step2_handshake_expired(&self, hash160: [u8; 20]) {
        let mut expired = false;
        {
            let mut vault = self.ctx.vault.lock().await;
            if let Ok(mut records) = vault.load_records() {
                for r in &mut records {
                    if r.hash160 == hash160 && r.status == 0 && r.step == 2 {
                        r.status = 2;
                        r.step = 4;
                        zeroize::Zeroize::zeroize(&mut r.secret);
                        expired = true;
                    }
                }
                if expired {
                    let _ = vault.save_records(&records);
                }
            }
        }
        if expired {
            let hash_hex = hex::encode(hash160);
            self.ctx.orderbook.purge_secret(&hash_hex).await;
        }
    }

    /// Updates status and sets terminal step of a local vault swap record by hash160.
    /// Never downgrades an already Completed (`status == 1`) swap to Refunded/Expired (`2`).
    pub(super) async fn mark_record_status(&self, hash160: [u8; 20], new_status: u8) {
        let mut modified = false;
        {
            let mut vault = self.ctx.vault.lock().await;
            if let Ok(mut records) = vault.load_records() {
                for r in &mut records {
                    if r.hash160 == hash160 && (r.status != new_status || r.step != 4) {
                        if new_status == 2 && r.status == 1 {
                            continue;
                        }
                        r.status = new_status;
                        r.step = 4;
                        if new_status == 2 {
                            zeroize::Zeroize::zeroize(&mut r.secret);
                        }
                        modified = true;
                    }
                }
                if modified {
                    let _ = vault.save_records(&records);
                }
            }
        }
        if modified && new_status == 2 {
            let hash_hex = hex::encode(hash160);
            self.ctx.orderbook.purge_secret(&hash_hex).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::should_expire_step2_handshake;

    #[test]
    fn test_should_expire_step2_handshake_respects_counterparty_lock_window() {
        let created = 1_790_000_000u64;
        let future_tl = (created + 86_400) as u32;

        // Zero created_at never expires unless timelock elapsed
        assert!(!should_expire_step2_handshake(0, future_tl, created + 700, false));
        assert!(should_expire_step2_handshake(0, created as u32 + 100, created + 100, false));

        // No counterparty lock: expires after 600s handshake timeout
        assert!(!should_expire_step2_handshake(created, future_tl, created + 599, false));
        assert!(should_expire_step2_handshake(created, future_tl, created + 600, false));

        // Counterparty already locked (e.g. Taker Buyer waiting >10m for 6 TRU confs): extended to 1800s
        assert!(!should_expire_step2_handshake(created, future_tl, created + 750, true));
        assert!(!should_expire_step2_handshake(created, future_tl, created + 1799, true));
        assert!(should_expire_step2_handshake(created, future_tl, created + 1800, true));

        // Expired timelock overrides everything
        assert!(should_expire_step2_handshake(created, created as u32 + 50, created + 50, true));
    }

    #[test]
    fn test_is_no_unspent_tru_htlc_err_matches_owned_and_legacy_messages() {
        assert!(super::is_no_unspent_tru_htlc_err(
            "No active unspent owned TRU HTLC found for 0xdeadbeef"
        ));
        assert!(super::is_no_unspent_tru_htlc_err(
            "No active unspent TRU HTLC found for 0xdeadbeef"
        ));
        assert!(!super::is_no_unspent_tru_htlc_err("Block scanner not ready"));
    }
}
