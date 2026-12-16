use tracing::{info, warn};
use crate::chains::solana::SolanaSwapOrder;
use crate::swap::context::SwapContext;
use crate::swap::tru::claim::TruClaim;
use crate::swap::tru::lock::TruLock;
use super::claim::claim_usdc_on_solana;

pub(crate) fn verify_sol_ownership(
    target_addr: &str,
    record_sol_addr: &str,
    all_vault_sol_addrs: &[(u32, String)],
) -> Result<Option<u32>, ()> {
    let target = target_addr.trim();
    if target.is_empty() {
        return Err(());
    }
    if !record_sol_addr.is_empty() && target == record_sol_addr {
        return Ok(None);
    }
    if let Some(&(matched_idx, _)) = all_vault_sol_addrs.iter().find(|(_, addr)| addr == target) {
        return Ok(Some(matched_idx));
    }
    Err(())
}

/// Handles detected Solana SPL-USDC lock event.
pub async fn handle_swap_detected(ctx: &SwapContext, order: &SolanaSwapOrder) {
    let canonical_mint = if let Some(watcher) = ctx.solana_watcher.read().await.as_ref() {
        watcher.usdc_mint().to_string()
    } else {
        warn!("[SOLANA-SELLER] Solana watcher not initialized, ignoring detected swap {}", order.swap_id);
        return;
    };
    if order.token != canonical_mint {
        warn!(
            "[SOLANA-SELLER] Ignored Solana swap {}: token {} does not match configured USDC ({})",
            order.swap_id, order.token, canonical_mint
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

    let scanner_opt = ctx.block_scanner.read().await.clone();
    let pre_tru_swaps = if let Some(ref scanner) = scanner_opt {
        Some(scanner.get_all_swaps().await)
    } else {
        None
    };

    let mut vault_lock = ctx.vault.lock().await;
    let own_sol_addr = vault_lock.get_solana_address().unwrap_or_default();
    let own_tru_pks = crate::swap::tru::TruValidator::collect_vault_tru_pubkeys(&mut vault_lock);
    let mut records = vault_lock.load_records().unwrap_or_default();
    let mut modified = false;
    let mut verified_for_record = false;
    let mut auto_lock_args = None;
    let mut auto_claim_args = None;
    let mut immediate_claim_args = None;
    let mut pending_tui_logs: Vec<String> = Vec::new();

    let all_vault_sol_addrs: Vec<(u32, String)> = {
        let mut addrs = Vec::new();
        if let Ok(accounts) = vault_lock.get_accounts() {
            for a in accounts {
                if !a.solana_address.is_empty() {
                    addrs.push((a.index, a.solana_address));
                }
            }
        }
        if addrs.is_empty() && !own_sol_addr.is_empty() {
            addrs.push((0, own_sol_addr.clone()));
        }
        addrs
    };

    for r in &mut records {
        if r.hash160 == order.hash160 && r.status == 0 {
            // P0-5: Never promote unmatched resting Seller limit orders (step < 2) on unsolicited Solana locks.
            if r.direction == 1 && r.step < 2 {
                warn!(
                    "[SECURITY DEFENSE] Ignoring unsolicited Solana swap {} for unmatched Seller resting order 0x{} (step={})",
                    order.swap_id, &hash_hex[..8], r.step
                );
                continue;
            }
            let record_sol_addr = all_vault_sol_addrs
                .iter()
                .find(|(idx, _)| *idx == r.account_index)
                .map(|(_, addr)| addr.clone())
                .unwrap_or_else(|| own_sol_addr.clone());

            let order_swap_id_bytes = hex::decode(order.swap_id.strip_prefix("0x").unwrap_or(&order.swap_id))
                .ok()
                .and_then(|b| <[u8; 32]>::try_from(b.as_slice()).ok());

            let mut matched_account_idx = None;
            if r.direction == 1 {
                let order_usdc_atomic = if order.amount_atomic > 0 {
                    order.amount_atomic
                } else {
                    crate::core::units::usdc_to_atomic(order.amount_usdc).unwrap_or(0)
                };
                if r.usdc_atomic == 0 || order_usdc_atomic < r.usdc_atomic {
                    let expected_usdc = crate::core::units::atomic_to_usdc(r.usdc_atomic);
                    let got_usdc = crate::core::units::atomic_to_usdc(order_usdc_atomic);
                    warn!(
                        "[SOLANA-SELLER] Solana swap {} underfunded: got {:.6} USDC, expected {:.6} USDC",
                        order.swap_id, got_usdc, expected_usdc
                    );
                    continue;
                }

                match verify_sol_ownership(&order.receiver, &record_sol_addr, &all_vault_sol_addrs) {
                    Ok(matched_idx) => {
                        matched_account_idx = matched_idx;
                    }
                    Err(()) => {
                        warn!(
                            "[SECURITY DEFENSE] Beneficiary mismatch on Solana swap {}: expected our address {}, got receiver {}. Potential spoofing! Ignoring.",
                            order.swap_id, record_sol_addr, order.receiver
                        );
                        continue;
                    }
                }
            }

            if r.direction == 2 {
                match verify_sol_ownership(&order.sender, &record_sol_addr, &all_vault_sol_addrs) {
                    Ok(matched_idx) => {
                        matched_account_idx = matched_idx;
                    }
                    Err(()) => {
                        warn!(
                            "[SECURITY DEFENSE] Sender mismatch on Solana swap {}: expected our address {}, got sender {}. Ignoring foreign lock.",
                            order.swap_id, record_sol_addr, order.sender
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
                        "[SOLANA-SELLER] Ignoring mismatched Solana swap {} for already pinned/locked record 0x{}",
                        order.swap_id, &hash_hex[..8]
                    );
                    continue;
                }
            }

            if r.step < 3 {
                if r.direction == 1 {
                    let now_sec = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs() as u32;
                    let order_tl_u32 = order.timelock.min(u32::MAX as u64) as u32;
                    let tru_timelock = match crate::core::script::calculate_asymmetric_timelock(order_tl_u32, now_sec) {
                        Ok(tl) => tl,
                        Err(e) => {
                            warn!(
                                "[SECURITY DEFENSE] Asymmetric timelock violation on Solana swap {}: {}. Refusing to lock TRU or mutate vault!",
                                order.swap_id, e
                            );
                            pending_tui_logs.push(format!("[SECURITY DEFENSE] Refusing to lock TRU (timelock violation): {}", e));
                            continue;
                        }
                    };
                    if !already_detected {
                        info!(
                            "✓ [SECURITY DEFENSE] Solana USDC lock verified (TL: {}). Setting asymmetric TRU timelock: {} (Delta: {}s / {:.1}m)",
                            order.timelock, tru_timelock,
                            order_tl_u32.saturating_sub(tru_timelock),
                            order_tl_u32.saturating_sub(tru_timelock) as f64 / 60.0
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
                        && order_tl_u32.saturating_sub(r.timelock)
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
                        pending_tui_logs.push(format!("Counterparty deposited {:.2} USDC in SolanaHTLC (SwapId: 0x{}..., Hash160: 0x{}...)", order.amount_usdc, &order.swap_id.trim_start_matches("0x")[..order.swap_id.trim_start_matches("0x").len().min(8)], &hex::encode(r.hash160)[..8]));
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
                    if (r.beneficiary.is_empty() || r.beneficiary == "chain:solana") && !order.receiver.is_empty() {
                        r.beneficiary = order.receiver.clone();
                        modified = true;
                    }
                    if order.timelock > 0 {
                        let order_tl = order.timelock.min(u32::MAX as u64) as u32;
                        if r.timelock != order_tl {
                            r.timelock = order_tl;
                            modified = true;
                        }
                    }
                    let next_step = crate::swap::tru::lock::step_after_detected(r.direction, r.step);
                    if next_step != r.step {
                        r.step = next_step;
                        modified = true;
                    }
                    pending_tui_logs.push(format!("Counterparty deposited {:.2} USDC in SolanaHTLC (SwapId: 0x{}..., Hash160: 0x{}...)", order.amount_usdc, &order.swap_id.trim_start_matches("0x")[..order.swap_id.trim_start_matches("0x").len().min(8)], &hex::encode(r.hash160)[..8]));
                    verified_for_record = true;
                    auto_claim_args = Some((r.hash160, r.secret));
                }
            } else if r.step == 3 && r.direction == 1 && r.secret != [0u8; 32] {
                let now_sec = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs();
                let min_buffer = crate::core::script::MIN_COUNTERCHAIN_CLAIM_BUFFER_SECS as u64;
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
                        "[SECURITY DEFENSE] Refusing to auto-claim SolanaHTLC swap 0x{}: timelock {} expires in <= {}s (now={})",
                        &order.swap_id[..8.min(order.swap_id.len())],
                        order.timelock,
                        order.timelock.saturating_sub(now_sec),
                        now_sec
                    );
                    pending_tui_logs.push("[SECURITY DEFENSE] Refusing to auto-claim SolanaHTLC: timelock has < 30m safety buffer".to_string());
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
                    pending_tui_logs.push(format!("Buyer deposited {:.2} USDC in SolanaHTLC (SwapId: 0x{}...)! Claiming USDC on Solana immediately...", order.amount_usdc, &order.swap_id.trim_start_matches("0x")[..order.swap_id.trim_start_matches("0x").len().min(8)]));
                    immediate_claim_args = Some((order.swap_id.clone(), r.secret, r.hash160));
                }
            } else if r.direction == 2 {
                verified_for_record = true;
            }
        }
    }

    if modified {
        let _ = vault_lock.save_records(&records);
    }
    drop(vault_lock);

    for msg in pending_tui_logs {
        ctx.tui.log(msg).await;
    }

    if verified_for_record {
        ctx.orderbook.record_confirmed_base_swap_id(&hash_hex, &order.swap_id).await;
        if let Some(ref sig) = order.tx_signature {
            ctx.orderbook.record_base_lock_tx(&hash_hex, sig).await;
            ctx.orderbook.record_base_lock_tx(&order.swap_id, sig).await;
        } else if ctx.orderbook.get_base_lock_tx(&hash_hex).await.is_none()
            && ctx.orderbook.get_base_lock_tx(&order.swap_id).await.is_none()
        {
            let clean_id = order.swap_id.strip_prefix("0x").unwrap_or(&order.swap_id);
            if let Ok(b) = hex::decode(clean_id) {
                if b.len() == 32 {
                    let mut sol_id = [0u8; 32];
                    sol_id.copy_from_slice(&b);
                    let watcher_opt = ctx.solana_watcher.read().await.clone();
                    if let Some(watcher) = watcher_opt {
                        let ob = ctx.orderbook.clone();
                        let h_hex = hash_hex.clone();
                        let s_id = order.swap_id.clone();
                        tokio::spawn(async move {
                            if let Some(sig) = watcher.resolve_swap_init_signature(sol_id).await {
                                ob.record_base_lock_tx(&h_hex, &sig).await;
                                ob.record_base_lock_tx(&s_id, &sig).await;
                            }
                        });
                    }
                }
            }
        }
    }

    if let Some((swap_id_str, secret, hash160)) = immediate_claim_args {
        let mut sol_id = [0u8; 32];
        let clean_id = swap_id_str.strip_prefix("0x").unwrap_or(&swap_id_str);
        if let Ok(b) = hex::decode(clean_id) {
            if b.len() == 32 {
                sol_id.copy_from_slice(&b);
            }
        }
        claim_usdc_on_solana(ctx, hash160, sol_id, secret).await;
    }

    if let Some((amount_tru, hash160, timelock, sol_swap_id, secret)) = auto_lock_args {
        let should_spawn = {
            let mut guards = ctx.active_tru_lock_guards.lock().await;
            guards.insert(hash_hex.clone())
        };
        if should_spawn {
            let ctx_clone = ctx.clone();
            let guard_key = hash_hex.clone();
            tokio::spawn(async move {
                let h_short = &hex::encode(hash160)[..8];
                let mut locked = false;
                for _ in 0..30 {
                    if TruLock::lock_htlc(
                        &ctx_clone.vault,
                        &ctx_clone.block_scanner,
                        &ctx_clone.tru_client,
                        &ctx_clone.orderbook,
                        &ctx_clone.tui,
                        &ctx_clone.tru_lock_mutex,
                        amount_tru,
                        hash160,
                        timelock,
                    ).await.is_some() {
                        locked = true;
                        break;
                    }
                    tokio::time::sleep(tokio::time::Duration::from_millis(500)).await;
                }
                if locked {
                    if secret != [0u8; 32] {
                        let mut sol_id = [0u8; 32];
                        let clean_id = sol_swap_id.strip_prefix("0x").unwrap_or(&sol_swap_id);
                        if let Ok(b) = hex::decode(clean_id) {
                            if b.len() == 32 {
                                sol_id.copy_from_slice(&b);
                            }
                        }
                        claim_usdc_on_solana(&ctx_clone, hash160, sol_id, secret).await;
                    } else {
                        ctx_clone.tui.log(format!(
                            "TRU Locked on chain (0x{}...)! Waiting for Buyer to sweep TRU (revealing secret) to claim Solana USDC...",
                            h_short
                        )).await;
                    }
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
        ).await;
    }
}

#[cfg(test)]
mod tests {
    use super::verify_sol_ownership;

    #[test]
    fn test_verify_sol_ownership_fails_closed_when_empty() {
        assert!(verify_sol_ownership("AttackerSol11111111111111111111111111111111", "", &[]).is_err());
        assert!(verify_sol_ownership("", "OurSol111111111111111111111111111111111111", &[(0, "OurSol111111111111111111111111111111111111".into())]).is_err());
        assert_eq!(verify_sol_ownership("OurSol1", "OurSol1", &[]), Ok(None));
        assert_eq!(verify_sol_ownership("OurSol2", "", &[(1, "OurSol2".into())]), Ok(Some(1)));
    }
}

