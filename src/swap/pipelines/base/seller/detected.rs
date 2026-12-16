use tracing::{info, warn};

use crate::chains::evm::BaseSwapOrder;
use crate::swap::context::SwapContext;
use crate::swap::tru::claim::TruClaim;
use crate::swap::tru::lock::TruLock;
use super::claim::claim_usdc_on_base;

pub(crate) fn verify_base_ownership(
    target_addr: &str,
    record_base_addr: &str,
    all_vault_base_addrs: &[(u32, String)],
) -> Result<Option<u32>, ()> {
    let target = target_addr.trim().to_lowercase();
    if target.is_empty() {
        return Err(());
    }
    if !record_base_addr.is_empty() && target == record_base_addr {
        return Ok(None);
    }
    if let Some(&(matched_idx, _)) = all_vault_base_addrs.iter().find(|(_, addr)| addr == &target) {
        return Ok(Some(matched_idx));
    }
    Err(())
}

/// Handles detected Base USDC lock event emitted by BaseHTLC contract.
pub async fn handle_swap_detected(ctx: &SwapContext, order: &BaseSwapOrder) {
    let canonical_usdc = if let Some(signer) = ctx.evm_signer.read().await.as_ref() {
        signer.usdc_contract().to_lowercase()
    } else {
        warn!("[BASE-SELLER] EVM signer not initialized, ignoring detected swap {}", order.swap_id);
        return;
    };
    if order.token.to_lowercase() != canonical_usdc {
        warn!(
            "[BASE-SELLER] Ignored Base swap {}: token {} does not match configured USDC ({})",
            order.swap_id, order.token, canonical_usdc
        );
        return;
    }

    let hash_hex = hex::encode(order.hash160);
    let confirmed_counterchain_sid = ctx.orderbook.get_confirmed_base_swap_id(&hash_hex).await;
    let tru_lock_in_flight = ctx.active_tru_lock_guards.lock().await.contains(&hash_hex);
    let already_detected = confirmed_counterchain_sid
        .as_deref()
        .map(|s| s.eq_ignore_ascii_case(&order.swap_id))
        .unwrap_or(false);

    // Fetch signer address and pre-snapshot TRU swaps BEFORE locking `ctx.vault`
    // (enforces strict lock hierarchy: never hold `ctx.vault` across `evm_signer`, `block_scanner`, or `tui`).
    let own_base_addr = ctx
        .evm_signer
        .read()
        .await
        .clone()
        .map(|signer| signer.address().to_lowercase())
        .unwrap_or_default();
    let scanner_opt = ctx.block_scanner.read().await.clone();
    let pre_tru_swaps = if let Some(ref scanner) = scanner_opt {
        Some(scanner.get_all_swaps().await)
    } else {
        None
    };

    let mut vault_lock = ctx.vault.lock().await;
    let own_tru_pks = crate::swap::tru::TruValidator::collect_vault_tru_pubkeys(&mut vault_lock);
    let mut records = vault_lock.load_records().unwrap_or_default();
    let mut modified = false;
    let mut verified_for_record = false;
    let mut auto_lock_args = None;
    let mut auto_claim_args = None;
    let mut immediate_claim_args = None;
    let mut pending_tui_logs: Vec<String> = Vec::new();

    let all_vault_base_addrs: Vec<(u32, String)> = {
        let mut addrs = Vec::new();
        if let Ok(accounts) = vault_lock.get_accounts() {
            for a in accounts {
                if !a.base_address.is_empty() {
                    addrs.push((a.index, a.base_address.to_lowercase()));
                }
            }
        }
        if addrs.is_empty() && !own_base_addr.is_empty() {
            addrs.push((0, own_base_addr.clone()));
        }
        addrs
    };

    for r in &mut records {
        if r.hash160 == order.hash160 && r.status == 0 {
            // P0-5: Never promote unmatched resting Seller limit orders (step < 2) on unsolicited Base locks.
            if r.direction == 1 && r.step < 2 {
                warn!(
                    "[SECURITY DEFENSE] Ignoring unsolicited Base swap {} for unmatched Seller resting order 0x{} (step={})",
                    order.swap_id, &hash_hex[..8], r.step
                );
                continue;
            }
            let order_swap_id_bytes = hex::decode(order.swap_id.strip_prefix("0x").unwrap_or(&order.swap_id))
                .ok()
                .and_then(|b| <[u8; 32]>::try_from(b.as_slice()).ok());

            let record_base_addr = all_vault_base_addrs
                .iter()
                .find(|(idx, _)| *idx == r.account_index)
                .map(|(_, addr)| addr.clone())
                .unwrap_or_else(|| own_base_addr.clone());

            let mut matched_account_idx = None;
            if r.direction == 1 {
                let order_usdc_atomic = crate::core::units::usdc_to_atomic(order.amount_usdc).unwrap_or(0);
                if r.usdc_atomic == 0 || order_usdc_atomic < r.usdc_atomic {
                    let expected_usdc = crate::core::units::atomic_to_usdc(r.usdc_atomic);
                    warn!(
                        "[BASE-SELLER] Base swap {} underfunded: got {:.6} USDC ({} atomic), expected {:.6} USDC ({} atomic)",
                        order.swap_id, order.amount_usdc, order_usdc_atomic, expected_usdc, r.usdc_atomic
                    );
                    continue;
                }

                match verify_base_ownership(&order.beneficiary, &record_base_addr, &all_vault_base_addrs) {
                    Ok(matched_idx) => {
                        matched_account_idx = matched_idx;
                    }
                    Err(()) => {
                        warn!(
                            "[SECURITY DEFENSE] Beneficiary mismatch on Base swap {}: expected our address {}, got beneficiary {}. Potential beneficiary spoofing attack detected! Ignoring swap.",
                            order.swap_id,
                            record_base_addr,
                            order.beneficiary
                        );
                        continue;
                    }
                }
            }

            if r.direction == 2 {
                match verify_base_ownership(&order.sender, &record_base_addr, &all_vault_base_addrs) {
                    Ok(matched_idx) => {
                        matched_account_idx = matched_idx;
                    }
                    Err(()) => {
                        warn!(
                            "[SECURITY DEFENSE] Sender mismatch on Base swap {}: expected our address {}, got sender {}. Ignoring foreign lock.",
                            order.swap_id,
                            record_base_addr,
                            order.sender
                        );
                        continue;
                    }
                }
            }

            // Security [C-2]/[P0-1]: refuse to overwrite an already-confirmed or in-flight counter-chain swap_id
            // (including at step == 2 while TRU lock is broadcasting, blocking dual-lock swap_id shadowing).
            if let Some(order_sid) = order_swap_id_bytes {
                if crate::swap::tru::lock::should_reject_mismatched_counterchain_swap_id(
                    r.step,
                    r.direction,
                    &r.secret,
                    &r.swap_id,
                    &order_sid,
                    confirmed_counterchain_sid.is_some() || tru_lock_in_flight,
                ) {
                    warn!(
                        "[BASE-SELLER] Ignoring mismatched Base swap {} for already pinned/locked record 0x{}",
                        order.swap_id, &hash_hex[..8]
                    );
                    continue;
                }
            }

            if r.step < 3 {
                if r.direction == 1 {
                    let now_sec = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs() as u32;
                    let tru_timelock = match crate::core::script::calculate_asymmetric_timelock(order.timelock, now_sec) {
                        Ok(tl) => tl,
                        Err(e) => {
                            warn!(
                                "[SECURITY DEFENSE] Asymmetric timelock violation on Base swap {}: {}. Refusing to lock TRU or mutate vault!",
                                order.swap_id, e
                            );
                            pending_tui_logs.push(format!("[SECURITY DEFENSE] Refusing to lock TRU (timelock violation): {}", e));
                            continue;
                        }
                    };
                    if !already_detected {
                        info!(
                            "✓ [SECURITY DEFENSE] Base USDC lock verified (TL: {}). Setting asymmetric TRU timelock: {} (Delta: {}s / {:.1}m)",
                            order.timelock, tru_timelock,
                            order.timelock.saturating_sub(tru_timelock),
                            order.timelock.saturating_sub(tru_timelock) as f64 / 60.0
                        );
                    }
                    if let Some(matched_idx) = matched_account_idx {
                        r.account_index = matched_idx;
                    }
                    if let Some(order_sid) = order_swap_id_bytes {
                        r.swap_id.copy_from_slice(&order_sid);
                    }
                    let next_step = crate::swap::tru::lock::step_after_detected(r.direction, r.step);
                    r.step = next_step;
                    let chosen_tl = if already_detected
                        && r.timelock > now_sec.saturating_add(3600)
                        && order.timelock.saturating_sub(r.timelock)
                            >= crate::core::script::MIN_TIMELOCK_DELTA_SECS
                    {
                        r.timelock
                    } else {
                        r.timelock = tru_timelock;
                        tru_timelock
                    };
                    modified = true;
                    verified_for_record = true;
                    if !already_detected {
                        pending_tui_logs.push(format!("Counterparty deposited {:.2} USDC in BaseHTLC (SwapId: 0x{}..., Hash160: 0x{}...)", order.amount_usdc, &order.swap_id.trim_start_matches("0x")[..order.swap_id.trim_start_matches("0x").len().min(8)], &hex::encode(r.hash160)[..8]));
                    }
                    let amt = crate::core::units::atoms_to_tru(r.tru_atoms);
                    auto_lock_args = Some((amt, r.hash160, chosen_tl, order.swap_id.clone(), r.secret));
                } else if r.direction == 2 {
                    if let Some(matched_idx) = matched_account_idx {
                        r.account_index = matched_idx;
                        modified = true;
                    }
                    if let Some(order_sid) = order_swap_id_bytes {
                        if r.swap_id != order_sid {
                            r.swap_id.copy_from_slice(&order_sid);
                            modified = true;
                        }
                    }
                    if (r.beneficiary.is_empty() || r.beneficiary == "chain:base") && !order.beneficiary.is_empty() {
                        r.beneficiary = order.beneficiary.clone();
                        modified = true;
                    }
                    if order.timelock > 0 && r.timelock != order.timelock {
                        r.timelock = order.timelock;
                        modified = true;
                    }
                    let next_step = crate::swap::tru::lock::step_after_detected(r.direction, r.step);
                    if next_step != r.step {
                        r.step = next_step;
                        modified = true;
                    }
                    pending_tui_logs.push(format!("Counterparty deposited {:.2} USDC in BaseHTLC (SwapId: 0x{}..., Hash160: 0x{}...)", order.amount_usdc, &order.swap_id.trim_start_matches("0x")[..order.swap_id.trim_start_matches("0x").len().min(8)], &hex::encode(r.hash160)[..8]));
                    verified_for_record = true;
                    auto_claim_args = Some((r.hash160, r.secret));
                }
            } else if r.step == 3 && r.direction == 1 && r.secret != [0u8; 32] {
                let now_sec = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs() as u32;
                let min_buffer = crate::core::script::MIN_COUNTERCHAIN_CLAIM_BUFFER_SECS;
                let tru_public = if order.timelock <= now_sec.saturating_add(min_buffer) {
                    pre_tru_swaps.as_deref().is_some_and(|swaps| {
                        swaps.iter().any(|s| {
                            s.hash160_hex.eq_ignore_ascii_case(&hash_hex)
                                && s.is_spent
                                && (s.status == crate::tru_p2p::scanner::SwapStatus::Claimed
                                    || s.secret_hex.is_some())
                                && hex::decode(&s.raw_script)
                                    .ok()
                                    .and_then(|raw| crate::core::script::inspect_canonical_htlc_script(&raw))
                                    .is_some_and(|p| p.hash160 == r.hash160 && own_tru_pks.contains(&p.refund_pubkey))
                        })
                    })
                } else {
                    false
                };
                if order.timelock <= now_sec.saturating_add(min_buffer) && !tru_public {
                    warn!(
                        "[SECURITY DEFENSE] Refusing to auto-claim BaseHTLC swap 0x{}: timelock {} expires in <= {}s (now={})",
                        &order.swap_id[..8.min(order.swap_id.len())],
                        order.timelock,
                        order.timelock.saturating_sub(now_sec),
                        now_sec
                    );
                    pending_tui_logs.push("[SECURITY DEFENSE] Refusing to auto-claim BaseHTLC: timelock has < 30m safety buffer".to_string());
                } else {
                    if let Some(matched_idx) = matched_account_idx {
                        r.account_index = matched_idx;
                        modified = true;
                    }
                    if r.swap_id == [0u8; 32] || confirmed_counterchain_sid.is_none() {
                        if let Some(order_sid) = order_swap_id_bytes {
                            if r.swap_id != order_sid {
                                r.swap_id.copy_from_slice(&order_sid);
                                modified = true;
                            }
                        }
                    }
                    verified_for_record = true;
                    pending_tui_logs.push(format!("Buyer deposited {:.2} USDC in BaseHTLC (SwapId: 0x{}...)! Claiming USDC on Base immediately...", order.amount_usdc, &order.swap_id.trim_start_matches("0x")[..order.swap_id.trim_start_matches("0x").len().min(8)]));
                    immediate_claim_args = Some((order.swap_id.clone(), r.secret, r.hash160));
                }
            } else if r.direction == 2 {
                verified_for_record = true;
            }
        }
    }

    if modified {
        if let Err(e) = vault_lock.save_records(&records) {
            warn!("Failed to update vault records: {}", e);
        }
    }
    drop(vault_lock);

    for msg in pending_tui_logs {
        ctx.tui.log(msg).await;
    }

    if verified_for_record {
        ctx.orderbook.record_confirmed_base_swap_id(&hash_hex, &order.swap_id).await;
        if let Some(ref tx_h) = order.tx_hash {
            ctx.orderbook.record_base_lock_tx(&hash_hex, tx_h).await;
            ctx.orderbook.record_base_lock_tx(&order.swap_id, tx_h).await;
        }
    }

    if let Some((swap_id, secret, hash160)) = immediate_claim_args {
        claim_usdc_on_base(ctx, hash160, swap_id, secret).await;
    }

    if let Some((amt, hash160, tru_tl, base_swap_id, secret)) = auto_lock_args {
        let should_spawn = {
            let mut guards = ctx.active_tru_lock_guards.lock().await;
            guards.insert(hash_hex.clone())
        };
        if should_spawn {
            let ctx_clone = ctx.clone();
            let guard_key = hash_hex.clone();
            tokio::spawn(async move {
                let h_short = &hex::encode(hash160)[..8];
                ctx_clone.tui
                    .log(format!(
                        "[Seller] Locking {:.4} TRU on TRU chain in response to Base USDC lock (0x{}...)...",
                        amt, h_short
                    ))
                    .await;
                let mut locked = false;
                for _ in 0..30 {
                    if let Some(tru_tx) = TruLock::lock_htlc(
                        &ctx_clone.vault,
                        &ctx_clone.block_scanner,
                        &ctx_clone.tru_client,
                        &ctx_clone.orderbook,
                        &ctx_clone.tui,
                        &ctx_clone.tru_lock_mutex,
                        amt,
                        hash160,
                        tru_tl,
                    )
                    .await
                    {
                        ctx_clone.tui
                            .log(format!("[Seller] Locked {:.4} TRU on TRU chain! TXID: {}", amt, tru_tx))
                            .await;
                        locked = true;
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                }
                if locked {
                    if secret != [0u8; 32] {
                        claim_usdc_on_base(&ctx_clone, hash160, base_swap_id, secret).await;
                    } else {
                        ctx_clone.tui.log(format!(
                            "TRU Locked on chain (0x{}...)! Waiting for Buyer to sweep TRU (revealing secret) to claim Base USDC...",
                            h_short
                        )).await;
                    }
                } else {
                    ctx_clone.tui.log(format!(
                        "[Seller] Failed to lock TRU for Base swap 0x{} after 30 retries",
                        h_short
                    )).await;
                }
                ctx_clone.active_tru_lock_guards.lock().await.remove(&guard_key);
            });
        }
    }

    if let Some((hash160, secret)) = auto_claim_args {
        TruClaim::watch_and_sweep(
            ctx.vault.clone(),
            ctx.block_scanner.clone(),
            ctx.tru_client.clone(),
            ctx.orderbook.clone(),
            ctx.tui.clone(),
            ctx.active_sweep_guards.clone(),
            hash160,
            secret,
        )
        .await;
    }
}

#[cfg(test)]
mod tests {
    use super::verify_base_ownership;
    #[test]
    fn test_verify_base_ownership_fails_closed_when_empty() {
        assert!(verify_base_ownership("0x1111111111111111111111111111111111111111", "", &[]).is_err());
        assert!(verify_base_ownership("", "0xaa", &[(0, "0xaa".into())]).is_err());
        assert_eq!(verify_base_ownership("0xAA", "0xaa", &[]), Ok(None));
        assert_eq!(verify_base_ownership("0xBB", "", &[(2, "0xbb".into())]), Ok(Some(2)));
    }
}

