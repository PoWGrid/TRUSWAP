use tracing::info;

use crate::swap::context::SwapContext;
use crate::wallet::keystore::SwapRecord;

/// Checks TRU scanner, verified mempool, and orderbook for a real, owned HTLC lock on `hash_hex`.
pub(super) async fn has_tru_htlc_lock(
    ctx: &SwapContext,
    r: &SwapRecord,
    hash_hex: &str,
) -> bool {
    if ctx.orderbook.get_tru_lock_tx(hash_hex).await.is_some() {
        return true;
    }
    let scanner_opt = ctx.block_scanner.read().await.clone();
    if let Some(scanner) = scanner_opt.as_ref() {
        let own_pks = crate::swap::tru::TruValidator::load_all_vault_tru_pubkeys(&ctx.vault).await;
        let min_atoms = r.tru_atoms.max(1);
        let swaps = scanner.get_all_swaps().await;
        let matching_chain = swaps.iter().any(|s| {
            if !s.hash160_hex.eq_ignore_ascii_case(hash_hex) || s.amount_atoms < min_atoms {
                return false;
            }
            let Ok(raw) = hex::decode(s.raw_script.trim()) else {
                return false;
            };
            crate::core::script::inspect_canonical_htlc_script(&raw)
                .map(|p| {
                    p.hash160 == r.hash160
                        && if r.direction == 1 {
                            own_pks.contains(&p.refund_pubkey)
                        } else if r.direction == 2 {
                            own_pks.contains(&p.claim_pubkey)
                        } else {
                            own_pks.contains(&p.refund_pubkey) || own_pks.contains(&p.claim_pubkey)
                        }
                })
                .unwrap_or(false)
        });
        if matching_chain {
            return true;
        }
        let matching_mempool = scanner.get_mempool().await.into_iter().any(|m| {
            if !m.inputs_verified || !m.is_htlc {
                return false;
            }
            if !m
                .htlc_hash160
                .as_deref()
                .map(|h| h.eq_ignore_ascii_case(hash_hex))
                .unwrap_or(false)
            {
                return false;
            }
            m.outputs.iter().any(|o| {
                if !o.is_htlc || o.amount_atoms < min_atoms {
                    return false;
                }
                let Ok(raw) = hex::decode(o.script_pubkey.trim()) else {
                    return false;
                };
                crate::core::script::inspect_canonical_htlc_script(&raw)
                    .map(|p| {
                        p.hash160 == r.hash160
                            && if r.direction == 1 {
                                own_pks.contains(&p.refund_pubkey)
                            } else if r.direction == 2 {
                                own_pks.contains(&p.claim_pubkey)
                            } else {
                                own_pks.contains(&p.refund_pubkey) || own_pks.contains(&p.claim_pubkey)
                            }
                    })
                    .unwrap_or(false)
            })
        });
        if matching_mempool {
            return true;
        }
    }
    false
}

/// Checks local orderbook state for counter-chain (Base/Solana) USDC HTLC lock or claim evidence.
pub(super) async fn has_local_counterchain_hint(ctx: &SwapContext, hash_hex: &str, swap_id_hex: Option<&str>) -> bool {
    ctx.orderbook.get_base_lock_tx(hash_hex).await.is_some()
        || swap_id_hex
            .map(|sid| !sid.is_empty())
            .unwrap_or(false)
            && ctx.orderbook.is_base_swap_claimed(swap_id_hex.unwrap_or_default()).await
}

/// Checks TRU scanner, verified mempool, and orderbook for any active/claimed HTLC commitment on `hash_hex`.
pub(super) async fn has_local_or_tru_commitment(
    ctx: &SwapContext,
    r: &SwapRecord,
    hash_hex: &str,
) -> bool {
    let ob_sid = ctx.orderbook.get_base_swap_id(hash_hex).await;
    has_local_counterchain_hint(ctx, hash_hex, ob_sid.as_deref()).await || has_tru_htlc_lock(ctx, r, hash_hex).await
}

