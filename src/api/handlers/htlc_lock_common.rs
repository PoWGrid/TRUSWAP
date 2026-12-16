#[cfg(test)]
use crate::core::script::{calculate_asymmetric_timelock, MIN_TIMELOCK_DELTA_SECS};
#[cfg(test)]
use crate::wallet::keystore::SwapRecord;

/// Normalizes a user-supplied hex hash/ID string by trimming whitespace, lowercasing, and removing `0x`.
pub fn normalize_hex_hash(raw: &str) -> String {
    let lower = raw.trim().to_lowercase();
    lower.strip_prefix("0x").unwrap_or(&lower).to_string()
}

/// Validates optional claim secret hex string; rejects malformed non-empty values fail-closed.
#[cfg(test)]
pub fn parse_secret_hex_opt(secret_hex: Option<&str>) -> Result<Option<[u8; 32]>, String> {
    let Some(raw) = secret_hex else {
        return Ok(None);
    };
    let clean = normalize_hex_hash(raw);
    if clean.is_empty() {
        return Ok(None);
    }
    let bytes = hex::decode(&clean).map_err(|e| format!("Invalid secret_hex hex encoding: {}", e))?;
    let arr: [u8; 32] = bytes
        .try_into()
        .map_err(|_| "Invalid secret_hex length: expected 32 bytes (64 hex chars)".to_string())?;
    Ok(Some(arr))
}

/// Resolves `(target_acc_idx, target_tru_addr, active_tru_addr)` fail-closed from EncryptedVault.
pub fn resolve_vault_tru_account(
    vault: &mut crate::wallet::keystore::EncryptedVault,
    requested_acc: Option<u32>,
) -> Result<(u32, String, String), String> {
    let active_idx = vault.get_active_account_index();
    let target_idx = requested_acc.unwrap_or(active_idx);
    let (_, target_addr, _) = vault.get_account_tru_key(target_idx)?;
    if target_addr.is_empty() {
        return Err(format!("Vault account {} has an empty TRU address", target_idx));
    }
    let (_, active_addr, _) = if target_idx == active_idx {
        ([0u8; 32], target_addr.clone(), [0u8; 33])
    } else {
        vault.get_account_tru_key(active_idx)?
    };
    if active_addr.is_empty() {
        return Err(format!("Active vault account {} has an empty TRU address", active_idx));
    }
    Ok((target_idx, target_addr, active_addr))
}

/// Validates swap completion status and resolves the account index for a counter-chain lock.
#[cfg(test)]
pub fn resolve_lock_account_index(
    records: &[SwapRecord],
    clean_hash: &str,
    requested_acc: Option<u32>,
    active_acc: u32,
) -> Result<u32, String> {
    let matched = records
        .iter()
        .find(|r| hex::encode(r.hash160).eq_ignore_ascii_case(clean_hash));
    if let Some(r) = matched {
        if r.status == 1 || r.status == 2 {
            return Err("Swap order has already been completed or settled".to_string());
        }
    }
    Ok(requested_acc.unwrap_or_else(|| matched.map(|r| r.account_index).unwrap_or(active_acc)))
}

/// Computes and strictly validates the counter-chain HTLC timelock against Seller's on-chain TRU HTLC.
#[cfg(test)]
pub fn resolve_counterchain_timelock(
    requested_timelock: Option<u32>,
    seller_tru_timelock: Option<u32>,
    now_sec: u32,
    chain_label: &str,
) -> Result<u32, String> {
    let tru_tl = seller_tru_timelock.ok_or_else(|| {
        "Seller TRU HTLC not found in block scanner for timelock alignment".to_string()
    })?;
    let max_timelock = now_sec + (7 * 86400) - 3600;
    let safe_default = calculate_asymmetric_timelock(tru_tl, now_sec)?.min(max_timelock);

    match requested_timelock {
        Some(tl) => {
            let min_timelock = now_sec + 960;
            if tl < min_timelock {
                return Err(format!(
                    "Timelock is too short: {} requires at least 16 minutes in the future (min required: {}, provided: {})",
                    chain_label, min_timelock, tl
                ));
            }
            if tl > max_timelock {
                return Err(format!(
                    "Timelock exceeds {} 7-day maximum limit (max allowed: {}, provided: {})",
                    chain_label, max_timelock, tl
                ));
            }
            let max_safe_against_tru = tru_tl.saturating_sub(MIN_TIMELOCK_DELTA_SECS);
            if tl > max_safe_against_tru {
                return Err(format!(
                    "Timelock violates {} asymmetric security delta against Seller TRU HTLC (max safe: {}, provided: {}, TRU timelock: {})",
                    chain_label, max_safe_against_tru, tl, tru_tl
                ));
            }
            Ok(tl)
        }
        None => Ok(safe_default),
    }
}

