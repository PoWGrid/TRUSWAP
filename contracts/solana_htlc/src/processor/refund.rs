//! Refund and pending withdrawal processors for Solana HTLC.

use crate::error::{HtlcError, ProgramResult};
use crate::raw::{self, Account, Pubkey};
use crate::state::{SwapState, SwapStatus};
use super::helpers::{
    get_account, resolve_rent_dest, settle_swap, validate_post_init, verify_clock,
    verify_receiver_frozen_or_ready,
};

/// Process Refund (Maker timelock refund or Beneficiary early cooperative refund)
#[inline(never)]
pub fn process_refund_common(
    program_id: &Pubkey,
    accounts: &[Account],
    payload: &[u8],
    is_cooperative: bool,
) -> ProgramResult {
    if payload.len() != 32 {
        return Err(HtlcError::InvalidInstruction);
    }
    let swap_id = unsafe { &*(payload.as_ptr() as *const [u8; 32]) };

    let (accs, state, bump) = validate_post_init(program_id, accounts, 5, swap_id)?;
    if !state.is_initialized {
        return Err(HtlcError::NotActive);
    }

    if is_cooperative {
        if state.status != SwapStatus::Active {
            return Err(HtlcError::NotActive);
        }
        if state.receiver != *accs.authority.key() {
            return Err(HtlcError::OnlyBeneficiaryCanCooperate);
        }
    } else {
        if state.status != SwapStatus::Active {
            return Err(HtlcError::NotActive);
        }
        if state.sender != *accs.authority.key() {
            return Err(HtlcError::InvalidAuthority);
        }
        let clock_info = get_account(accounts, 5)?;
        if verify_clock(clock_info)? < state.timelock {
            return Err(HtlcError::TimelockNotExpired);
        }
    }

    let (sender, mint, has_revealed_secret) = (state.sender, state.mint, state.secret != [0u8; 32]);
    let frozen = verify_receiver_frozen_or_ready(accs.token_program, accs.token_acc, &sender, &mint)?;
    if frozen {
        if !has_revealed_secret {
            let state_mut = SwapState::borrow_mut(accs.swap_pda.data_mut())?;
            state_mut.status = SwapStatus::PendingWithdrawal;
            raw::log("TRUSWAP: Frozen");
            return Ok(());
        }
        return Err(HtlcError::AccountFrozen);
    }

    let rent_dest_idx = if is_cooperative { 5 } else { 6 };
    let rent_dest = resolve_rent_dest(accounts, rent_dest_idx, accs.authority, &sender)?;
    settle_swap(
        accs.token_program,
        accs.escrow,
        accs.token_acc,
        accs.swap_pda,
        rent_dest,
        &sender,
        SwapStatus::Refunded,
        None,
        swap_id,
        bump,
        program_id,
    )?;

    raw::log(if is_cooperative { "TRUSWAP: Coop OK" } else { "TRUSWAP: Refund OK" });
    Ok(())
}

/// Process Pending Withdrawal (Beneficiary or Refund-Sender withdraws held funds after account unfreeze)
#[inline(never)]
pub fn process_withdraw_pending(
    program_id: &Pubkey,
    accounts: &[Account],
    payload: &[u8],
) -> ProgramResult {
    if payload.len() != 32 {
        return Err(HtlcError::InvalidInstruction);
    }
    let swap_id = unsafe { &*(payload.as_ptr() as *const [u8; 32]) };

    let (accs, state, bump) = validate_post_init(program_id, accounts, 5, swap_id)?;
    if !state.is_initialized || state.status != SwapStatus::PendingWithdrawal {
        return Err(HtlcError::NoPendingWithdrawal);
    }
    let (expected_owner, final_status) = if state.secret != [0u8; 32] {
        (state.receiver, SwapStatus::Claimed)
    } else {
        (state.sender, SwapStatus::Refunded)
    };
    if expected_owner != *accs.authority.key() {
        return Err(HtlcError::InvalidAuthority);
    }

    let (mint, sender) = (state.mint, state.sender);
    if verify_receiver_frozen_or_ready(accs.token_program, accs.token_acc, &expected_owner, &mint)? {
        return Err(HtlcError::AccountFrozen);
    }

    let rent_dest = resolve_rent_dest(accounts, 5, accs.authority, &sender)?;
    settle_swap(
        accs.token_program,
        accs.escrow,
        accs.token_acc,
        accs.swap_pda,
        rent_dest,
        &expected_owner,
        final_status,
        None,
        swap_id,
        bump,
        program_id,
    )?;

    raw::log("TRUSWAP: Withdraw OK");
    Ok(())
}