/// Step 3 on-chain commitment must correspond to the local side's lock leg:
/// Buyer (`direction == 2`) commits USDC on counter-chain; Seller (`direction == 1`) commits TRU.
pub(super) fn should_promote_step2_lock(direction: u8, has_counterchain_lock: bool, has_tru_lock: bool) -> bool {
    match direction {
        2 => has_counterchain_lock,
        1 => has_tru_lock,
        _ => has_counterchain_lock || has_tru_lock,
    }
}

/// Resolves a non-zero 32-byte counter-chain `swap_id` from Solana or Base EVM for `r` matching
/// `hash_hex`, expected minimum USDC atomic amount, and our local participant role (blocks 1-wei/decoy poisoning).
pub(super) async fn resolve_counterchain_swap_id(
    ctx: &SwapContext,
    r: &SwapRecord,
    is_solana: bool,
    hash_hex: &str,
) -> Option<[u8; 32]> {
    let min_usdc = r.usdc_atomic.max(1);
    let sid_hex = if is_solana {
        let own_sol = {
            let mut v = ctx.vault.lock().await;
            v.get_account_solana_address(r.account_index).ok()
        };
        let (req_sender, req_receiver) = match r.direction {
            1 => (None, own_sol.as_deref()),
            2 => (own_sol.as_deref(), None),
            _ => (None, None),
        };
        let watcher = ctx.solana_watcher.read().await.clone()?;
        watcher
            .resolve_onchain_swap_id_filtered(hash_hex, min_usdc, req_sender, req_receiver)
            .await?
    } else {
        // P1-3: Rate-limit deep Base eth_getLogs scans per swap (60s cooldown) and scale lookback
        // dynamically from `r.created_at` so the 2s safety loop never freezes or triggers RPC 429 storms.
        let now_sec = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let should_scan_base = {
            use std::collections::HashMap;
            use std::sync::{Mutex as StdMutex, OnceLock};
            static LAST_BASE_RECOVERY_SCAN: OnceLock<StdMutex<HashMap<String, u64>>> = OnceLock::new();
            let map = LAST_BASE_RECOVERY_SCAN.get_or_init(|| StdMutex::new(HashMap::new()));
            if let Ok(mut guard) = map.lock() {
                if guard.get(hash_hex).is_some_and(|&ts| now_sec.saturating_sub(ts) < 60) {
                    false
                } else {
                    if guard.len() > 2048 {
                        guard.retain(|_, ts| now_sec.saturating_sub(*ts) < 600);
                    }
                    guard.insert(hash_hex.to_string(), now_sec);
                    true
                }
            } else {
                true
            }
        };
        if !should_scan_base {
            return None;
        }
        let signer = ctx.get_evm_signer_for_account(r.account_index).await.ok()?;
        let (req_sender, req_bene) = match r.direction {
            1 => (None, Some(signer.address())),
            2 => (Some(signer.address()), None),
            _ => (None, None),
        };
        let lookback = if r.created_at > 0 && now_sec >= r.created_at {
            // Base ~2s block time; add 1h margin, clamp to [43_200, 302_400] (24h..7d)
            (now_sec.saturating_sub(r.created_at).saturating_add(3600) / 2).clamp(43_200, 302_400)
        } else {
            302_400
        };
        signer
            .resolve_onchain_swap_id_filtered(hash_hex, lookback, min_usdc, req_sender, req_bene)
            .await?
    };
    let clean = crate::core::strip_0x_prefix(&sid_hex);
    let b = hex::decode(clean).ok()?;
    if b.len() == 32 && b.iter().any(|&v| v != 0) {
        let mut sid = [0u8; 32];
        sid.copy_from_slice(&b);
        Some(sid)
    } else {
        None
    }
}

