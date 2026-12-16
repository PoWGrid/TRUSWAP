use tracing::{debug, warn};
use crate::swap::context::SwapContext;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RelayMatchStatus {
    MakerStarted,
    BroadcastVerified,
    NotApplicable,
    Rejected,
}

#[allow(clippy::too_many_arguments)]
fn verify_taker_sig_for_params(
    direction: u8,
    is_solana: bool,
    order_id: &str,
    clean: &str,
    canonical_tru: &str,
    trimmed_base_sig: &str,
    norm_base_sig: &str,
    taker_solana: Option<&str>,
    signature_base: Option<&str>,
    signature_solana: Option<&str>,
    signature_tru: Option<&str>,
    relay_dom: &str,
) -> bool {
    if direction == 1 {
        if is_solana {
            if let (Some(sol_addr), Some(sig_sol)) = (taker_solana.map(str::trim), signature_solana) {
                let cs1 = crate::relay::crypto::canonical_take_message_solana(
                    order_id,
                    sol_addr,
                    canonical_tru,
                    relay_dom,
                );
                if let Ok(true) = crate::relay::crypto::verify_solana_signature(&cs1, sig_sol.trim(), sol_addr) {
                    return true;
                }
                if clean != order_id {
                    let cs2 = crate::relay::crypto::canonical_take_message_solana(
                        clean,
                        sol_addr,
                        canonical_tru,
                        relay_dom,
                    );
                    if let Ok(true) = crate::relay::crypto::verify_solana_signature(&cs2, sig_sol.trim(), sol_addr) {
                        return true;
                    }
                }
            }
            false
        } else if let Some(sig) = signature_base {
            verify_base_take_sigs(
                trimmed_base_sig,
                norm_base_sig,
                order_id,
                clean,
                canonical_tru,
                sig.trim(),
                relay_dom,
            )
        } else {
            false
        }
    } else if direction == 2 {
        if let Some(sig_tru) = signature_tru {
            let clean_sig = sig_tru.trim();
            let chk = |m: &str| {
                crate::relay::crypto::recover_tru_address(m, clean_sig)
                    .map(|r| r == canonical_tru)
                    .unwrap_or(false)
            };
            if is_solana {
                if let Some(sol_addr) = taker_solana.map(str::trim) {
                    return chk(&crate::relay::crypto::canonical_take_message_solana(
                        order_id,
                        sol_addr,
                        canonical_tru,
                        relay_dom,
                    )) || chk(&crate::relay::crypto::canonical_take_message_solana(
                        clean,
                        sol_addr,
                        canonical_tru,
                        relay_dom,
                    ));
                }
            } else {
                return [trimmed_base_sig, norm_base_sig].iter().any(|cand| {
                    chk(&crate::relay::crypto::canonical_take_message(
                        order_id,
                        cand,
                        canonical_tru,
                        relay_dom,
                    )) || chk(&crate::relay::crypto::canonical_take_message(
                        clean,
                        cand,
                        canonical_tru,
                        relay_dom,
                    ))
                });
            }
        }
        false
    } else {
        false
    }
}

fn norm_base_addr_opt(raw: &str) -> Option<String> {
    let t = raw.trim();
    let h = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")).unwrap_or(t);
    if h.len() == 40 && hex::decode(h).map(|b| b.len() == 20 && !b.iter().all(|&x| x == 0)).unwrap_or(false) {
        Some(format!("0x{}", h.to_lowercase()))
    } else {
        None
    }
}

fn is_valid_solana_addr(s: &str) -> bool {
    s.len() >= 32
        && s.len() <= 44
        && crate::core::keys::base58_decode(s)
            .map(|b| b.len() == 32 && !b.iter().all(|&x| x == 0))
            .unwrap_or(false)
}

