use std::sync::Arc;
use tokio::sync::{Mutex, RwLock};
use tracing::{info, warn};
use crate::swap::orderbook::Orderbook;
use crate::tru_p2p::scanner::BlockScanner;
use crate::tui::TuiManager;
use crate::wallet::keystore::EncryptedVault;
use crate::wallet::vault::TruLiteClient;

pub(crate) fn can_lock_record_for_tru(r: &crate::wallet::keystore::SwapRecord) -> bool {
    r.direction == 1 && r.status == 0 && r.step == 2
}

/// Advances swap step on counter-chain lock detection without bypassing Seller `step == 2` lock gate.
pub(crate) fn step_after_detected(direction: u8, current_step: u8) -> u8 {
    if direction == 1 { current_step.max(2) } else { current_step.max(3) }
}

/// Resolves TRU HTLC timelock safely for Maker Seller (first lock) vs Responder Seller (second lock).
pub(crate) fn resolve_tru_lock_timelock(timelock: u32, now_sec: u32, is_responder: bool) -> Option<u32> {
    if is_responder && timelock <= now_sec.saturating_add(3600) { return None; }
    Some(if is_responder { timelock.min(now_sec.saturating_add(crate::core::script::MAX_HTLC_TIMELOCK_SECS)) } else { crate::core::script::normalize_first_lock_timelock(timelock, now_sec) })
}

/// Returns `true` when the counterparty lock or settlement has already progressed past TRU lock (`step == 3`),
/// avoiding false positives from `r.swap_id` which holds the `order_id` prior to counter-chain lock.
pub(crate) fn is_counterparty_locked_record(r: &crate::wallet::keystore::SwapRecord, hash160: &[u8; 20]) -> bool {
    r.hash160 == *hash160 && (r.step >= 4 || r.status != 0)
}

/// Security [C-2] / [P0-1]: Rejects conflicting counter-chain `swap_id`s once a confirmed
/// counter-chain swap ID is already pinned (even while `step == 2` TRU lock is in flight) or
/// once the record has progressed past step 2, while allowing a Maker Seller's first verified
/// counter-chain lock when `r.swap_id` still holds the local Relay `order_id`.
pub(crate) fn should_reject_mismatched_counterchain_swap_id(
    step: u8,
    direction: u8,
    secret: &[u8; 32],
    record_swap_id: &[u8; 32],
    order_sid: &[u8; 32],
    has_confirmed_counterchain_swap_id: bool,
) -> bool {
    if *record_swap_id == [0u8; 32] || *record_swap_id == *order_sid {
        return false;
    }
    if has_confirmed_counterchain_swap_id {
        return true;
    }
    if step < 3 {
        return false;
    }
    if step == 3 && direction == 1 && *secret != [0u8; 32] {
        return false;
    }
    true
}

/// Returns `true` only when `swaps` already contains a valid unspent (or already claimed)
/// canonical TRU HTLC for `hash160` whose `refund_pubkey` belongs to `own_pubkeys`,
/// `amount_atoms >= min_atoms`, and optional `claim_pubkey` matches the intended buyer.
/// Prevents both foreign decoys and 1-atom own-refund-pubkey dust decoys from blocking Seller lock.
pub(crate) fn has_existing_own_tru_htlc(
    swaps: &[crate::tru_p2p::scanner::DiscoveredTruSwap],
    hash160: &[u8; 20],
    own_pubkeys: &[[u8; 33]],
    expected_claim_pubkey: Option<&[u8; 33]>,
    min_atoms: u64,
) -> bool {
    let hash_hex = hex::encode(hash160);
    let min_req = min_atoms.max(1);
    swaps.iter().any(|s| {
        if !s.hash160_hex.eq_ignore_ascii_case(&hash_hex) || s.amount_atoms < min_req {
            return false;
        }
        let is_live_or_claimed =
            !s.is_spent || s.status == crate::tru_p2p::scanner::SwapStatus::Claimed;
        if !is_live_or_claimed {
            return false;
        }
        let Ok(raw) = hex::decode(s.raw_script.trim()) else {
            return false;
        };
        crate::core::script::inspect_canonical_htlc_script(&raw)
            .map(|p| {
                p.hash160 == *hash160
                    && own_pubkeys.contains(&p.refund_pubkey)
                    && expected_claim_pubkey.is_none_or(|cpk| p.claim_pubkey == *cpk)
            })
            .unwrap_or(false)
    })
}