pub(super) fn parse_hex_swap_id_opt(hex_opt: Option<&str>) -> Option<[u8; 32]> {
    let clean = crate::core::strip_0x_prefix(hex_opt?);
    let b = hex::decode(clean).ok()?;
    let sid = <[u8; 32]>::try_from(b.as_slice()).ok()?;
    (sid != [0u8; 32]).then_some(sid)
}

pub(super) fn is_placeholder_swap_id(r: &SwapRecord) -> bool {
    if r.swap_id == [0u8; 32] {
        return true;
    }
    if r.secret != [0u8; 32] && r.swap_id == crate::core::keys::sha256(&r.secret) {
        return true;
    }
    if r.direction == 2 && r.secret == [0u8; 32] && (r.step < 3 || r.timelock == 0) {
        return true;
    }
    false
}

pub(super) async fn is_record_order_id_placeholder(
    ctx: &SwapContext,
    r: &SwapRecord,
    hash_hex: &str,
) -> bool {
    if is_placeholder_swap_id(r) {
        return true;
    }
    if ctx.orderbook.has_confirmed_base_swap_id(hash_hex).await {
        return false;
    }
    if let Some(order) = ctx.orderbook.get_order_by_hash(hash_hex).await {
        let oid = crate::core::strip_0x_prefix(&order.id);
        if hex::encode(r.swap_id).eq_ignore_ascii_case(oid) {
            return true;
        }
    }
    false
}

pub(super) async fn persist_resolved_swap_id(ctx: &SwapContext, hash160: [u8; 20], sid: [u8; 32]) {
    if sid == [0u8; 32] {
        return;
    }
    let mut vault = ctx.vault.lock().await;
    if let Ok(mut recs) = vault.load_records() {
        let mut modified = false;
        for vr in &mut recs {
            if vr.hash160 == hash160 && vr.status == 0 && vr.swap_id != sid {
                vr.swap_id = sid;
                modified = true;
            }
        }
        if modified {
            let _ = vault.save_records(&recs);
        }
    }
}

/// Checks counter-chain + TRU state for a timed-out `step == 2` swap and promotes to `step = 3` only if this party's lock leg is on-chain.
pub(super) async fn recover_or_detect_step2_onchain_lock(
    ctx: &SwapContext,
    r: &mut SwapRecord,
    is_solana: bool,
    hash_hex: &str,
) -> bool {
    let resolved_sid = resolve_counterchain_swap_id(ctx, r, is_solana, hash_hex).await;
    let sid_hex_opt = resolved_sid
        .map(hex::encode)
        .or_else(|| {
            (!is_placeholder_swap_id(r)).then(|| hex::encode(r.swap_id))
        });
    let has_counterchain_lock =
        resolved_sid.is_some() || has_local_counterchain_hint(ctx, hash_hex, sid_hex_opt.as_deref()).await;
    let has_tru_lock = if r.direction == 2 {
        false
    } else {
        has_tru_htlc_lock(ctx, r, hash_hex).await
    };

    if !should_promote_step2_lock(r.direction, has_counterchain_lock, has_tru_lock) {
        return false;
    }

    r.step = 3;
    if let Some(sid) = resolved_sid {
        if r.direction == 2 || is_placeholder_swap_id(r) {
            r.swap_id = sid;
        }
    }
    let mut vault = ctx.vault.lock().await;
    if let Ok(mut recs) = vault.load_records() {
        let mut modified = false;
        for vr in &mut recs {
            if vr.hash160 == r.hash160 && vr.status == 0 && vr.step < 3 {
                vr.step = 3;
                if let Some(sid) = resolved_sid {
                    if vr.direction == 2 || is_placeholder_swap_id(vr) {
                        vr.swap_id = sid;
                    }
                }
                modified = true;
            }
        }
        if modified {
            let _ = vault.save_records(&recs);
        }
    }
    info!("[SWEEPER] Recovered step=2 swap 0x{} with on-chain HTLC lock; promoted to step=3.", &hash_hex[..8.min(hash_hex.len())]);
    true
}

