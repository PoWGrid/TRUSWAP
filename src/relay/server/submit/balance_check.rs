use super::super::types::{boxed_relay_err, RelayResult, RelayServerContext};
use crate::relay::protocol::{RelayOrderSide, SignedOrderPayload};
use crate::relay::state::ORDER_RESERVATION_TTL_SECS;
use crate::relay::utxo_guard::HTLC_TOTAL_FEE_BUFFER_ATOMS;

fn norm_base_addr(raw: &str) -> String {
    let t = raw.trim();
    let clean = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")).unwrap_or(t);
    format!("0x{}", clean.to_lowercase())
}

pub async fn validate_maker_balances(
    ctx: &RelayServerContext,
    payload: &SignedOrderPayload,
    is_solana: bool,
) -> RelayResult<()> {
    match payload.side {
        RelayOrderSide::SellTru => {
            let amount_atoms = crate::core::units::tru_to_atoms(payload.amount_tru).unwrap_or(0);
            let clean_tru_addr = crate::relay::crypto::normalize_to_tru_address(&payload.maker_tru_address);
            let maker_allocated_atoms = ctx.orderbook.get_maker_allocated_tru_atoms(&clean_tru_addr).await;
            let taker_allocated_atoms = ctx.orderbook.get_taker_allocated_tru(&clean_tru_addr, ORDER_RESERVATION_TTL_SECS).await;
            let allocated_atoms = maker_allocated_atoms.saturating_add(taker_allocated_atoms);

            let total_required_atoms = allocated_atoms
                .saturating_add(amount_atoms)
                .saturating_add(HTLC_TOTAL_FEE_BUFFER_ATOMS);
            let balance = ctx.utxo_guard.get_spendable_balance(&clean_tru_addr).await;

            if balance < total_required_atoms {
                let max_avail_atoms = balance
                    .saturating_sub(allocated_atoms)
                    .saturating_sub(HTLC_TOTAL_FEE_BUFFER_ATOMS);
                return Err(boxed_relay_err(
                    "INSUFFICIENT_TRU_BALANCE",
                    format!(
                        "Maker balance is {:.8} TRU, but {:.8} TRU is already allocated in active orders/swaps. Maximum new sell order is {:.8} TRU",
                        crate::core::units::atoms_to_tru(balance),
                        crate::core::units::atoms_to_tru(allocated_atoms),
                        crate::core::units::atoms_to_tru(max_avail_atoms)
                    ),
                ));
            }

            if !is_solana {
                let maker_base_norm = norm_base_addr(&payload.maker_base_address);
                match ctx.base_watcher.get_eth_balance(&maker_base_norm).await {
                    Ok(eth_wei) => {
                        let min_claim_gas_wei = ctx.base_watcher.get_claim_gas_threshold().await;
                        if eth_wei < min_claim_gas_wei {
                            return Err(boxed_relay_err(
                                "INSUFFICIENT_ETH_GAS",
                                format!(
                                    "Maker ETH balance ({:.6} ETH) is below dynamic gas requirement ({:.6} ETH to claim USDC on Base after swap)",
                                    crate::core::units::wei_to_eth(eth_wei),
                                    crate::core::units::wei_to_eth(min_claim_gas_wei)
                                ),
                            ));
                        }
                    }
                    Err(e) => {
                        return Err(boxed_relay_err(
                            "RPC_VERIFY_FAILED",
                            format!(
                                "Failed to verify Maker Base ETH gas balance via RPC: {}",
                                e
                            ),
                        ));
                    }
                }
            } else {
                let sol_maker = match payload.maker_solana_address.as_deref().map(|s| s.trim()) {
                    Some(s) if !s.is_empty() => s,
                    _ => {
                        return Err(boxed_relay_err(
                            "MISSING_SOLANA_ADDRESS",
                            "maker_solana_address is required for Solana orders",
                        ));
                    }
                };
                let mut sol_res = ctx.solana_watcher.get_balances_with_ata_status(sol_maker).await;
                if let Ok((lamports, _, has_ata)) = sol_res {
                    let min_claim = if has_ata {
                        crate::relay::solana_watcher::MIN_SOL_CLAIM_LAMPORTS
                    } else {
                        crate::relay::solana_watcher::MIN_SOL_CLAIM_NEW_ATA_LAMPORTS
                    };
                    if lamports < min_claim {
                        ctx.solana_watcher.invalidate_balance_cache(sol_maker).await;
                        if let Ok(fresh) = ctx.solana_watcher.get_balances_with_ata_status(sol_maker).await {
                            sol_res = Ok(fresh);
                        }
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
                                "INSUFFICIENT_SOL_GAS",
                                format!(
                                    "Maker SOL balance ({} lamports) is below minimum threshold ({} lamports) to claim on Solana",
                                    lamports, min_claim
                                ),
                            ));
                        }
                    }
                    Err(e) => {
                        return Err(boxed_relay_err(
                            "RPC_VERIFY_FAILED",
                            format!(
                                "Failed to verify Maker Solana SOL balance via RPC: {}",
                                e
                            ),
                        ));
                    }
                }
            }
        }
        RelayOrderSide::BuyTru => {
            if !is_solana {
                let maker_base_norm = norm_base_addr(&payload.maker_base_address);
                let maker_allocated = ctx
                    .orderbook
                    .get_maker_allocated_base_usdc_atomic(&maker_base_norm)
                    .await;
                let taker_allocated = ctx
                    .orderbook
                    .get_taker_allocated_usdc_atomic(&maker_base_norm, ORDER_RESERVATION_TTL_SECS)
                    .await;
                let allocated_atomic = maker_allocated.saturating_add(taker_allocated);
                let order_atomic = crate::core::units::usdc_to_atomic(payload.amount_usdc).unwrap_or(0);
                let total_needed_atomic = allocated_atomic.saturating_add(order_atomic);

                let mut base_res = ctx.base_watcher.get_balances_batch(&maker_base_norm).await;
                if let Ok((wei, usdc, min_gas_wei)) = base_res {
                    let lock_gas_wei = min_gas_wei.max(ctx.base_watcher.min_eth_gas_wei);
                    let usdc_atomic = crate::core::units::usdc_to_atomic(usdc).unwrap_or(0);
                    if wei < lock_gas_wei || usdc_atomic < total_needed_atomic {
                        ctx.base_watcher.invalidate_balance_cache(&maker_base_norm).await;
                        if let Ok(fresh) = ctx.base_watcher.get_balances_batch(&maker_base_norm).await {
                            base_res = Ok(fresh);
                        }
                    }
                }
                match base_res {
                    Ok((wei, usdc, min_gas_wei)) => {
                        let lock_gas_wei = min_gas_wei.max(ctx.base_watcher.min_eth_gas_wei);
                        if wei < lock_gas_wei {
                            return Err(boxed_relay_err(
                                "INSUFFICIENT_ETH_GAS",
                                format!(
                                    "Maker ETH balance ({:.6} ETH) is below dynamic network gas requirement ({:.6} ETH to execute BaseHTLC swap)",
                                    crate::core::units::wei_to_eth(wei),
                                    crate::core::units::wei_to_eth(lock_gas_wei)
                                ),
                            ));
                        }
                        let usdc_atomic = crate::core::units::usdc_to_atomic(usdc).unwrap_or(0);
                        if usdc_atomic < total_needed_atomic {
                            let allocated_usdc = crate::core::units::atomic_to_usdc(allocated_atomic);
                            let max_avail = (usdc - allocated_usdc).max(0.0);
                            return Err(boxed_relay_err(
                                "INSUFFICIENT_USDC_BALANCE",
                                format!(
                                    "Maker balance is {:.2} USDC, but {:.2} USDC is already allocated in active orders/swaps. Maximum new order size is {:.2} USDC",
                                    usdc, allocated_usdc, max_avail
                                ),
                            ));
                        }
                    }
                    Err(e) => {
                        return Err(boxed_relay_err(
                            "RPC_VERIFY_FAILED",
                            format!(
                                "Failed to verify Maker Base balances (USDC/ETH) via RPC: {}",
                                e
                            ),
                        ));
                    }
                }
            } else {
                let sol_maker = match payload.maker_solana_address.as_deref().map(|s| s.trim()) {
                    Some(s) if !s.is_empty() => s,
                    _ => {
                        return Err(boxed_relay_err(
                            "MISSING_SOLANA_ADDRESS",
                            "maker_solana_address is required for Solana orders",
                        ));
                    }
                };
                let maker_allocated = ctx
                    .orderbook
                    .get_maker_allocated_solana_usdc_atomic(sol_maker)
                    .await;
                let taker_allocated = ctx
                    .orderbook
                    .get_taker_allocated_solana_usdc_atomic(sol_maker, ORDER_RESERVATION_TTL_SECS)
                    .await;
                let allocated_atomic = maker_allocated.saturating_add(taker_allocated);
                let order_atomic = crate::core::units::usdc_to_atomic(payload.amount_usdc).unwrap_or(0);
                let total_needed_atomic = allocated_atomic.saturating_add(order_atomic);

                let mut sol_res = ctx.solana_watcher.get_balances_batch(sol_maker).await;
                if let Ok((lamports, usdc)) = sol_res {
                    let usdc_atomic = crate::core::units::usdc_to_atomic(usdc).unwrap_or(0);
                    if lamports < crate::relay::solana_watcher::DEFAULT_MIN_SOL_LAMPORTS
                        || usdc_atomic < total_needed_atomic
                    {
                        ctx.solana_watcher.invalidate_balance_cache(sol_maker).await;
                        if let Ok(fresh) = ctx.solana_watcher.get_balances_batch(sol_maker).await {
                            sol_res = Ok(fresh);
                        }
                    }
                }
                match sol_res {
                    Ok((lamports, usdc)) => {
                        if lamports < crate::relay::solana_watcher::DEFAULT_MIN_SOL_LAMPORTS {
                            return Err(boxed_relay_err(
                                "INSUFFICIENT_SOL_GAS",
                                format!(
                                    "Maker SOL balance ({:.4} SOL) is below minimum network fee/rent requirement (0.0055 SOL to lock HTLC on Solana)",
                                    lamports as f64 / 1e9
                                ),
                            ));
                        }
                        let usdc_atomic = crate::core::units::usdc_to_atomic(usdc).unwrap_or(0);
                        if usdc_atomic < total_needed_atomic {
                            let allocated_usdc = crate::core::units::atomic_to_usdc(allocated_atomic);
                            let max_avail = (usdc - allocated_usdc).max(0.0);
                            return Err(boxed_relay_err(
                                "INSUFFICIENT_USDC_BALANCE",
                                format!(
                                    "Maker balance is {:.2} SPL-USDC, but {:.2} USDC is already allocated in active orders/swaps. Maximum new order size is {:.2} USDC",
                                    usdc, allocated_usdc, max_avail
                                ),
                            ));
                        }
                    }
                    Err(e) => {
                        return Err(boxed_relay_err(
                            "RPC_VERIFY_FAILED",
                            format!(
                                "Failed to verify Maker Solana balances (USDC/SOL) via RPC: {}",
                                e
                            ),
                        ));
                    }
                }
            }
        }
    }
    Ok(())
}

