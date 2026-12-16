//! Swap initialization processor for Solana HTLC.

use crate::error::{HtlcError, ProgramResult};
use crate::raw::{self, Account, Pubkey};
use crate::state::SwapState;
use super::helpers::{
    is_supported_mint, verify_canonical_ata, verify_clock, verify_swap_pda, verify_token_account,
    verify_token_program,
};

/// Solana rent-exemption lamports for 231-byte SwapState: (128 + 231) * 6960 = 2_498_640
pub const SWAP_PDA_RENT_LAMPORTS: u64 = 2_498_640;

/// Process Swap Initialization (Deposit SPL-USDC into escrow)
#[inline(never)]
pub fn process_init_swap(
    program_id: &Pubkey,
    accounts: &[Account],
    payload: &[u8],
) -> ProgramResult {
    if payload.len() != 32 + 20 + 8 + 8 {
        return Err(HtlcError::InvalidInstruction);
    }
    let swap_id = unsafe { &*(payload.as_ptr() as *const [u8; 32]) };
    let hash160 = unsafe { &*(payload.as_ptr().add(32) as *const [u8; 20]) };
    let amount = unsafe { u64::from_le(core::ptr::read_unaligned(payload.as_ptr().add(52) as *const u64)) };
    let timelock = unsafe { i64::from_le(core::ptr::read_unaligned(payload.as_ptr().add(60) as *const i64)) };

    if accounts.len() < 9 {
        return Err(HtlcError::NotEnoughAccountKeys);
    }
    let (
        sender_info,
        receiver_info,
        sender_token_info,
        escrow_token_info,
        swap_pda_info,
        token_mint_info,
        token_program_info,
        system_program_info,
        clock_info,
    ) = unsafe {
        (
            accounts.get_unchecked(0),
            accounts.get_unchecked(1),
            accounts.get_unchecked(2),
            accounts.get_unchecked(3),
            accounts.get_unchecked(4),
            accounts.get_unchecked(5),
            accounts.get_unchecked(6),
            accounts.get_unchecked(7),
            accounts.get_unchecked(8),
        )
    };

    if !sender_info.is_signer {
        return Err(HtlcError::MissingRequiredSignature);
    }
    if !swap_pda_info.is_writable || !sender_token_info.is_writable || !escrow_token_info.is_writable {
        return Err(HtlcError::InvalidAccountData);
    }
    if amount == 0 {
        return Err(HtlcError::ZeroAmount);
    }
    if *swap_id == [0u8; 32] {
        return Err(HtlcError::InvalidInstruction);
    }
    if *hash160 == [0u8; 20] || *hash160 == raw::HASH160_ZERO_SECRET {
        return Err(HtlcError::ZeroHashlock);
    }
    if sender_info.key() == receiver_info.key() || receiver_info.key() == program_id {
        return Err(HtlcError::SelfSwapNotAllowed);
    }
    if receiver_info.key().0 == [0u8; 32]
        || receiver_info.key() == &raw::SYSTEM_PROGRAM_ID
        || receiver_info.key() == swap_pda_info.key()
        || receiver_info.key() == token_mint_info.key()
        || receiver_info.key() == token_program_info.key()
    {
        return Err(HtlcError::InvalidAccountData);
    }

    verify_token_program(token_program_info)?;
    if !is_supported_mint(token_mint_info.key()) {
        return Err(HtlcError::InvalidTokenMint);
    }
    let current_time = verify_clock(clock_info)?;

    let min_timelock = match current_time.checked_add(900) {
        Some(t) => t,
        None => return Err(HtlcError::TimelockTooShort),
    };
    let max_timelock = match current_time.checked_add(604_800) {
        Some(t) => t,
        None => return Err(HtlcError::TimelockTooFar),
    };
    if timelock < min_timelock {
        return Err(HtlcError::TimelockTooShort);
    }
    if timelock > max_timelock {
        return Err(HtlcError::TimelockTooFar);
    }

    let bump = verify_swap_pda(program_id, swap_id, swap_pda_info)?;

    if swap_pda_info.owner() != program_id {
        if swap_pda_info.owner() != &raw::SYSTEM_PROGRAM_ID || system_program_info.key() != &raw::SYSTEM_PROGRAM_ID {
            return Err(HtlcError::IllegalOwner);
        }
        if !sender_info.is_writable {
            return Err(HtlcError::InvalidAccountData);
        }
        let current_pda_lamports = swap_pda_info.lamports();
        let needed_lamports = SWAP_PDA_RENT_LAMPORTS.saturating_sub(current_pda_lamports);
        let bump_seed = [bump];
        let pda_signer_seeds = Some((b"htlc_swap".as_ref(), swap_id.as_ref(), bump_seed.as_ref()));

        if current_pda_lamports == 0 {
            raw::system_create_account(
                system_program_info,
                sender_info,
                swap_pda_info,
                needed_lamports,
                SwapState::LEN as u64,
                program_id,
                pda_signer_seeds,
            ).map_err(|_| HtlcError::InvalidInstruction)?;
        } else {
            if needed_lamports > 0 {
                raw::system_transfer(
                    system_program_info,
                    sender_info,
                    swap_pda_info,
                    needed_lamports,
                ).map_err(|_| HtlcError::InvalidInstruction)?;
            }
            raw::system_allocate(
                system_program_info,
                swap_pda_info,
                SwapState::LEN as u64,
                pda_signer_seeds,
            ).map_err(|_| HtlcError::InvalidInstruction)?;
            // Sync account length before subsequent system_assign CPI so Solana's
            // update_callee_account sees the newly allocated 231-byte length.
            swap_pda_info.set_data_len(SwapState::LEN);
            raw::system_assign(
                system_program_info,
                swap_pda_info,
                program_id,
                pda_signer_seeds,
            ).map_err(|_| HtlcError::InvalidInstruction)?;
        }

        swap_pda_info.set_data_len(SwapState::LEN);
    }

    if swap_pda_info.lamports() < SWAP_PDA_RENT_LAMPORTS {
        return Err(HtlcError::NotRentExempt);
    }

    let pda_data = swap_pda_info.data();
    if pda_data.len() < SwapState::LEN {
        return Err(HtlcError::InvalidAccountData);
    }
    if unsafe { *pda_data.as_ptr() } != 0 {
        return Err(HtlcError::AlreadyActive);
    }

    verify_token_account(
        sender_token_info,
        sender_info.key(),
        token_mint_info.key(),
        token_program_info.key(),
    )?;
    verify_token_account(
        escrow_token_info,
        swap_pda_info.key(),
        token_mint_info.key(),
        token_program_info.key(),
    )?;
    verify_canonical_ata(
        escrow_token_info,
        swap_pda_info.key(),
        token_program_info.key(),
        token_mint_info.key(),
    )?;

    let escrow_data = escrow_token_info.data();
    unsafe {
        let ep = escrow_data.as_ptr();
        let escrow_state = *ep.add(108);
        let delegate_tag = u32::from_le(core::ptr::read_unaligned(ep.add(72) as *const u32));
        let close_auth_tag = u32::from_le(core::ptr::read_unaligned(ep.add(129) as *const u32));
        // Allow pre-funded token balances in escrow ATA so third-party dust transfers cannot DoS InitSwap;
        // swap_pda is uninitialized and settle_swap sweeps max(escrow_balance, state.amount).
        if escrow_state != 1 || delegate_tag != 0 || close_auth_tag != 0 {
            return Err(HtlcError::InvalidAccountData);
        }
    }

    SwapState::write_init(
        swap_pda_info.data_mut(),
        swap_id,
        sender_info.key(),
        receiver_info.key(),
        token_mint_info.key(),
        escrow_token_info.key(),
        amount,
        hash160,
        timelock,
        bump,
    )?;

    raw::spl_token_transfer(
        token_program_info,
        sender_token_info,
        escrow_token_info,
        sender_info,
        amount,
        None,
    ).map_err(|_| HtlcError::InvalidInstruction)?;
    raw::log("TRUSWAP: Init OK");

    Ok(())
}
