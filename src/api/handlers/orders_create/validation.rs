use crate::api::routes::AppState;
use crate::wallet::keystore::SwapRecord;

/// Total TRU atoms (plus per-order fee buffer) already committed to active step-1 sell orders for an account.
pub(crate) fn allocated_tru_sell_atoms(
    records: &[SwapRecord],
    account_index: u32,
    fee_buffer_per_order: u64,
) -> u64 {
    records
        .iter()
        .filter(|r| {
            r.account_index == account_index
                && r.direction == 1
                && r.status == 0
                && (r.step == 1 || r.step == 2)
        })
        .map(|r| r.tru_atoms.saturating_add(fee_buffer_per_order))
        .fold(0u64, u64::saturating_add)
}

/// Total USDC atomic units already committed to active pre-lock buy orders (step 1 or 2) for an account and chain.
pub(crate) fn allocated_usdc_buy_atomic(
    records: &[SwapRecord],
    account_index: u32,
    is_solana: bool,
) -> u64 {
    records
        .iter()
        .filter(|r| {
            r.account_index == account_index
                && r.direction == 2
                && r.status == 0
                && (r.step == 1 || r.step == 2)
                && (if is_solana { r.is_solana() } else { !r.is_solana() })
        })
        .map(|r| r.usdc_atomic)
        .fold(0u64, u64::saturating_add)
}

/// Total Base ETH wei reserved for gas on active Base swaps/orders (steps 1, 2, and 3) for an account.
/// Pre-lock buys (step 1 or 2) reserve full lock gas (`buy_lock_gas_wei`); pre-lock sells (step 1 or 2)
/// and already-locked step-3 swaps (Seller claim gas or Buyer refund gas) reserve `sell_claim_gas_wei`.
pub(crate) fn reserved_base_eth_gas_wei(
    records: &[SwapRecord],
    account_index: u32,
    buy_lock_gas_wei: u128,
    sell_claim_gas_wei: u128,
) -> u128 {
    records
        .iter()
        .filter(|r| {
            r.account_index == account_index
                && r.status == 0
                && (r.step == 1 || r.step == 2 || r.step == 3)
                && !r.is_solana()
        })
        .map(|r| {
            if r.direction == 2 && (r.step == 1 || r.step == 2) {
                buy_lock_gas_wei
            } else {
                sell_claim_gas_wei
            }
        })
        .fold(0u128, u128::saturating_add)
}

/// Returns `(has_prelock_buy, has_claim_or_refund)` for active Base swaps/orders (steps 1, 2, and 3).
pub(crate) fn active_base_gas_needs(records: &[SwapRecord], account_index: u32) -> (bool, bool) {
    let mut need_lock = false;
    let mut need_claim_or_refund = false;
    for r in records {
        if r.account_index == account_index
            && r.status == 0
            && (r.step == 1 || r.step == 2 || r.step == 3)
            && !r.is_solana()
        {
            if r.direction == 2 && (r.step == 1 || r.step == 2) {
                need_lock = true;
            } else {
                need_claim_or_refund = true;
            }
        }
    }
    (need_lock, need_claim_or_refund)
}

/// Total Solana SOL lamports reserved for gas/ATA rent on active Solana swaps/orders (steps 1, 2, and 3).
/// Pre-lock buys (step 1 or 2) reserve full PDA+vault rent (`buy_lock_lamports`); pre-lock sells
/// and already-locked step-3 swaps (Seller claim or Buyer refund) reserve `sell_claim_lamports`.
pub(crate) fn reserved_solana_sol_lamports(
    records: &[SwapRecord],
    account_index: u32,
    buy_lock_lamports: u64,
    sell_claim_lamports: u64,
) -> u64 {
    records
        .iter()
        .filter(|r| {
            r.account_index == account_index
                && r.status == 0
                && (r.step == 1 || r.step == 2 || r.step == 3)
                && r.is_solana()
        })
        .map(|r| {
            if r.direction == 2 && (r.step == 1 || r.step == 2) {
                buy_lock_lamports
            } else {
                sell_claim_lamports
            }
        })
        .fold(0u64, u64::saturating_add)
}

