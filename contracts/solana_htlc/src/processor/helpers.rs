//! Account verification, PDA checks, and settlement helpers for Solana HTLC.

use crate::error::{HtlcError, ProgramResult};
use crate::raw::{self, Account, Pubkey};
use crate::state::{SwapState, SwapStatus};

pub struct PostInitAccounts<'a> {
    pub authority: &'a Account,
    pub token_acc: &'a Account,
    pub escrow: &'a Account,
    pub swap_pda: &'a Account,
    pub token_program: &'a Account,
}

#[inline(never)]
pub fn get_account(accounts: &[Account], idx: usize) -> Result<&Account, HtlcError> {
    if idx < accounts.len() {
        Ok(unsafe { accounts.get_unchecked(idx) })
    } else {
        Err(HtlcError::NotEnoughAccountKeys)
    }
}

#[inline(always)]
pub fn is_supported_mint_strict(mint: &Pubkey) -> bool {
    #[cfg(feature = "devnet")]
    {
        mint == &raw::USDC_MINT_MAINNET || mint == &raw::USDC_MINT_DEVNET
    }
    #[cfg(not(feature = "devnet"))]
    {
        mint == &raw::USDC_MINT_MAINNET
    }
}

#[inline(always)]
pub fn is_supported_mint(mint: &Pubkey) -> bool {
    #[cfg(target_os = "solana")]
    {
        is_supported_mint_strict(mint)
    }
    #[cfg(not(target_os = "solana"))]
    {
        let _ = mint;
        true
    }
}

#[inline(never)]
pub fn verify_token_program(token_program_info: &Account) -> ProgramResult {
    #[cfg(target_os = "solana")]
    if token_program_info.key() != &raw::SPL_TOKEN_PROGRAM_ID {
        return Err(HtlcError::IllegalOwner);
    }
    let _ = token_program_info;
    Ok(())
}

#[inline(never)]
pub fn verify_clock(clock_info: &Account) -> Result<i64, HtlcError> {
    #[cfg(target_os = "solana")]
    if clock_info.key() != &raw::SYSVAR_CLOCK_ID || clock_info.owner() != &raw::SYSVAR_PROGRAM_ID {
        return Err(HtlcError::InvalidAccountData);
    }
    let clock_data = clock_info.data();
    if clock_data.len() < 40 {
        return Err(HtlcError::InvalidAccountData);
    }
    Ok(unsafe { i64::from_le(core::ptr::read_unaligned(clock_data.as_ptr().add(32) as *const i64)) })
}

#[inline(never)]
pub fn verify_token_account(
    account: &Account,
    expected_owner: &Pubkey,
    expected_mint: &Pubkey,
    token_program_id: &Pubkey,
) -> ProgramResult {
    if account.owner() != token_program_id {
        return Err(HtlcError::IllegalOwner);
    }
    let data = account.data();
    if data.len() < 165 {
        return Err(HtlcError::InvalidAccountData);
    }
    let token_state = unsafe { *data.as_ptr().add(108) };
    if token_state != 1 && token_state != 2 {
        return Err(HtlcError::InvalidAccountData);
    }
    let mint = unsafe { &*(data.as_ptr() as *const Pubkey) };
    let owner = unsafe { &*(data.as_ptr().add(32) as *const Pubkey) };
    if mint != expected_mint {
        return Err(HtlcError::InvalidTokenMint);
    }
    if owner != expected_owner {
        return Err(HtlcError::InvalidTokenOwner);
    }
    Ok(())
}

#[inline(never)]
pub fn verify_canonical_ata(
    account: &Account,
    expected_owner: &Pubkey,
    token_program_id: &Pubkey,
    expected_mint: &Pubkey,
) -> ProgramResult {
    let expected_ata = raw::derive_associated_token_address(
        expected_owner,
        token_program_id,
        expected_mint,
    )
    .ok_or(HtlcError::InvalidPda)?;
    if account.key() != &expected_ata {
        raw::log("TRUSWAP: non-canonical ATA");
        return Err(HtlcError::InvalidPda);
    }
    Ok(())
}

#[inline(always)]
pub fn is_token_account_frozen(account: &Account) -> bool {
    let data = account.data();
    data.len() >= 109 && unsafe { *data.as_ptr().add(108) } == 2
}

#[inline(never)]
pub fn verify_swap_pda(
    program_id: &Pubkey,
    swap_id: &[u8; 32],
    swap_pda_info: &Account,
) -> Result<u8, HtlcError> {
    let (expected_swap_pda, bump) =
        raw::try_find_program_address(&[b"htlc_swap", swap_id.as_ref()], program_id)
            .ok_or(HtlcError::InvalidPda)?;
    if expected_swap_pda != *swap_pda_info.key() {
        raw::log("TRUSWAP: invalid swap PDA");
        return Err(HtlcError::InvalidPda);
    }
    Ok(bump)
}

#[inline(never)]
pub fn validate_post_init<'a>(
    program_id: &Pubkey,
    accounts: &'a [Account],
    min_accounts: usize,
    swap_id: &[u8; 32],
) -> Result<(PostInitAccounts<'a>, &'a SwapState, u8), HtlcError> {
    if accounts.len() < min_accounts || accounts.len() < 5 {
        return Err(HtlcError::NotEnoughAccountKeys);
    }
    let accs = unsafe {
        PostInitAccounts {
            authority: accounts.get_unchecked(0),
            token_acc: accounts.get_unchecked(1),
            escrow: accounts.get_unchecked(2),
            swap_pda: accounts.get_unchecked(3),
            token_program: accounts.get_unchecked(4),
        }
    };
    if !accs.authority.is_signer {
        return Err(HtlcError::MissingRequiredSignature);
    }
    if !accs.swap_pda.is_writable {
        return Err(HtlcError::InvalidAccountData);
    }
    if accs.swap_pda.owner() != program_id {
        return Err(HtlcError::IllegalOwner);
    }
    let bump = verify_swap_pda(program_id, swap_id, accs.swap_pda)?;
    let state = SwapState::borrow(accs.swap_pda.data())?;
    Ok((accs, state, bump))
}