/// Checks if TRU HTLC was already claimed on-chain (and recovers any revealed secret into vault).
/// Returns `true` when buyer USDC refund must be skipped because TRU HTLC was already claimed or swap closed.
pub(super) async fn recover_tru_claim_or_secret(
    ctx: &SwapContext,
    r: &mut SwapRecord,
    hash_hex: &str,
) -> bool {
    let mut tru_claimed = false;
    let mut revealed_sec: Option<[u8; 32]> = None;

    if let Some(scanner) = ctx.block_scanner.read().await.clone() {
        let swaps = scanner.get_all_swaps().await;
        let own_pks = crate::swap::tru::TruValidator::load_all_vault_tru_pubkeys(&ctx.vault).await;
        if matches!(
            crate::swap::tru::TruValidator::classify_buyer_spent_htlc(
                &swaps,
                &r.hash160,
                r.tru_atoms,
                &own_pks,
            ),
            Some(true)
        ) {
            tru_claimed = true;
        }
        // Scan ALL matching swaps for a verified preimage secret (a 1-atom decoy with no secret
        // appearing earlier in `swaps` must never hide the real claim secret).
        for s in swaps.iter().filter(|s| s.hash160_hex.eq_ignore_ascii_case(hash_hex)) {
            if let Some(ref sec_hex) = s.secret_hex {
                if let Ok(raw) = hex::decode(crate::core::strip_0x_prefix(sec_hex)) {
                    let zb = zeroize::Zeroizing::new(raw);
                    if zb.len() == 32 && crate::core::keys::hash160(&zb) == r.hash160 {
                        let mut arr = [0u8; 32];
                        arr.copy_from_slice(&zb);
                        revealed_sec = Some(arr);
                        tru_claimed = true;
                        break;
                    }
                }
            }
        }
    }

    if let Some(mut sec) = revealed_sec {
        let sec_hex_z = zeroize::Zeroizing::new(hex::encode(sec));
        ctx.orderbook.register_secret(hash_hex, &sec_hex_z).await;
        if r.secret == [0u8; 32] {
            r.secret = sec;
        }
        let mut vault = ctx.vault.lock().await;
        if let Ok(mut recs) = vault.load_records() {
            let mut modified = false;
            for vr in &mut recs {
                if vr.hash160 == r.hash160 && vr.secret == [0u8; 32] {
                    vr.secret = sec;
                    modified = true;
                }
            }
            if modified {
                let _ = vault.save_records(&recs);
            }
        }
        zeroize::Zeroize::zeroize(&mut sec);
    }

    // Security [C-1]: only skip buyer USDC refund for claimed counter-chain swap_id when we hold
    // a verified counter-chain swap_id (orderbook or non-placeholder record), never raw hash160.
    let counter_sid_hex = ctx.orderbook.get_base_swap_id(hash_hex).await.or_else(|| {
        (!is_placeholder_swap_id(r)).then(|| hex::encode(r.swap_id))
    });
    if let Some(sid_hex) = counter_sid_hex {
        if ctx.orderbook.is_base_swap_claimed(&sid_hex).await {
            return true;
        }
    }
    tru_claimed
}

#[cfg(test)]
mod tests {
    use super::should_promote_step2_lock;

    #[test]
    fn test_should_promote_step2_lock_is_direction_scoped() {
        // Buyer (direction == 2) waiting on Seller's TRU lock MUST NOT be promoted to step=3
        assert!(!should_promote_step2_lock(2, false, true));
        assert!(should_promote_step2_lock(2, true, false));
        assert!(should_promote_step2_lock(2, true, true));

        // Seller (direction == 1) waiting on TRU lock broadcast MUST NOT be promoted solely by Buyer's USDC lock
        assert!(!should_promote_step2_lock(1, true, false));
        assert!(should_promote_step2_lock(1, false, true));
        assert!(should_promote_step2_lock(1, true, true));
    }
}

