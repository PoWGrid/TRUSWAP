//! Swap claim processor for Solana HTLC.

use crate::error::{HtlcError, ProgramResult};
use crate::raw::{self, Account, Pubkey};
use crate::state::{SwapState, SwapStatus};
use super::crypto::{compute_hash160, log_secret};
use super::helpers::{resolve_rent_dest, settle_swap, validate_post_init, verify_clock, verify_receiver_frozen_or_ready};

/// Process Swap Claim (Taker provides secret preimage)
#[inline(never)]
pub fn process_claim_swap(
    program_id: &Pubkey,
    accounts: &[Account],
    payload: &[u8],
) -> ProgramResult {
    if payload.len() != 32 + 32 {
        return Err(HtlcError::InvalidInstruction);
    }
    let swap_id = unsafe { &*(payload.as_ptr() as *const [u8; 32]) };
    let secret = unsafe { &*(payload.as_ptr().add(32) as *const [u8; 32]) };

    let (accs, state, bump) = validate_post_init(program_id, accounts, 6, swap_id)?;
    if !state.is_initialized || state.status != SwapStatus::Active {
        return Err(HtlcError::NotActive);
    }

    let clock_info = unsafe { accounts.get_unchecked(5) };
    if verify_clock(clock_info)? >= state.timelock {
        return Err(HtlcError::TimelockExpired);
    }

    if compute_hash160(secret) != state.hash160 || *secret == [0u8; 32] {
        return Err(HtlcError::InvalidSecret);
    }

    let (receiver, mint, sender) = (state.receiver, state.mint, state.sender);
    let frozen = verify_receiver_frozen_or_ready(accs.token_program, accs.token_acc, &receiver, &mint)?;

    log_secret(secret);

    if frozen {
        let state_mut = SwapState::borrow_mut(accs.swap_pda.data_mut())?;
        state_mut.status = SwapStatus::PendingWithdrawal;
        state_mut.secret = *secret;
        raw::log("TRUSWAP: Frozen");
        return Ok(());
    }

    let rent_dest = resolve_rent_dest(accounts, 6, accs.authority, &sender)?;
    settle_swap(
        accs.token_program,
        accs.escrow,
        accs.token_acc,
        accs.swap_pda,
        rent_dest,
        &receiver,
        SwapStatus::Claimed,
        Some(secret),
        swap_id,
        bump,
        program_id,
    )?;

    raw::log("TRUSWAP: Claim OK");
    Ok(())
}