fn verify_base_take_sigs(trimmed: &str, norm: &str, oid: &str, clean: &str, tru: &str, sig: &str, dom: &str) -> bool {
    for cand in [trimmed, norm] {
        for target_id in [oid, clean] {
            let msg = crate::relay::crypto::canonical_take_message(target_id, cand, tru, dom);
            if let Ok(signer) = crate::relay::crypto::recover_personal_sign_address(&msg, sig) {
                if signer.eq_ignore_ascii_case(norm) {
                    return true;
                }
            }
        }
    }
    false
}

pub struct OrderMatcher;

impl OrderMatcher {
    /// Backward-compatible wrapper returning matched swap parameters only when this node
    /// is the open Maker transitioning its swap record into execution.
    #[allow(clippy::too_many_arguments)]
    pub async fn process_order_matched(
        ctx: &SwapContext,
        order_id_or_hash: &str,
        taker_tru_address: &str,
        taker_tru_pubkey: Option<&str>,
        taker_base: &str,
        taker_solana: Option<&str>,
        signature_base: Option<&str>,
        signature_solana: Option<&str>,
        signature_tru: Option<&str>,
    ) -> Option<MatchedSwapParams> {
        let (_status, params) = Self::process_order_matched_with_status(
            ctx,
            order_id_or_hash,
            taker_tru_address,
            taker_tru_pubkey,
            taker_base,
            taker_solana,
            signature_base,
            signature_solana,
            signature_tru,
        )
        .await;
        params
    }