/// Returns `true` when verified mempool contains an unconfirmed canonical TRU HTLC for `hash160`
/// owned by `own_pubkeys` meeting `min_atoms` (and optional `expected_claim_pubkey`).
pub(crate) fn has_verified_mempool_own_tru_htlc(
    mempool: &[crate::tru_p2p::scanner::MempoolEntry],
    hash160: &[u8; 20],
    own_pubkeys: &[[u8; 33]],
    expected_claim_pubkey: Option<&[u8; 33]>,
    min_atoms: u64,
) -> bool {
    let hash_hex = hex::encode(hash160);
    let min_req = min_atoms.max(1);
    mempool.iter().any(|m| {
        if !m.inputs_verified || !m.is_htlc {
            return false;
        }
        if !m
            .htlc_hash160
            .as_deref()
            .is_some_and(|h| h.eq_ignore_ascii_case(&hash_hex))
        {
            return false;
        }
        m.outputs.iter().any(|o| {
            if !o.is_htlc || o.amount_atoms < min_req {
                return false;
            }
            let Ok(raw) = hex::decode(o.script_pubkey.trim()) else {
                return false;
            };
            crate::core::script::inspect_canonical_htlc_script(&raw)
                .map(|p| {
                    p.hash160 == *hash160
                        && own_pubkeys.contains(&p.refund_pubkey)
                        && expected_claim_pubkey.is_none_or(|cpk| p.claim_pubkey == *cpk)
                })
                .unwrap_or(false)
        })
    })
}

pub struct TruLock;

impl TruLock {
    /// Resolves the counterparty's compressed TRU claim pubkey from in-memory orderbook or durable vault storage.
    pub(crate) async fn resolve_claim_pubkey(
        vault: &Arc<Mutex<EncryptedVault>>,
        orderbook: &Arc<Orderbook>,
        hash160: [u8; 20],
        own_pubkey: Option<&[u8; 33]>,
    ) -> Option<String> {
        let hash_hex = hex::encode(hash160);
        if let Some(pk) = orderbook.get_counterparty_claim_pubkey(&hash_hex, own_pubkey).await {
            return Some(pk);
        }

        let own_hex = own_pubkey.map(|pk| hex::encode(pk).to_lowercase());
        let mut fallback_pk = None;
        {
            let v = vault.lock().await;
            if let Some(pk) = v.get_counterparty_pubkey(&hash160) {
                if let Some(valid) = crate::core::keys::validate_compressed_tru_pubkey_hex(&pk, None) {
                    let is_own = own_hex
                        .as_deref()
                        .map(|o| valid.eq_ignore_ascii_case(o))
                        .unwrap_or(false);
                    if !is_own {
                        fallback_pk = Some(valid);
                    }
                }
            }
            if fallback_pk.is_none() {
                if let Ok(recs) = v.load_records() {
                    for r in recs {
                        if r.hash160 == hash160 && !r.beneficiary.is_empty() {
                            fallback_pk = orderbook.resolve_pubkey(&r.beneficiary).await;
                            break;
                        }
                    }
                }
            }
        }
        if fallback_pk.is_none() {
            info!("TruLock: counterparty claim pubkey not found for 0x{}...", &hash_hex[..8]);
        }
        fallback_pk
    }

