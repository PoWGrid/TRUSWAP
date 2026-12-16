use super::super::types::{boxed_relay_err, RelayResult, RelayServerContext};
use crate::relay::protocol::{RelayOrder, RelayOrderSide, TakeOrderPayload};
use crate::relay::state::ORDER_RESERVATION_TTL_SECS;

pub async fn verify_taker_balance(
    ctx: &RelayServerContext,
    order: &RelayOrder,
    payload: &TakeOrderPayload,
    taker_tru_address: &str,
) -> RelayResult<()> {
    let is_order_solana = order.chain.eq_ignore_ascii_case("solana");
    let norm_base = super::verify_sig::normalize_base_addr(&payload.taker_base_address);

    match order.side {
        RelayOrderSide::BuyTru => {
            let amount_atoms = crate::core::units::tru_to_atoms(order.amount_tru).unwrap_or(0);
            if amount_atoms == 0 {
                return Err(boxed_relay_err(
                    "INVALID_ORDER_AMOUNT",
                    "Order TRU amount must be greater than 0",
                ));
            }
            let taker_allocated = ctx.orderbook.get_taker_allocated_tru_excluding(taker_tru_address, &order.order_id, ORDER_RESERVATION_TTL_SECS).await;
            let maker_allocated = ctx.orderbook.get_maker_allocated_tru_atoms(taker_tru_address).await;
            let allocated_atoms = taker_allocated.saturating_add(maker_allocated);
            // Note: `utxo_guard.verify_tru_balance` already adds `HTLC_TOTAL_FEE_BUFFER_ATOMS` internally.
            let base_needed_atoms = allocated_atoms.saturating_add(amount_atoms);
            let total_needed_atoms = base_needed_atoms
                .saturating_add(crate::relay::utxo_guard::HTLC_TOTAL_FEE_BUFFER_ATOMS);

            if let Err(e) = ctx.utxo_guard.verify_tru_balance(taker_tru_address, base_needed_atoms).await {
                return Err(boxed_relay_err(
                    "TAKER_INSUFFICIENT_TRU_BALANCE",
                    format!(
                        "Taker does not have sufficient confirmed TRU balance to fulfill order (allocated in-flight: {:.8} TRU, total needed: {:.8} TRU): {}",
                        crate::core::units::atoms_to_tru(allocated_atoms),
                        crate::core::units::atoms_to_tru(total_needed_atoms),
                        e
                    ),
                ));
            }

            if !is_order_solana {
                let min_claim_gas_wei = ctx.base_watcher.get_claim_gas_threshold().await;
                match ctx.base_watcher.get_eth_balance(&norm_base).await {
                    Ok(wei) => {
                        if wei < min_claim_gas_wei {
                            return Err(boxed_relay_err(
                                "TAKER_INSUFFICIENT_ETH_GAS",
                                format!(
                                    "Taker ETH balance ({:.6} ETH) is below dynamic gas requirement ({:.6} ETH to claim USDC on Base after swap)",
                                    crate::core::units::wei_to_eth(wei),
                                    crate::core::units::wei_to_eth(min_claim_gas_wei)
                                ),
                            ));
                        }
                    }
                    Err(e) => {
                        return Err(boxed_relay_err(
                            "TAKER_BASE_VERIFY_FAILED",
                            format!("Failed to verify Taker ETH gas balance: {}", e),
                        ));
                    }
                }
            } else {
                let sol_taker = match payload.taker_solana_address.as_deref() {
                    Some(s) if !s.trim().is_empty() => s.trim(),
                    _ => {
                        return Err(boxed_relay_err(
                            "MISSING_SOLANA_ADDRESS",
                            "taker_solana_address is required for Solana swaps",
                        ));
                    }
                };
                let mut sol_res = ctx.solana_watcher.get_balances_with_ata_status(sol_taker).await;
                if let Ok((lamports, _, has_ata)) = sol_res {
                    let min_claim = if has_ata {
                        crate::relay::solana_watcher::MIN_SOL_CLAIM_LAMPORTS
                    } else {
                        crate::relay::solana_watcher::MIN_SOL_CLAIM_NEW_ATA_LAMPORTS
                    };
                    if lamports < min_claim {
                        ctx.solana_watcher.invalidate_balance_cache(sol_taker).await;
                        sol_res = ctx.solana_watcher.get_balances_with_ata_status(sol_taker).await;
                    }
                }
                match sol_res {
                    Ok((lamports, _, has_ata)) => {
                        let min_claim = if has_ata {
                            crate::relay::solana_watcher::MIN_SOL_CLAIM_LAMPORTS
                        } else {
                            crate::relay::solana_watcher::MIN_SOL_CLAIM_NEW_ATA_LAMPORTS
                        };
                        if lamports < min_claim {
                            return Err(boxed_relay_err(
                                "TAKER_INSUFFICIENT_SOL_GAS",
                                format!(
                                    "Taker SOL balance ({:.6} SOL) is below minimum requirement ({:.6} SOL to claim on Solana after swap)",
                                    crate::core::units::lamports_to_sol(lamports),
                                    crate::core::units::lamports_to_sol(min_claim)
                                ),
                            ));
                        }
                    }
                    Err(e) => {
                        return Err(boxed_relay_err(
                            "TAKER_SOLANA_VERIFY_FAILED",
                            format!("Failed to verify Taker Solana SOL gas balance: {}", e),
                        ));
                    }
                }
            }
        }
        RelayOrderSide::SellTru => {
            if !is_order_solana {
                let order_atomic = crate::core::units::usdc_to_atomic(order.amount_usdc).unwrap_or(0);
                if order_atomic == 0 {
                    return Err(boxed_relay_err(
                        "INVALID_ORDER_AMOUNT",
                        "Order USDC amount must be greater than 0",
                    ));
                }
                let taker_allocated = ctx.orderbook.get_taker_allocated_usdc_atomic_excluding(&norm_base, &order.order_id, ORDER_RESERVATION_TTL_SECS).await;
                let maker_allocated = ctx.orderbook.get_maker_allocated_base_usdc_atomic(&norm_base).await;
                let allocated_atomic = taker_allocated.saturating_add(maker_allocated);
                let total_needed_atomic = allocated_atomic.saturating_add(order_atomic);
                let mut base_res = ctx.base_watcher.get_balances_batch(&norm_base).await;
                if let Ok((wei, usdc, min_gas_wei)) = base_res {
                    let lock_gas_wei = min_gas_wei.max(ctx.base_watcher.min_eth_gas_wei);
                    let usdc_atomic = crate::core::units::usdc_to_atomic(usdc).unwrap_or(0);
                    if wei < lock_gas_wei || usdc_atomic < total_needed_atomic {
                        ctx.base_watcher.invalidate_balance_cache(&norm_base).await;
                        base_res = ctx.base_watcher.get_balances_batch(&norm_base).await;
                    }
                }
                match base_res {
                    Ok((wei, usdc, min_gas_wei)) => {
                        let lock_gas_wei = min_gas_wei.max(ctx.base_watcher.min_eth_gas_wei);
                        if wei < lock_gas_wei {
                            return Err(boxed_relay_err(
                                "TAKER_INSUFFICIENT_ETH_GAS",
                                format!(
                                    "Taker ETH balance ({:.6} ETH) is below dynamic network gas requirement ({:.6} ETH to execute BaseHTLC swap)",
                                    crate::core::units::wei_to_eth(wei),
                                    crate::core::units::wei_to_eth(lock_gas_wei)
                                ),
                            ));
                        }

                        let usdc_atomic = crate::core::units::usdc_to_atomic(usdc).unwrap_or(0);
                        if usdc_atomic < total_needed_atomic {
                            let max_avail_atomic = usdc_atomic.saturating_sub(allocated_atomic);
                            return Err(boxed_relay_err(
                                "TAKER_INSUFFICIENT_USDC_BALANCE",
                                format!(
                                    "Taker balance is {:.2} USDC, but {:.2} USDC is already allocated in active in-flight swap(s). Maximum available for new take is {:.2} USDC",
                                    crate::core::units::atomic_to_usdc(usdc_atomic),
                                    crate::core::units::atomic_to_usdc(allocated_atomic),
                                    crate::core::units::atomic_to_usdc(max_avail_atomic)
                                ),
                            ));
                        }
                    }
                    Err(e) => {
                        return Err(boxed_relay_err(
                            "TAKER_BASE_VERIFY_FAILED",
                            format!("Failed to verify Taker Base balances (USDC/ETH): {}", e),
                        ));
                    }
                }
            } else {
                let sol_taker = match payload.taker_solana_address.as_deref() {
                    Some(s) if !s.trim().is_empty() => s.trim(),
                    _ => {
                        return Err(boxed_relay_err(
                            "MISSING_SOLANA_ADDRESS",
                            "taker_solana_address is required for Solana swaps",
                        ));
                    }
                };
                let order_atomic = crate::core::units::usdc_to_atomic(order.amount_usdc).unwrap_or(0);
                if order_atomic == 0 {
                    return Err(boxed_relay_err(
                        "INVALID_ORDER_AMOUNT",
                        "Order USDC amount must be greater than 0",
                    ));
                }
                let taker_allocated = ctx.orderbook.get_taker_allocated_solana_usdc_atomic_excluding(sol_taker, &order.order_id, ORDER_RESERVATION_TTL_SECS).await;
                let maker_allocated = ctx.orderbook.get_maker_allocated_solana_usdc_atomic(sol_taker).await;
                let allocated_atomic = taker_allocated.saturating_add(maker_allocated);
                let total_needed_atomic = allocated_atomic.saturating_add(order_atomic);
                let mut sol_res = ctx.solana_watcher.get_balances_batch(sol_taker).await;
                if let Ok((lamports, usdc)) = sol_res {
                    let usdc_atomic = crate::core::units::usdc_to_atomic(usdc).unwrap_or(0);
                    if lamports < crate::relay::solana_watcher::DEFAULT_MIN_SOL_LAMPORTS || usdc_atomic < total_needed_atomic {
                        ctx.solana_watcher.invalidate_balance_cache(sol_taker).await;
                        sol_res = ctx.solana_watcher.get_balances_batch(sol_taker).await;
                    }
                }
                match sol_res {
                    Ok((lamports, usdc)) => {
                        if lamports < crate::relay::solana_watcher::DEFAULT_MIN_SOL_LAMPORTS {
                            return Err(boxed_relay_err(
                                "TAKER_INSUFFICIENT_SOL_GAS",
                                format!(
                                    "Taker SOL balance ({:.4} SOL) is below minimum requirement (0.0055 SOL to lock HTLC on Solana)",
                                    crate::core::units::lamports_to_sol(lamports)
                                ),
                            ));
                        }

                        let usdc_atomic = crate::core::units::usdc_to_atomic(usdc).unwrap_or(0);
                        if usdc_atomic < total_needed_atomic {
                            let max_avail_atomic = usdc_atomic.saturating_sub(allocated_atomic);
                            return Err(boxed_relay_err(
                                "TAKER_INSUFFICIENT_USDC_BALANCE",
                                format!(
                                    "Taker balance is {:.2} SPL-USDC, but {:.2} USDC is already allocated in active in-flight swap(s). Maximum available for new take is {:.2} USDC",
                                    crate::core::units::atomic_to_usdc(usdc_atomic),
                                    crate::core::units::atomic_to_usdc(allocated_atomic),
                                    crate::core::units::atomic_to_usdc(max_avail_atomic)
                                ),
                            ));
                        }
                    }
                    Err(e) => {
                        return Err(boxed_relay_err(
                            "TAKER_SOLANA_VERIFY_FAILED",
                            format!("Failed to verify Taker Solana balances (USDC/SOL): {}", e),
                        ));
                    }
                }
            }
        }
    }

    Ok(())
}