/// Verdict returned by [`inspect_step3_onchain_lock`] for `step >= 3 && status == 0` swaps.
pub(crate) enum Step3CancelAction {
    /// Funds are already confirmed claimed; archive locally as `status = 1`.
    ArchiveClaimed,
    /// No on-chain HTLC lock exists on any chain; mark `status = 2`.
    ArchiveUnlocked,
    /// On-chain HTLC commitment is active; refuse destructive cancellation.
    BlockOnchainLocked,
}

/// Pure classification helper for step >= 3 order cancellation commitment safety.
#[allow(clippy::too_many_arguments)]
pub(crate) fn classify_step3_cancel(
    is_claimed: bool,
    is_solana: bool,
    direction: u8,
    recorded_tru_lock: bool,
    tru_chain_active_or_claimed: bool,
    tru_mempool_pending: bool,
    has_recorded_counter_tx: bool,
    sol_onchain: bool,
) -> Step3CancelAction {
    if is_claimed {
        return Step3CancelAction::ArchiveClaimed;
    }
    let has_tru_commitment = tru_mempool_pending
        || tru_chain_active_or_claimed
        || (direction == 1 && recorded_tru_lock);
    if has_tru_commitment || has_recorded_counter_tx || sol_onchain || !is_solana {
        Step3CancelAction::BlockOnchainLocked
    } else {
        Step3CancelAction::ArchiveUnlocked
    }
}

/// Inspects on-chain and local lock state before allowing cancellation of a `step >= 3` swap.
pub(crate) async fn inspect_step3_onchain_lock(
    state: &crate::api::routes::AppState,
    record: &crate::wallet::keystore::SwapRecord,
    is_solana: bool,
    hash_hex: &str,
    base_swap_id: &str,
) -> Step3CancelAction {
    // Security [C-1]: only treat the specific verified counter-chain swap_id as claimed,
    // never raw hash160 which can be poisoned by unrelated third-party HTLCs.
    let is_claimed = !base_swap_id.is_empty() && state.orderbook.is_base_swap_claimed(base_swap_id).await;
    let recorded_tru_lock = state.orderbook.get_tru_lock_tx(hash_hex).await.is_some();
    let swaps = state.block_scanner.get_all_swaps().await;
    let tru_chain_active_or_claimed = swaps.iter().any(|s| {
        s.block_height > 0
            && s.hash160_hex.eq_ignore_ascii_case(hash_hex)
            && (!s.is_spent || matches!(s.status, crate::tru_p2p::scanner::SwapStatus::Claimed))
    });
    let tru_mempool_pending = state.block_scanner.get_verified_mempool().await.into_iter().any(|m| {
        m.is_htlc
            && m.htlc_hash160
                .as_deref()
                .map(|h| h.eq_ignore_ascii_case(hash_hex))
                .unwrap_or(false)
    });
    let has_recorded_counter_tx = state.orderbook.get_base_lock_tx(hash_hex).await.is_some()
        || (!base_swap_id.is_empty()
            && state.orderbook.get_base_lock_tx(base_swap_id).await.is_some());
    let sol_onchain = is_solana
        && (state.solana_watcher.resolve_onchain_swap_id(hash_hex).await.is_some()
            || (!base_swap_id.is_empty()
                && state.solana_watcher.resolve_onchain_swap_id(base_swap_id).await.is_some()));

    classify_step3_cancel(
        is_claimed,
        is_solana,
        record.direction,
        recorded_tru_lock,
        tru_chain_active_or_claimed,
        tru_mempool_pending,
        has_recorded_counter_tx,
        sol_onchain,
    )
}