#[inline(never)]
pub fn verify_receiver_frozen_or_ready(
    token_program_info: &Account,
    receiver_token_info: &Account,
    expected_owner: &Pubkey,
    expected_mint: &Pubkey,
) -> Result<bool, HtlcError> {
    verify_token_program(token_program_info)?;
    verify_token_account(
        receiver_token_info,
        expected_owner,
        expected_mint,
        token_program_info.key(),
    )?;
    verify_canonical_ata(
        receiver_token_info,
        expected_owner,
        token_program_info.key(),
        expected_mint,
    )?;
    Ok(is_token_account_frozen(receiver_token_info))
}

#[inline(never)]
pub fn resolve_rent_dest<'a>(
    accounts: &'a [Account],
    idx: usize,
    signer: &'a Account,
    sender: &Pubkey,
) -> Result<&'a Account, HtlcError> {
    let dest = if let Ok(acc) = get_account(accounts, idx) {
        if acc.key() != sender {
            return Err(HtlcError::InvalidAuthority);
        }
        acc
    } else if signer.key() == sender {
        signer
    } else {
        return Err(HtlcError::NotEnoughAccountKeys);
    };
    if !dest.is_writable {
        return Err(HtlcError::InvalidAccountData);
    }
    Ok(dest)
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub fn settle_swap(
    token_program_info: &Account,
    escrow_token_info: &Account,
    dest_token_info: &Account,
    swap_pda_info: &Account,
    rent_dest: &Account,
    dest_expected_owner: &Pubkey,
    new_status: SwapStatus,
    secret: Option<&[u8; 32]>,
    swap_id: &[u8; 32],
    bump: u8,
    program_id: &Pubkey,
) -> ProgramResult {
    if swap_pda_info.owner() != program_id {
        return Err(HtlcError::IllegalOwner);
    }
    if !swap_pda_info.is_writable || !dest_token_info.is_writable || !escrow_token_info.is_writable {
        return Err(HtlcError::InvalidAccountData);
    }
    if !rent_dest.is_writable {
        return Err(HtlcError::InvalidAccountData);
    }

    let (mint, state_amount) = {
        let state = SwapState::borrow(swap_pda_info.data())?;
        if escrow_token_info.key() != &state.escrow_token_account {
            return Err(HtlcError::InvalidAccountData);
        }
        (state.mint, state.amount)
    };

    verify_token_program(token_program_info)?;
    verify_token_account(
        dest_token_info,
        dest_expected_owner,
        &mint,
        token_program_info.key(),
    )?;
    verify_token_account(
        escrow_token_info,
        swap_pda_info.key(),
        &mint,
        token_program_info.key(),
    )?;
    verify_canonical_ata(
        dest_token_info,
        dest_expected_owner,
        token_program_info.key(),
        &mint,
    )?;
    verify_canonical_ata(
        escrow_token_info,
        swap_pda_info.key(),
        token_program_info.key(),
        &mint,
    )?;

    // Mark final status (and secret if claiming) in-place before token CPI.
    {
        let state_mut = SwapState::borrow_mut(swap_pda_info.data_mut())?;
        state_mut.status = new_status;
        if let Some(s) = secret {
            state_mut.secret = *s;
        }
    }

    let escrow_data = escrow_token_info.data();
    let escrow_token_amount = unsafe {
        u64::from_le(core::ptr::read_unaligned(escrow_data.as_ptr().add(64) as *const u64))
    };
    let transfer_amount = if escrow_token_amount > state_amount {
        escrow_token_amount
    } else {
        state_amount
    };

    let bump_seed = [bump];
    let pda_seeds = Some((b"htlc_swap".as_ref(), swap_id.as_ref(), bump_seed.as_ref()));
    raw::spl_token_transfer(
        token_program_info,
        escrow_token_info,
        dest_token_info,
        swap_pda_info,
        transfer_amount,
        pda_seeds,
    ).map_err(|_| HtlcError::InvalidInstruction)?;

    // 1. Close escrow token account (returns ~0.001488 SOL)
    raw::spl_token_close_account(
        token_program_info,
        escrow_token_info,
        rent_dest,
        swap_pda_info,
        pda_seeds,
    ).map_err(|_| HtlcError::InvalidInstruction)?;

    // 2. Close swap PDA account (returns ~0.002498 SOL)
    let pda_lamports = swap_pda_info.lamports();
    if pda_lamports > 0 {
        unsafe {
            *swap_pda_info.lamports = 0;
            *rent_dest.lamports = match (*rent_dest.lamports).checked_add(pda_lamports) {
                Some(v) => v,
                None => return Err(HtlcError::InvalidAccountData),
            };
            if !swap_pda_info.data_ptr.is_null() && swap_pda_info.data_len() > 0 {
                core::ptr::write_bytes(swap_pda_info.data_ptr, 0, swap_pda_info.data_len());
            }
        }
        swap_pda_info.set_data_len(0);
    }

    Ok(())
}