pub async fn validate_sell_balance(
    state: &AppState,
    existing_records: &[SwapRecord],
    tru_atoms: u64,
    is_solana: bool,
    effective_sol_addr: &str,
    account_index: u32,
) -> Result<(), String> {
    let target_tru_addr = {
        let mut vault = state.vault.lock().await;
        match super::super::htlc_lock_common::resolve_vault_tru_account(&mut vault, Some(account_index)) {
            Ok((_, addr, _)) => addr,
            Err(e) => return Err(format!("Unable to resolve vault account {} for balance check: {}", account_index, e)),
        }
    };
    let utxos = state.block_scanner.get_spendable_utxos_for_address(&target_tru_addr).await;
    let verified_h = state.block_scanner.verified_height();
    let spendable: u64 = utxos
        .iter()
        .filter(|u| u.block_height > 0 && verified_h >= u.block_height as u64)
        .map(|u| u.amount_atoms)
        .fold(0u64, u64::saturating_add);

    let required_fee_buffer = 1000u64;
    let allocated_tru_atoms = allocated_tru_sell_atoms(existing_records, account_index, required_fee_buffer);

    let total_required = allocated_tru_atoms
        .saturating_add(tru_atoms)
        .saturating_add(required_fee_buffer);
    if total_required > spendable {
        let have_tru = crate::core::units::atoms_to_tru(spendable);
        let alloc_tru = crate::core::units::atoms_to_tru(allocated_tru_atoms);
        let max_new_atoms = spendable
            .saturating_sub(allocated_tru_atoms)
            .saturating_sub(required_fee_buffer);
        let max_new_tru = crate::core::units::atoms_to_tru(max_new_atoms);
        return Err(format!(
            "Insufficient confirmed TRU balance: total confirmed is {:.8} TRU, but {:.8} TRU is already allocated in active sell orders. Maximum new sell order is {:.8} TRU",
            have_tru, alloc_tru, max_new_tru
        ));
    }

    if !is_solana {
        let signer = state
            .swap_engine
            .get_evm_signer_for_account(account_index)
            .await
            .map_err(|e| format!("Failed to initialize Base signer for account {}: {}", account_index, e))?;
        validate_base_eth_gas_for_order(&signer, existing_records, account_index, false, false).await?;
    } else if !effective_sol_addr.is_empty() {
        validate_seller_solana_claim_sol(state, existing_records, account_index, effective_sol_addr, false).await?;
    }
    Ok(())
}

/// Validates that Base ETH balance covers active reserved order gas plus this order's lock or claim fee.
pub(crate) async fn validate_base_eth_gas_for_order(
    signer: &crate::chains::evm::EvmSigner,
    existing_records: &[SwapRecord],
    account_index: u32,
    is_buy: bool,
    is_taker: bool,
) -> Result<(), String> {
    let (has_reserved_lock, has_reserved_claim_or_refund) =
        active_base_gas_needs(existing_records, account_index);
    let lock_gas_wei = if is_buy || has_reserved_lock {
        signer
            .estimate_create_swap_fee()
            .await
            .map(|(_, wei)| wei)
            .unwrap_or(30_000_000_000_000)
    } else {
        0
    };
    let claim_gas_wei = if !is_buy || has_reserved_claim_or_refund {
        signer
            .estimate_claim_swap_fee()
            .await
            .map(|(_, wei)| wei)
            .unwrap_or(20_000_000_000_000)
    } else {
        0
    };
    let reserved_eth_wei = reserved_base_eth_gas_wei(existing_records, account_index, lock_gas_wei, claim_gas_wei);
    let this_tx_wei = if is_buy { lock_gas_wei } else { claim_gas_wei };
    let total_required_wei = reserved_eth_wei.saturating_add(this_tx_wei);

    let eth_wei = signer.get_eth_balance_wei(None).await.map_err(|e| {
        if is_taker {
            format!("Failed to verify Base ETH gas balance via RPC: {}. Please retry.", e)
        } else {
            format!("Unable to verify Base ETH balance due to RPC error: {}", e)
        }
    })?;

    if eth_wei < total_required_wei {
        let action_desc = if is_buy {
            "to lock USDC on Base"
        } else {
            "to claim USDC on Base after swap"
        };
        let suffix = if is_taker { " to take order" } else { "" };
        if reserved_eth_wei > 0 {
            return Err(format!(
                "Insufficient Base ETH gas{}: have {:.6} ETH ({:.6} ETH reserved for active Base orders, total required {:.6} ETH {})",
                suffix,
                crate::core::units::wei_to_eth(eth_wei),
                crate::core::units::wei_to_eth(reserved_eth_wei),
                crate::core::units::wei_to_eth(total_required_wei),
                action_desc
            ));
        }
        return Err(format!(
            "Insufficient Base ETH gas{}: have {:.6} ETH, estimated required is {:.6} ETH (dynamic gas fee {})",
            suffix,
            crate::core::units::wei_to_eth(eth_wei),
            crate::core::units::wei_to_eth(this_tx_wei),
            action_desc
        ));
    }
    Ok(())
}

