//! TRUSWAP Solana HTLC instruction processor and state transition pipeline.

pub mod claim;
pub mod crypto;
pub mod helpers;
pub mod init;
pub mod refund;
#[cfg(test)]
pub mod tests;
#[cfg(test)]
pub mod tests_v73;

use crate::error::{HtlcError, ProgramResult};
use crate::raw::{Account, Pubkey};

pub struct Processor;

impl Processor {
    #[inline(always)]
    pub fn log_secret(secret: &[u8; 32]) {
        crypto::log_secret(secret);
    }

    #[inline(always)]
    pub fn compute_hash160(secret: &[u8; 32]) -> [u8; 20] {
        crypto::compute_hash160(secret)
    }

    #[inline(always)]
    pub fn verify_token_account(
        account: &Account,
        expected_owner: &Pubkey,
        expected_mint: &Pubkey,
        token_program_id: &Pubkey,
    ) -> ProgramResult {
        helpers::verify_token_account(account, expected_owner, expected_mint, token_program_id)
    }

    #[inline(always)]
    pub fn is_token_account_frozen(account: &Account) -> bool {
        helpers::is_token_account_frozen(account)
    }

    pub fn process(
        program_id: &Pubkey,
        accounts: &[Account],
        instruction_data: &[u8],
    ) -> ProgramResult {
        if instruction_data.is_empty() {
            return Err(HtlcError::InvalidInstruction);
        }
        let tag = unsafe { *instruction_data.get_unchecked(0) };
        let payload = unsafe { instruction_data.get_unchecked(1..) };

        match tag {
            0 => init::process_init_swap(program_id, accounts, payload),
            1 => claim::process_claim_swap(program_id, accounts, payload),
            2 => refund::process_refund_common(program_id, accounts, payload, false),
            3 => refund::process_refund_common(program_id, accounts, payload, true),
            4 => refund::process_withdraw_pending(program_id, accounts, payload),
            _ => Err(HtlcError::InvalidInstruction),
        }
    }
}

