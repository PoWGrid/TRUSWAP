pub(crate) mod base;
pub(crate) mod solana;
pub(crate) mod tru;

pub use base::{
    execute_base_gas_estimate, execute_vault_withdraw_base,
    execute_vault_withdraw_pending_base, get_vault_base_gas_estimate,
    post_vault_withdraw_base, post_vault_withdraw_pending_base,
};
pub use solana::{
    execute_vault_withdraw_pending_solana, execute_vault_withdraw_solana,
    post_vault_withdraw_pending_solana, post_vault_withdraw_solana,
};
pub use tru::{execute_vault_withdraw, post_vault_withdraw};

/// Ensures a requested withdrawal plus network fee leaves at least `allocated` units for open orders.
pub(crate) fn check_withdraw_against_allocation(
    total_balance: u128,
    requested: u128,
    tx_fee: u128,
    allocated: u128,
) -> Result<(), u128> {
    let required = requested
        .checked_add(tx_fee)
        .and_then(|s| s.checked_add(allocated));
    match required {
        Some(req) if total_balance >= req => Ok(()),
        _ => {
            let max_withdrawable = total_balance
                .saturating_sub(allocated)
                .saturating_sub(tx_fee);
            Err(max_withdrawable)
        }
    }
}

pub(crate) fn validate_solana_withdraw_program_targets(
    dest: &str,
    program_id: &str,
    usdc_mint: &str,
) -> Result<(), String> {
    if dest == program_id {
        return Err("Destination cannot be the Solana HTLC program address (direct transfers not supported)".to_string());
    }
    if dest == usdc_mint {
        return Err("Destination cannot be the Solana USDC mint address (direct transfers not supported)".to_string());
    }
    if dest == crate::chains::solana::types::TOKEN_PROGRAM_ID_B58
        || dest == crate::chains::solana::types::ASSOCIATED_TOKEN_PROGRAM_ID_B58
        || dest == crate::chains::solana::types::SYSVAR_CLOCK_ID_B58
    {
        return Err("Destination cannot be a Solana system/token program or sysvar address".to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::check_withdraw_against_allocation;

    #[test]
    fn test_check_withdraw_against_allocation_enforces_reserve_and_saturation() {
        // Exact spendable match succeeds
        assert_eq!(check_withdraw_against_allocation(1_000, 600, 100, 300), Ok(()));
        // Over-allocation returns exact max withdrawable after reserve & fee
        assert_eq!(check_withdraw_against_allocation(1_000, 601, 100, 300), Err(600));
        // Reserve + fee exceeding balance saturates max withdrawable at 0
        assert_eq!(check_withdraw_against_allocation(250, 10, 100, 200), Err(0));
        // Extreme u128 addition never wraps around
        assert_eq!(
            check_withdraw_against_allocation(u128::MAX, u128::MAX, 1, 1),
            Err(u128::MAX - 2)
        );
    }
}