/// Validates that a TRU buyer has enough Solana SOL above reserved pre-lock order gas to lock a Solana HTLC.
pub(crate) async fn validate_solana_buyer_lock_sol(
    state: &AppState,
    existing_records: &[SwapRecord],
    account_index: u32,
    sol_addr: &str,
    is_taker: bool,
) -> Result<(), String> {
    let min_claim_existing = crate::relay::solana_watcher::types::MIN_SOL_CLAIM_LAMPORTS;
    let this_tx_sol = crate::relay::solana_watcher::types::DEFAULT_MIN_SOL_LAMPORTS;
    let reserved_sol = reserved_solana_sol_lamports(
        existing_records,
        account_index,
        this_tx_sol,
        min_claim_existing,
    );
    let total_required_sol = reserved_sol.saturating_add(this_tx_sol);

    let sol_lamports = match state.solana_watcher.get_sol_balance_live(sol_addr).await {
        Ok(sol) => crate::core::units::sol_to_lamports(sol).unwrap_or(0),
        Err(e) => {
            return Err(if is_taker {
                format!("Failed to verify Solana SOL gas balance via RPC: {}. Please retry.", e)
            } else {
                format!("Unable to verify Solana SOL balance due to RPC error: {}", e)
            });
        }
    };
    if sol_lamports < total_required_sol {
        let suffix = if is_taker { " to take order" } else { "" };
        if reserved_sol > 0 {
            return Err(format!(
                "Insufficient Solana SOL gas{}: have {:.4} SOL ({:.4} SOL reserved for active Solana orders, total required {:.4} SOL)",
                suffix,
                crate::core::units::lamports_to_sol(sol_lamports),
                crate::core::units::lamports_to_sol(reserved_sol),
                crate::core::units::lamports_to_sol(total_required_sol)
            ));
        }
        return Err(format!(
            "Insufficient Solana SOL gas{}: have {:.4} SOL, minimum required is {:.4} SOL (to lock HTLC on Solana)",
            suffix,
            crate::core::units::lamports_to_sol(sol_lamports),
            crate::core::units::lamports_to_sol(this_tx_sol)
        ));
    }
    Ok(())
}

/// Validates that a TRU seller has enough SOL to claim Solana USDC, accounting for reserved gas and ATA rent + wallet rent floor if no USDC ATA exists yet.
pub(crate) async fn validate_seller_solana_claim_sol(
    state: &AppState,
    existing_records: &[SwapRecord],
    account_index: u32,
    sol_addr: &str,
    is_taker: bool,
) -> Result<(), String> {
    let min_claim_existing = crate::relay::solana_watcher::types::MIN_SOL_CLAIM_LAMPORTS;
    let min_claim_new_ata = crate::relay::solana_watcher::types::MIN_SOL_CLAIM_NEW_ATA_LAMPORTS;

    let reserved_sol = reserved_solana_sol_lamports(
        existing_records,
        account_index,
        crate::relay::solana_watcher::types::DEFAULT_MIN_SOL_LAMPORTS,
        min_claim_existing,
    );

    let sol_lamports = match state.solana_watcher.get_sol_balance_live(sol_addr).await {
        Ok(sol) => crate::core::units::sol_to_lamports(sol).unwrap_or(0),
        Err(e) => {
            return Err(if is_taker {
                format!("Failed to verify Solana SOL gas balance via RPC: {}. Please retry.", e)
            } else {
                format!("Unable to verify Solana SOL balance due to RPC error: {}", e)
            });
        }
    };
    if sol_lamports >= reserved_sol.saturating_add(min_claim_new_ata) {
        return Ok(());
    }
    let min_existing_total = reserved_sol.saturating_add(min_claim_existing);
    if sol_lamports < min_existing_total {
        return Err(format!(
            "Insufficient Solana SOL gas{}: have {:.6} SOL, minimum required is {:.6} SOL ({:.6} SOL reserved + claim fee & rent floor)",
            if is_taker { " to take order" } else { "" },
            crate::core::units::lamports_to_sol(sol_lamports),
            crate::core::units::lamports_to_sol(min_existing_total),
            crate::core::units::lamports_to_sol(reserved_sol)
        ));
    }

    let has_usdc_ata = state
        .solana_watcher
        .has_initialized_spl_token_account(sol_addr, &state.config.solana_usdc_mint)
        .await
        .map_err(|e| format!("Unable to verify Solana USDC token account via RPC: {}", e))?;
    let min_new_total = reserved_sol.saturating_add(min_claim_new_ata);
    if !has_usdc_ata && sol_lamports < min_new_total {
        return Err(format!(
            "Insufficient Solana SOL to create your USDC token account during claim{}: have {:.6} SOL, minimum required is {:.5} SOL ({:.6} SOL reserved + ~0.00204 SOL ATA rent + 0.00089 SOL wallet rent floor + tx fee)",
            if is_taker { " to take order" } else { "" },
            crate::core::units::lamports_to_sol(sol_lamports),
            crate::core::units::lamports_to_sol(min_new_total),
            crate::core::units::lamports_to_sol(reserved_sol)
        ));
    }
    Ok(())
}