#[cfg(test)]
mod tests {
    use super::{
        normalize_hex_hash, parse_secret_hex_opt, resolve_counterchain_timelock,
        resolve_lock_account_index, resolve_vault_tru_account,
    };
    use crate::wallet::keystore::SwapRecord;

    fn mk_rec(hash_byte: u8, status: u8, acc: u32) -> SwapRecord {
        SwapRecord {
            swap_id: [0u8; 32],
            secret: [0u8; 32],
            hash160: [hash_byte; 20],
            direction: 2,
            step: 2,
            status,
            tru_atoms: 100_000_000,
            usdc_atomic: 1_000_000,
            timelock: 0,
            created_at: 0,
            beneficiary: String::new(),
            account_index: acc,
        }
    }

    #[test]
    fn test_normalize_hex_hash_handles_spaces_and_uppercase_prefix() {
        assert_eq!(normalize_hex_hash("  0XAbCd  "), "abcd");
        assert_eq!(normalize_hex_hash("0x1234"), "1234");
    }

    #[test]
    fn test_resolve_lock_account_index_enforces_settled_check_with_explicit_acc() {
        let recs = vec![mk_rec(0xaa, 1, 2), mk_rec(0xbb, 0, 3)];
        let err = resolve_lock_account_index(&recs, &"aa".repeat(20), Some(99), 0);
        assert!(err.is_err(), "Settled swap must be rejected even when account_index is passed");
        assert_eq!(
            resolve_lock_account_index(&recs, &"bb".repeat(20), Some(5), 0).unwrap(),
            5
        );
        assert_eq!(
            resolve_lock_account_index(&recs, &"bb".repeat(20), None, 0).unwrap(),
            3
        );
    }

    #[test]
    fn test_resolve_counterchain_timelock_enforces_asymmetric_delta() {
        let now = 1_750_000_000u32;
        assert!(resolve_counterchain_timelock(None, None, now, "BaseHTLC").is_err());
        assert!(resolve_counterchain_timelock(None, Some(now + 7200), now, "BaseHTLC").is_err());

        let safe = resolve_counterchain_timelock(None, Some(now + 14400), now, "BaseHTLC").unwrap();
        assert_eq!(safe, now + 7200);

        let too_late = resolve_counterchain_timelock(Some(now + 10000), Some(now + 14400), now, "Solana HTLC");
        assert!(too_late.is_err());

        let valid_manual = resolve_counterchain_timelock(Some(now + 7200), Some(now + 14400), now, "Solana HTLC");
        assert_eq!(valid_manual.unwrap(), now + 7200);
    }

    #[test]
    fn test_parse_secret_hex_opt_and_resolve_vault_tru_account_fail_closed() {
        assert_eq!(parse_secret_hex_opt(None).unwrap(), None);
        assert_eq!(parse_secret_hex_opt(Some("   ")).unwrap(), None);
        assert!(parse_secret_hex_opt(Some("0xdeadbeef")).is_err());
        assert!(parse_secret_hex_opt(Some("zzzz")).is_err());
        assert_eq!(parse_secret_hex_opt(Some(&format!(" 0X{} ", "ab".repeat(32)))).unwrap(), Some([0xabu8; 32]));

        let temp_dir = std::env::temp_dir().join(format!("test_acc_res_{}", rand::random::<u64>()));
        let mut vault = crate::wallet::keystore::EncryptedVault::open(&temp_dir).unwrap();
        let (idx, target, active) = resolve_vault_tru_account(&mut vault, Some(0)).unwrap();
        assert_eq!(idx, 0);
        assert!(!target.is_empty());
        assert_eq!(target, active);
        assert!(resolve_vault_tru_account(&mut vault, Some(999)).is_err());
        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