    /// Validates taker signatures and classifies an OrderMatched event for Makers,
    /// Takers receiving their own relay broadcast echo, and third-party observers.
    #[allow(clippy::too_many_arguments)]
    pub async fn process_order_matched_with_status(
        ctx: &SwapContext,
        order_id_or_hash: &str,
        taker_tru_address: &str,
        taker_tru_pubkey: Option<&str>,
        taker_base: &str,
        taker_solana: Option<&str>,
        signature_base: Option<&str>,
        signature_solana: Option<&str>,
        signature_tru: Option<&str>,
    ) -> (RelayMatchStatus, Option<MatchedSwapParams>) {
        let clean = crate::core::strip_0x_prefix(order_id_or_hash).to_lowercase();
        if clean.is_empty() || clean.len() > 128 || clean.chars().all(|c| c == '0') {
            return (RelayMatchStatus::Rejected, None);
        }
        let clean_tru_pk = crate::core::strip_0x_prefix(taker_tru_address);
        // Canonical 103-byte TRU HTLCs use secp256k1 OP_CHECKSIG; reject truq1:... WOTS+ descriptors
        // so taker_tru_pubkey is always cryptographically bound to the signed canonical_tru address.
        let is_valid_tru = !taker_tru_address.trim().is_empty() && (
            (clean_tru_pk.len() == 66
                && (clean_tru_pk.starts_with("02") || clean_tru_pk.starts_with("03"))
                && crate::core::keys::validate_compressed_tru_pubkey_hex(clean_tru_pk, None).is_some())
            || crate::core::keys::tru_address_to_pkh(taker_tru_address.trim()).is_some()
        );
        if !is_valid_tru {
            warn!("[SECURITY-ALERT] OrderMatched rejected for {}: invalid taker_tru_address {:?}", clean, taker_tru_address);
            return (RelayMatchStatus::Rejected, None);
        }
        let canonical_tru = crate::relay::crypto::normalize_to_tru_address(taker_tru_address);

        let (all_base_addrs, all_sol_addrs, all_tru_addrs, target_rec) = {
            let mut v = ctx.vault.lock().await;
            let (mut b_set, mut s_set, mut t_set) = (std::collections::HashSet::new(), std::collections::HashSet::new(), std::collections::HashSet::new());
            if let Ok(accs) = v.get_accounts() {
                for a in accs {
                    if !a.base_address.is_empty() { b_set.insert(a.base_address.to_lowercase()); }
                    if !a.solana_address.is_empty() { s_set.insert(a.solana_address); }
                    if !a.address.is_empty() { t_set.insert(a.address); }
                }
            }
            if let Ok(b) = v.get_base_address() { b_set.insert(b.to_lowercase()); }
            if let Ok(s) = v.get_solana_address() { s_set.insert(s); }
            if let Ok(t) = v.get_address() { t_set.insert(t); }
            let rec = v.load_records().unwrap_or_default().into_iter().find(|r| hex::encode(r.hash160).to_lowercase() == clean || hex::encode(r.swap_id).to_lowercase() == clean);
            (b_set, s_set, t_set, rec)
        };

        let ob_order_opt = ctx.orderbook.get_order_by_hash(&clean).await;
        let is_order_solana = ob_order_opt
            .as_ref()
            .map(|o| {
                o.source_chain.to_lowercase().contains("solana")
                    || o.chain.as_deref().unwrap_or("").to_lowercase().contains("solana")
                    || o.counter_chain.as_deref().unwrap_or("").to_lowercase().contains("solana")
            })
            .unwrap_or(false);
        let direction = if let Some(ref r) = target_rec { r.direction }
        else if let Some(ref order) = ob_order_opt {
            if matches!(order.side, crate::swap::orderbook::OrderSide::BuyTruWithBaseUsdc) { 2 } else { 1 }
        } else { 1 };

        let order_id = ob_order_opt.as_ref().map(|o| o.id.to_lowercase()).unwrap_or_else(|| clean.clone());
        let trimmed_sol = taker_solana.map(str::trim).filter(|s| !s.is_empty());
        let is_solana = if let Some(ref r) = target_rec {
            if r.is_solana() {
                true
            } else if r.is_base() {
                false
            } else if ob_order_opt.is_some() {
                is_order_solana
            } else {
                // Fail closed to Base for legacy records lacking chain sentinel: never let an
                // incoming `taker_solana` field hijack a Base order onto Solana.
                false
            }
        } else if ob_order_opt.is_some() {
            is_order_solana
        } else {
            trimmed_sol.is_some()
        };
        if !is_solana && trimmed_sol.is_some() {
            warn!("[SECURITY-ALERT] OrderMatched rejected for {}: non-empty taker_solana on non-Solana order", clean);
            return (RelayMatchStatus::Rejected, None);
        }

        let norm_base_opt = norm_base_addr_opt(taker_base);
        let is_self_tru = all_tru_addrs.contains(&canonical_tru);
        let relay_dom = ctx.relay_domain().await;
        let trimmed_base_sig = taker_base.trim();
        let norm_base_sig = norm_base_opt.as_deref().unwrap_or(trimmed_base_sig);

        let is_open_maker = target_rec.as_ref().is_some_and(|r| r.status == 0 && r.step < 2);
        if !is_open_maker {
            if let Some(ref r) = target_rec {
                if !is_self_tru {
                    warn!("[SECURITY-ALERT] OrderMatched rejected for {}: swap record already matched or finalized (step={}, status={})", clean, r.step, r.status);
                    return (RelayMatchStatus::Rejected, None);
                }
            }
            if is_solana {
                if let Some(s) = trimmed_sol {
                    if !is_valid_solana_addr(s) {
                        return (RelayMatchStatus::Rejected, None);
                    }
                }
            } else if norm_base_opt.is_none() {
                return (RelayMatchStatus::Rejected, None);
            }
            let eff_dir = if target_rec.is_some() || ob_order_opt.is_some() {
                direction
            } else if signature_tru.is_some() && signature_base.is_none() && signature_solana.is_none() {
                2
            } else {
                1
            };
            let verified = verify_taker_sig_for_params(
                eff_dir,
                is_solana,
                &order_id,
                &clean,
                &canonical_tru,
                trimmed_base_sig,
                norm_base_sig,
                trimmed_sol,
                signature_base,
                signature_solana,
                signature_tru,
                &relay_dom,
            );
            if verified {
                if target_rec.as_ref().is_some_and(|r| r.status != 0) {
                    debug!("[MATCHING] Ignoring late OrderMatched broadcast for finalized local swap {}", clean);
                    return (RelayMatchStatus::NotApplicable, None);
                }
                return (RelayMatchStatus::BroadcastVerified, None);
            }
            if target_rec.is_none() && ob_order_opt.is_none() && !is_self_tru {
                return (RelayMatchStatus::NotApplicable, None);
            }
            warn!("[SECURITY-ALERT] OrderMatched rejected for {}: Taker signature verification failed!", clean);
            return (RelayMatchStatus::Rejected, None);
        }

        if is_self_tru {
            warn!("[SECURITY-ALERT] OrderMatched rejected for {}: self-swap detected (taker_tru is local wallet)", clean);
            return (RelayMatchStatus::Rejected, None);
        }

        if is_solana {
            if let Some(s) = trimmed_sol {
                if !is_valid_solana_addr(s) || all_sol_addrs.contains(s) {
                    warn!("[SECURITY-ALERT] OrderMatched rejected for {}: invalid, zero, or self taker_solana address {:?}", clean, taker_solana);
                    return (RelayMatchStatus::Rejected, None);
                }
            }
        } else if !norm_base_opt.as_ref().map(|b| !all_base_addrs.contains(b)).unwrap_or(false) {
            warn!("[SECURITY-ALERT] OrderMatched rejected for {}: invalid, zero, or self taker_base address {:?}", clean, taker_base);
            return (RelayMatchStatus::Rejected, None);
        }

        let is_verified = verify_taker_sig_for_params(
            direction,
            is_solana,
            &order_id,
            &clean,
            &canonical_tru,
            trimmed_base_sig,
            norm_base_sig,
            trimmed_sol,
            signature_base,
            signature_solana,
            signature_tru,
            &relay_dom,
        );
        if !is_verified {
            warn!("[SECURITY-ALERT] OrderMatched rejected for {}: Taker signature verification failed!", clean);
            let alert_msg = if direction == 2 {
                format!("[Security Guard] Blocked fake TakeOrder for 0x{}... Invalid cryptographic TRU signature!", &clean[..8.min(clean.len())])
            } else {
                format!("[Security Guard] Blocked fake TakeOrder for 0x{}... Invalid cryptographic signature!", &clean[..8.min(clean.len())])
            };
            ctx.tui.log(alert_msg).await;
            return (RelayMatchStatus::Rejected, None);
        }

        let Some(_) = crate::core::keys::tru_address_to_pkh(&canonical_tru) else {
            warn!("[SECURITY-ALERT] OrderMatched rejected for {}: non-P2PKH canonical_tru {:?}", clean, canonical_tru);
            return (RelayMatchStatus::Rejected, None);
        };
        let expected_addr = Some(canonical_tru.as_str());
        let pubkey_to_store = taker_tru_pubkey
            .and_then(|pk| crate::core::keys::validate_compressed_tru_pubkey_hex(pk, expected_addr))
            .or_else(|| crate::core::keys::validate_compressed_tru_pubkey_hex(taker_tru_address, expected_addr));

        // Atomic vault state transition FIRST so concurrent cancels or losing taker matches
        // never overwrite orderbook counterparty metadata or return stale `target_rec`.
        let mut matched_rec = None;
        {
            let mut vault_lock = ctx.vault.lock().await;
            if let Ok(mut records) = vault_lock.load_records() {
                let mut modified = false;
                for r in &mut records {
                    let r_hash = hex::encode(r.hash160).to_lowercase();
                    let r_id = hex::encode(r.swap_id).to_lowercase();
                    if (r_hash == clean || r_id == clean) && r.status == 0 && r.step < 2 {
                        r.status = 0;
                        let effective_taker_addr = if is_solana {
                            trimmed_sol
                                .filter(|s| !all_sol_addrs.contains(*s))
                                .map(str::to_string)
                                .unwrap_or_default()
                        } else {
                            norm_base_opt
                                .as_ref()
                                .filter(|b| !all_base_addrs.contains(*b))
                                .cloned()
                                .unwrap_or_default()
                        };
                        if !effective_taker_addr.is_empty() && r.direction == 2 && r.secret != [0u8; 32] {
                            r.beneficiary = effective_taker_addr;
                        }
                        let now_sec = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_secs();
                        r.step = 2; // Verified matched trade
                        // Reset handshake timeout from match time so long-lived open orders do not expire immediately upon match.
                        r.created_at = now_sec;
                        // Normalize and persist on-chain first-lock timelock immediately so retry swap_id stays stable.
                        r.timelock = crate::core::script::normalize_first_lock_timelock(
                            r.timelock,
                            now_sec.min(u32::MAX as u64) as u32,
                        );
                        if r.direction == 1 {
                            if let Some(ref pk) = pubkey_to_store {
                                vault_lock.counterparty_pubkeys.insert(r.hash160, pk.clone());
                            }
                        }
                        modified = true;
                        matched_rec = Some(r.clone());
                    }
                }
                if modified {
                    let _ = vault_lock.save_records(&records);
                }
            }
        }

        let Some(rec) = matched_rec else {
            return (RelayMatchStatus::Rejected, None);
        };

        let store_base = norm_base_opt.as_deref().unwrap_or(taker_base.trim());
        for key in std::iter::once(clean.as_str()).chain(ob_order_opt.as_ref().map(|o| o.hash160_hex.as_str())) {
            if let Some(ref pk) = pubkey_to_store { ctx.orderbook.set_taker_pubkey(key, pk).await; }
            if !store_base.is_empty() { ctx.orderbook.set_taker_base(key, store_base).await; }
            if let Some(sol) = trimmed_sol { ctx.orderbook.set_taker_solana(key, sol).await; }
            ctx.orderbook.mark_matched(key).await;
        }

        let fallback_sol = if is_solana {
            ob_order_opt.and_then(|o| o.maker_solana_address.or(o.taker_solana_address))
                .filter(|s| !all_sol_addrs.contains(s)).unwrap_or_default()
        } else { String::new() };
        let target_beneficiary = if is_solana {
            trimmed_sol.filter(|s| !all_sol_addrs.contains(*s))
                .map(str::to_string)
                .unwrap_or_else(|| if rec.is_solana() && !all_sol_addrs.contains(&rec.beneficiary) { rec.beneficiary.clone() } else { fallback_sol })
        } else {
            norm_base_opt.as_ref().filter(|b| !all_base_addrs.contains(*b)).cloned()
                .unwrap_or_else(|| if !rec.beneficiary.is_empty() && !all_base_addrs.contains(&rec.beneficiary.to_lowercase()) { rec.beneficiary.clone() } else { String::new() })
        };

        if rec.hash160 == [0u8; 20] {
            return (RelayMatchStatus::Rejected, None);
        }

        (
            RelayMatchStatus::MakerStarted,
            Some(MatchedSwapParams {
                hash160: rec.hash160,
                direction: rec.direction,
                secret: rec.secret,
                timelock: rec.timelock,
                amount_tru: crate::core::units::atoms_to_tru(rec.tru_atoms),
                amount_usdc: crate::core::units::atomic_to_usdc(rec.usdc_atomic),
                is_solana,
                target_beneficiary,
            }),
        )
    }
}

pub struct MatchedSwapParams {
    pub hash160: [u8; 20],
    pub direction: u8,
    pub secret: [u8; 32],
    pub timelock: u32,
    pub amount_tru: f64,
    pub amount_usdc: f64,
    pub is_solana: bool,
    pub target_beneficiary: String,
}

impl Drop for MatchedSwapParams {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.secret.zeroize();
    }
}