    /// Locks TRU funds into HTLC on TRU network once order is matched.
    #[allow(clippy::too_many_arguments)]
    pub async fn lock_htlc(
        vault: &Arc<Mutex<EncryptedVault>>,
        block_scanner: &Arc<RwLock<Option<Arc<BlockScanner>>>>,
        tru_client: &Arc<TruLiteClient>,
        orderbook: &Arc<Orderbook>,
        tui: &Arc<TuiManager>,
        tru_lock_mutex: &Arc<Mutex<()>>,
        amount_tru: f64,
        hash160: [u8; 20],
        timelock: u32,
    ) -> Option<String> {
        let _lock = tru_lock_mutex.lock().await;
        let hash_hex = hex::encode(hash160);
        if !amount_tru.is_finite() || amount_tru <= 0.0 || hash160 == [0u8; 20] {
            warn!("TruLock: Refusing to lock invalid TRU amount ({}) or zero hash160", amount_tru);
            return None;
        }
        if let Some(existing_tx) = orderbook.get_tru_lock_tx(&hash_hex).await {
            warn!("TruLock: Refusing duplicate TRU lock for 0x{} (already recorded TX {})", &hash_hex[..8], existing_tx);
            return None;
        }

        // Security check: Refuse to lock TRU unless local vault record is an active unmatched-lock Seller record at step=2
        let mut is_responder_opt: Option<bool> = None;
        {
            let vault_lock = vault.lock().await;
            if let Ok(records) = vault_lock.load_records() {
                if let Some(r) = records.iter().find(|r| r.hash160 == hash160) {
                    if !can_lock_record_for_tru(r) {
                        warn!(
                            "TruLock: Refusing to lock TRU for 0x{} (dir={}, status={}, step={})",
                            &hash_hex[..8], r.direction, r.status, r.step
                        );
                        return None;
                    }
                    is_responder_opt = Some(r.secret == [0u8; 32]);
                }
            }
        }
        let is_responder = if let Some(v) = is_responder_opt {
            v
        } else {
            orderbook
                .get_order_by_hash(&hash_hex)
                .await
                .map(|o| o.side == crate::swap::orderbook::OrderSide::BuyTruWithBaseUsdc)
                .unwrap_or(false)
        };

        let (target_acc_idx, own_pubkey, all_own_pubkeys, target_tru_addr, active_tru_addr) = {
            let mut vl = vault.lock().await;
            let active_idx = vl.get_active_account_index();
            let target_acc = vl.load_records().ok().and_then(|recs| recs.iter().find(|r| r.hash160 == hash160).map(|r| r.account_index)).unwrap_or(active_idx);
            let Ok(pk) = vl.get_account_tru_pubkey(target_acc) else { warn!("TruLock: invalid target account {}", target_acc); return None; };
            let Ok(target_addr) = vl.get_account_tru_address(target_acc) else { warn!("TruLock: invalid target account {}", target_acc); return None; };
            let active_addr = if target_acc == active_idx { target_addr.clone() } else { vl.get_account_tru_address(active_idx).unwrap_or_default() };
            if target_addr.is_empty() || active_addr.is_empty() { warn!("TruLock: empty vault TRU address"); return None; }
            let mut all_pks: Vec<[u8; 33]> = vl.get_all_tru_pubkeys().into_iter().map(|(_, p)| p).collect();
            if let Ok(p) = vl.get_pub_key() {
                if !all_pks.contains(&p) {
                    all_pks.push(p);
                }
            }
            (target_acc, Some(pk), all_pks, target_addr, active_addr)
        };

        let claim_pubkey_hex = match Self::resolve_claim_pubkey(vault, orderbook, hash160, own_pubkey.as_ref()).await {
            Some(pk) => pk,
            None => return None,
        };
        let pubkey_bytes = match hex::decode(&claim_pubkey_hex) {
            Ok(b) if b.len() == 33 => b,
            _ => {
                warn!("TruLock: invalid pubkey len or format: {}", claim_pubkey_hex);
                return None;
            }
        };
        let mut claim_pubkey = [0u8; 33];
        claim_pubkey.copy_from_slice(&pubkey_bytes);

        let min_lock_atoms = crate::core::units::tru_to_atoms(amount_tru).unwrap_or(1).max(1);
        if let Some(scanner) = block_scanner.read().await.as_ref() {
            let existing = scanner.get_all_swaps().await;
            let mempool = scanner.get_mempool().await;
            if has_existing_own_tru_htlc(&existing, &hash160, &all_own_pubkeys, Some(&claim_pubkey), min_lock_atoms)
                || has_verified_mempool_own_tru_htlc(&mempool, &hash160, &all_own_pubkeys, Some(&claim_pubkey), min_lock_atoms)
            {
                warn!("TruLock: Refusing duplicate TRU lock for 0x{} (own on-chain/mempool HTLC already exists)", &hash_hex[..8]);
                return None;
            }
        }

        // Safety verification: Do not lock TRU to own vault pubkey
        if all_own_pubkeys.iter().any(|pk| pk == &claim_pubkey) {
            warn!("TruLock: Refusing to lock TRU to own vault pubkey for 0x{}!", &hash_hex[..8]);
            return None;
        }

        let spendable_utxos = if let Some(scanner) = block_scanner.read().await.as_ref() {
            let current_height = scanner.verified_height();
            let utxos = if target_tru_addr == active_tru_addr {
                scanner.get_vault_utxos().await
            } else {
                scanner.get_spendable_utxos_for_address(&target_tru_addr).await
            };
            utxos
                .into_iter()
                .filter(|u| u.block_height > 0 && current_height >= u.block_height as u64)
                .collect()
        } else {
            Vec::new()
        };

        let now_sec = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs() as u32;
        let Some(onchain_timelock) = resolve_tru_lock_timelock(timelock, now_sec, is_responder) else {
            warn!("TruLock: Refusing stale responder TRU timelock {} for 0x{}", timelock, &hash_hex[..8]);
            return None;
        };

        match tru_client.lock_htlc_with_utxos_unlocked(
            amount_tru,
            &hash160,
            &claim_pubkey,
            onchain_timelock,
            spendable_utxos,
            Some(target_acc_idx),
        ).await {
            Ok((txid, _vout, spent, change)) => {
                info!("Autonomous TRU Lock broadcast succeeded: TXID {}", txid);
                tui.log(format!("Auto-locked {:.4} TRU on TRU chain (0x{}... TXID: {})", amount_tru, &hash_hex[..8], txid)).await;
                orderbook.record_tru_lock_tx(&hash_hex, &txid).await;
                if let Some(scanner) = block_scanner.read().await.as_ref() {
                    scanner.mark_spent_outpoints(&spent).await;
                    if let Some(c) = change {
                        scanner.add_vault_mempool_utxo(c).await;
                    }
                }
                let mut vault_lock = vault.lock().await;
                if let Ok(mut records) = vault_lock.load_records() {
                    let mut modified = false;
                    for r in &mut records {
                        if r.hash160 == hash160 && r.status == 0 {
                            r.step = 3;
                            r.timelock = onchain_timelock;
                            r.account_index = target_acc_idx;
                            modified = true;
                        }
                    }
                    if modified {
                        let _ = vault_lock.save_records(&records);
                    }
                }

                let v_clone = vault.clone();
                let tui_clone = tui.clone();
                let scanner_clone = block_scanner.clone();
                let ob_clone = orderbook.clone();
                let h_hex = hash_hex.clone();
                let txid_clone = txid.clone();
                tokio::spawn(async move {
                    let check_counterparty_locked = || async {
                        let v_locked = {
                            let v = v_clone.lock().await;
                            v.load_records()
                                .map(|recs| recs.iter().any(|r| is_counterparty_locked_record(r, &hash160)))
                                .unwrap_or(false)
                        };
                        v_locked || ob_clone.get_base_lock_tx(&h_hex).await.is_some()
                    };

                    if check_counterparty_locked().await {
                        tui_clone
                            .log(format!(
                                "[Seller Guard] TRU lock broadcasted (0x{}... TXID: {}); counterparty Base/Solana lock already detected.",
                                &h_hex[..8],
                                &txid_clone[..txid_clone.len().min(16)]
                            ))
                            .await;
                        return;
                    }

                    tui_clone.log(format!("[Seller Guard] TRU lock broadcasted (0x{}... TXID: {}), waiting for Buyer lock...", &h_hex[..8], &txid_clone[..txid_clone.len().min(16)])).await;
                    let mut last_confs = 0;
                    for _ in 0..600 {
                        tokio::time::sleep(tokio::time::Duration::from_secs(4)).await;
                        if check_counterparty_locked().await {
                            break;
                        }
                        let (_, confs) = if let Some(scanner) = scanner_clone.read().await.as_ref() {
                            scanner.get_swap_safety(&h_hex).await
                        } else {
                            (false, 0)
                        };
                        if confs > last_confs && confs <= 6 {
                            last_confs = confs;
                            tui_clone
                                .log(format!(
                                    "[Seller Guard] Waiting for Buyer USDC lock (0x{}... TRU confirmed: {} / 6 blocks)...",
                                    &h_hex[..8],
                                    confs
                                ))
                                .await;
                            if confs >= 6 {
                                break;
                            }
                        }
                    }
                });

                Some(txid)
            }
            Err(e) => {
                warn!("Autonomous TRU lock failed: {}", e);
                tui.log(format!("Auto-lock TRU error (0x{}...): {}", &hash_hex[..8], e)).await;
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{can_lock_record_for_tru, resolve_tru_lock_timelock};
    use crate::wallet::keystore::SwapRecord;

    fn mk_record(direction: u8, status: u8, step: u8) -> SwapRecord {
        SwapRecord {
            swap_id: [0u8; 32], secret: [0u8; 32], hash160: [0x11u8; 20],
            direction, step, status, tru_atoms: 100_000_000, usdc_atomic: 1_000_000,
            timelock: 0, created_at: 0, beneficiary: String::new(), account_index: 0,
        }
    }

    #[test]
    fn test_tru_lock_preconditions_and_timelock_clamp() {
        assert!(can_lock_record_for_tru(&mk_record(1, 0, 2)));
        assert!(!can_lock_record_for_tru(&mk_record(1, 0, 1)));
        assert!(!can_lock_record_for_tru(&mk_record(1, 0, 3)));
        assert!(!can_lock_record_for_tru(&mk_record(2, 0, 2)));
        assert!(!can_lock_record_for_tru(&mk_record(1, 2, 2)));

        let now = 1_750_000_000u32;
        assert_eq!(resolve_tru_lock_timelock(now + 100, now, false), Some(now + 14400));
        assert_eq!(resolve_tru_lock_timelock(now + 36000, now, false), Some(now + 36000));
        assert_eq!(resolve_tru_lock_timelock(now + 31_536_000, now, false), Some(now + 7 * 86400 - 3600));
        // Responder Seller must keep asymmetric second-lock window <= 7200s and abort if <= now+3600
        assert_eq!(resolve_tru_lock_timelock(now + 7199, now, true), Some(now + 7199));
        assert_eq!(resolve_tru_lock_timelock(now + 3600, now, true), None);
        assert_eq!(resolve_tru_lock_timelock(now + 8000, now, false), Some(now + 14400));
    }

    #[test]
    fn test_step_after_detected_preserves_seller_lock_gate() {
        let mut r = mk_record(1, 0, 2);
        r.step = super::step_after_detected(r.direction, r.step);
        assert_eq!(r.step, 2);
        assert!(can_lock_record_for_tru(&r), "Seller record must stay at step=2 so TruLock can execute");

        assert_eq!(super::step_after_detected(1, 0), 2);
        assert_eq!(super::step_after_detected(1, 3), 3);
        assert_eq!(super::step_after_detected(2, 1), 3);
        assert_eq!(super::step_after_detected(2, 2), 3);
    }

    #[test]
    fn test_is_counterparty_locked_record_ignores_order_id_in_swap_id() {
        let mut r = mk_record(1, 0, 3);
        // Order IDs inhabit r.swap_id on Maker/Taker creation before any counter-chain lock exists.
        r.swap_id = [0xab; 32];
        assert!(!super::is_counterparty_locked_record(&r, &[0x11u8; 20]));

        r.step = 4;
        assert!(super::is_counterparty_locked_record(&r, &[0x11u8; 20]));

        let mut settled = mk_record(1, 1, 3);
        assert!(super::is_counterparty_locked_record(&settled, &[0x11u8; 20]));

        settled.hash160 = [0x22u8; 20];
        assert!(!super::is_counterparty_locked_record(&settled, &[0x11u8; 20]));
    }

    #[test]
    fn test_should_reject_mismatched_counterchain_swap_id_cases() {
        let order_id = [0xaa; 32];
        let real_sid = [0xbb; 32];
        let attacker_sid = [0xcc; 32];
        let secret = [0x11; 32];
        let zero = [0u8; 32];

        // 1. Pre-lock steps (< 3) with NO confirmed swap_id yet, or matching/zero swap_ids, are allowed.
        assert!(!super::should_reject_mismatched_counterchain_swap_id(2, 1, &secret, &order_id, &real_sid, false));
        assert!(!super::should_reject_mismatched_counterchain_swap_id(3, 1, &zero, &zero, &real_sid, true));
        assert!(!super::should_reject_mismatched_counterchain_swap_id(3, 1, &secret, &real_sid, &real_sid, true));

        // 1b. P0-1 regression: even at step=2, once a confirmed counter-chain swap_id is pinned,
        // a conflicting swap_id (e.g. from a rival or spoofed lock) MUST be rejected.
        assert!(super::should_reject_mismatched_counterchain_swap_id(2, 1, &secret, &real_sid, &attacker_sid, true));
        assert!(super::should_reject_mismatched_counterchain_swap_id(2, 1, &zero, &real_sid, &attacker_sid, true));

        // 2. Maker Seller at step=3 receiving first verified counter-chain lock while r.swap_id holds order_id -> ALLOW.
        assert!(!super::should_reject_mismatched_counterchain_swap_id(3, 1, &secret, &order_id, &real_sid, false));

        // 3. Maker Seller after first confirmed counter-chain lock -> REJECT conflicting swap_id.
        assert!(super::should_reject_mismatched_counterchain_swap_id(3, 1, &secret, &order_id, &attacker_sid, true));
        assert!(super::should_reject_mismatched_counterchain_swap_id(3, 1, &secret, &real_sid, &attacker_sid, true));

        // 4. Responder Seller (secret == 0), Buyer (direction == 2), and step >= 4 mismatches -> REJECT.
        assert!(super::should_reject_mismatched_counterchain_swap_id(3, 1, &zero, &order_id, &attacker_sid, false));
        assert!(super::should_reject_mismatched_counterchain_swap_id(3, 2, &secret, &real_sid, &attacker_sid, false));
        assert!(super::should_reject_mismatched_counterchain_swap_id(4, 1, &secret, &order_id, &attacker_sid, false));
    }

    #[test]
    fn test_has_existing_own_tru_htlc_ignores_foreign_and_dust_own_pubkey_decoys() {
        let h160 = [0x42u8; 20];
        let mut claim_pk = [0x02u8; 33];
        claim_pk[1] = 0x11;
        let mut other_claim_pk = [0x03u8; 33];
        other_claim_pk[1] = 0x44;
        let mut own_pk = [0x02u8; 33];
        own_pk[1] = 0x22;
        let mut attacker_pk = [0x03u8; 33];
        attacker_pk[1] = 0x99;

        let mk = |refund_pk: &[u8; 33], cpk: &[u8; 33], atoms: u64| crate::tru_p2p::scanner::DiscoveredTruSwap {
            txid: "tx1".into(),
            vout: 0,
            block_height: 100,
            confirmations: 1,
            is_safe: false,
            amount_atoms: atoms,
            amount_tru: atoms as f64 / 1e8,
            hash160_hex: hex::encode(h160),
            timelock: 1_800_000_000,
            hours_remaining: 4.0,
            is_spent: false,
            spent_by_txid: None,
            status: crate::tru_p2p::scanner::SwapStatus::Active,
            raw_script: hex::encode(crate::core::script::build_canonical_htlc_script(
                &h160,
                cpk,
                refund_pk,
                1_800_000_000,
            )),
            secret_hex: None,
        };

        assert!(!super::has_existing_own_tru_htlc(&[mk(&attacker_pk, &claim_pk, 100_000_000)], &h160, &[own_pk], Some(&claim_pk), 100_000_000));
        // 1-atom own-refund-pubkey decoy or wrong-claim-pubkey decoy must NOT block Seller lock!
        assert!(!super::has_existing_own_tru_htlc(&[mk(&own_pk, &claim_pk, 1)], &h160, &[own_pk], Some(&claim_pk), 100_000_000));
        assert!(!super::has_existing_own_tru_htlc(&[mk(&own_pk, &other_claim_pk, 100_000_000)], &h160, &[own_pk], Some(&claim_pk), 100_000_000));
        assert!(super::has_existing_own_tru_htlc(
            &[mk(&attacker_pk, &claim_pk, 100_000_000), mk(&own_pk, &claim_pk, 100_000_000)],
            &h160,
            &[own_pk],
            Some(&claim_pk),
            100_000_000,
        ));
    }
}
