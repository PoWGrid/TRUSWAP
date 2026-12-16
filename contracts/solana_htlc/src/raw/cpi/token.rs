//! SPL Token program CPI helpers for Solana SBF.

use super::seeds::invoke_signed_raw;
use super::super::types::Account;

pub fn spl_token_transfer(
    token_program: &Account,
    source: &Account,
    destination: &Account,
    authority: &Account,
    amount: u64,
    signer_seeds: Option<(&[u8], &[u8], &[u8])>,
) -> Result<(), u64> {
    let mut data = [0u8; 9];
    data[0] = 3; // SPL Token Transfer opcode
    unsafe {
        core::ptr::write_unaligned(data.as_mut_ptr().add(1) as *mut u64, amount.to_le());
    }
    invoke_signed_raw(
        token_program,
        &[
            (source, false, true),
            (destination, false, true),
            (authority, true, false),
        ],
        &data,
        signer_seeds,
    )
}

pub fn spl_token_close_account(
    token_program: &Account,
    account_to_close: &Account,
    destination: &Account,
    authority: &Account,
    signer_seeds: Option<(&[u8], &[u8], &[u8])>,
) -> Result<(), u64> {
    invoke_signed_raw(
        token_program,
        &[
            (account_to_close, false, true),
            (destination, false, true),
            (authority, true, false),
        ],
        &[9u8], // SPL Token CloseAccount opcode
        signer_seeds,
    )
}