pub async fn validate_buy_balance(
    state: &AppState,
    existing_records: &[SwapRecord],
    amount_usdc: f64,
    is_solana: bool,
    effective_sol_addr: &str,
    account_index: u32,
) -> Result<(), String> {
    let allocated_usdc_atomic = allocated_usdc_buy_atomic(existing_records, account_index, is_solana);

    let needed_usdc_atomic = crate::core::units::usdc_to_atomic(amount_usdc)
        .map_err(|e| format!("Invalid amount_usdc: {}", e))?;
    let total_usdc_atomic_needed = allocated_usdc_atomic.saturating_add(needed_usdc_atomic);

    if !is_solana {
        let signer = state
            .swap_engine
            .get_evm_signer_for_account(account_index)
            .await
            .map_err(|e| format!("Failed to initialize Base signer for account {}: {}", account_index, e))?;
        let bal_atomic = signer
            .get_usdc_balance_atomic(None)
            .await
            .map_err(|e| format!("Unable to verify Base USDC balance due to RPC error: {}", e))?;
        if total_usdc_atomic_needed > bal_atomic {
            let allocated_usdc = crate::core::units::atomic_to_usdc(allocated_usdc_atomic);
            let bal = crate::core::units::atomic_to_usdc(bal_atomic);
            let max_avail = crate::core::units::atomic_to_usdc(bal_atomic.saturating_sub(allocated_usdc_atomic));
            return Err(format!(
                "Insufficient Base USDC balance: have {:.2} USDC, but {:.2} USDC is already allocated in active buy orders. Maximum new buy order is {:.2} USDC",
                bal, allocated_usdc, max_avail
            ));
        }
        validate_base_eth_gas_for_order(&signer, existing_records, account_index, true, false).await?;
    } else {
        if effective_sol_addr.is_empty() {
            return Err("No Solana address found in vault for Solana trade".to_string());
        }

        validate_solana_buyer_lock_sol(state, existing_records, account_index, effective_sol_addr, false).await?;

        let usdc_bal_atomic = match state
            .solana_watcher
            .get_spl_token_balance_atomic_live(effective_sol_addr, &state.config.solana_usdc_mint)
            .await
        {
            Ok(bal_atomic) => bal_atomic,
            Err(e) => return Err(format!("Unable to verify Solana USDC balance due to RPC error: {}", e)),
        };
        if total_usdc_atomic_needed > usdc_bal_atomic {
            let usdc_bal = crate::core::units::atomic_to_usdc(usdc_bal_atomic);
            let allocated_usdc = crate::core::units::atomic_to_usdc(allocated_usdc_atomic);
            let max_avail = crate::core::units::atomic_to_usdc(usdc_bal_atomic.saturating_sub(allocated_usdc_atomic));
            return Err(format!(
                "Insufficient Solana USDC balance: have {:.2} USDC, but {:.2} USDC is already allocated in active buy orders. Maximum new buy order is {:.2} USDC",
                usdc_bal, allocated_usdc, max_avail
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_record(direction: u8, step: u8, status: u8, account_index: u32, tru: u64, usdc: u64, ben: &str) -> SwapRecord {
        SwapRecord {
            swap_id: [0u8; 32],
            secret: [0u8; 32],
            hash160: [1u8; 20],
            direction,
            step,
            status,
            tru_atoms: tru,
            usdc_atomic: usdc,
            timelock: 1000,
            created_at: 1000,
            beneficiary: ben.to_string(),
            account_index,
        }
    }

    #[test]
    fn test_allocated_helpers_cover_steps_1_and_2_and_saturate() {
        let sol_ben = "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU";
        let base_ben = "0x1111111111111111111111111111111111111111";
        let recs = vec![
            mk_record(1, 1, 0, 0, 1_000, 0, base_ben),
            mk_record(1, 2, 0, 0, 2_000, 0, sol_ben),
            mk_record(1, 3, 0, 0, 5_000, 0, base_ben),
            mk_record(1, 1, 1, 0, 9_000, 0, base_ben),
            mk_record(1, 1, 0, 1, 7_000, 0, base_ben),
            mk_record(2, 1, 0, 0, 0, 3_000_000, base_ben),
            mk_record(2, 2, 0, 0, 0, 4_000_000, base_ben),
            mk_record(2, 2, 0, 0, 0, 9_000_000, sol_ben),
            mk_record(2, 3, 0, 0, 0, 8_000_000, base_ben),
        ];
        assert_eq!(allocated_tru_sell_atoms(&recs, 0, 500), 4_000);
        assert_eq!(allocated_usdc_buy_atomic(&recs, 0, false), 7_000_000);
        assert_eq!(allocated_usdc_buy_atomic(&recs, 0, true), 9_000_000);

        let overflow_recs = vec![mk_record(1, 2, 0, 0, u64::MAX - 10, 0, base_ben), mk_record(1, 1, 0, 0, 100, 0, base_ben)];
        assert_eq!(allocated_tru_sell_atoms(&overflow_recs, 0, 1000), u64::MAX);
    }

    #[test]
    fn test_reserved_gas_helpers_filter_active_chain_steps() {
        let sol_ben = "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU";
        let base_ben = "0x1111111111111111111111111111111111111111";
        let recs = vec![
            mk_record(2, 1, 0, 0, 0, 1_000_000, base_ben),  // Base buy step 1 -> buy_lock_gas (50_000)
            mk_record(1, 2, 0, 0, 1_000, 0, base_ben),      // Base sell step 2 -> sell_claim_gas (20_000)
            mk_record(2, 3, 0, 0, 0, 1_000_000, base_ben),  // Base buy step 3 -> refund gas (20_000)
            mk_record(1, 3, 0, 0, 1_000, 0, base_ben),      // Base sell step 3 -> claim gas (20_000)
            mk_record(1, 1, 2, 0, 1_000, 0, base_ben),      // status != 0 excluded
            mk_record(2, 1, 0, 1, 0, 1_000_000, base_ben),  // account 1 -> buy_lock_gas (50_000)
            mk_record(2, 1, 0, 0, 0, 1_000_000, sol_ben),   // Solana buy step 1 -> 2_500_000
            mk_record(1, 2, 0, 0, 1_000, 0, sol_ben),       // Solana sell step 2 -> 50_000
            mk_record(1, 3, 0, 0, 1_000, 0, sol_ben),       // Solana sell step 3 -> 50_000
            mk_record(2, 3, 0, 0, 0, 1_000_000, sol_ben),   // Solana buy step 3 -> 50_000
        ];
        assert_eq!(reserved_base_eth_gas_wei(&recs, 0, 50_000, 20_000), 110_000);
        assert_eq!(reserved_solana_sol_lamports(&recs, 0, 2_500_000, 50_000), 2_650_000);
        assert_eq!(reserved_base_eth_gas_wei(&recs, 1, 50_000, 20_000), 50_000);
        assert_eq!(reserved_solana_sol_lamports(&recs, 1, 2_500_000, 50_000), 0);
        assert_eq!(active_base_gas_needs(&recs, 0), (true, true));
        assert_eq!(active_base_gas_needs(&recs, 1), (true, false));
    }

    #[test]
    fn test_solana_sol_rent_thresholds_exceed_runtime_floors() {
        use crate::relay::solana_watcher::types::{
            DEFAULT_MIN_SOL_LAMPORTS, MIN_SOL_CLAIM_LAMPORTS, MIN_SOL_CLAIM_NEW_ATA_LAMPORTS,
        };
        const WALLET_RENT_FLOOR: u64 = 890_880;
        const SPL_ATA_RENT: u64 = 2_039_280;
        const SWAP_PDA_RENT: u64 = 2_498_640;
        const {
            assert!(MIN_SOL_CLAIM_LAMPORTS > WALLET_RENT_FLOOR + 5_000);
            assert!(MIN_SOL_CLAIM_NEW_ATA_LAMPORTS >= WALLET_RENT_FLOOR + SPL_ATA_RENT + 50_000);
            assert!(DEFAULT_MIN_SOL_LAMPORTS >= WALLET_RENT_FLOOR + SPL_ATA_RENT + SWAP_PDA_RENT + 50_000);
        }
    }
}

