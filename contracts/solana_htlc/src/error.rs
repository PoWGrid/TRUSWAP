//! Custom error definitions for TRUSWAP Solana HTLC program.

#[repr(u32)]
#[derive(Copy, Clone, PartialEq, Eq)]
#[cfg_attr(not(target_os = "solana"), derive(Debug))]
pub enum HtlcError {
    // Non-zero discriminants are mandatory: Solana BPF entrypoint treats 0 as SUCCESS.
    InvalidInstruction = 1,
    NotRentExempt = 2,
    ExpectedAmountMismatch = 3,
    ZeroAmount = 4,
    AlreadyActive = 5,
    NotActive = 6,
    InvalidSecret = 7,
    TimelockNotExpired = 8,
    InvalidAuthority = 9,
    InvalidPda = 10,
    InvalidTokenOwner = 11,
    InvalidTokenMint = 12,
    TimelockTooShort = 13,
    TimelockTooFar = 14,
    TimelockExpired = 15,
    SelfSwapNotAllowed = 16,
    ZeroHashlock = 17,
    OnlyBeneficiaryCanCooperate = 18,
    NoPendingWithdrawal = 19,
    AccountFrozen = 20,
    IllegalOwner = 21,
    InvalidAccountData = 22,
    NotEnoughAccountKeys = 23,
    MissingRequiredSignature = 24,
}

pub type ProgramResult = Result<(), HtlcError>;

impl From<HtlcError> for u64 {
    #[inline(always)]
    fn from(e: HtlcError) -> Self {
        e as u32 as u64
    }
}

#[cfg(test)]
mod tests {
    use super::HtlcError;

    #[test]
    fn test_all_htlc_errors_are_nonzero_for_solana_bpf_entrypoint() {
        let all = [
            HtlcError::InvalidInstruction,
            HtlcError::NotRentExempt,
            HtlcError::ExpectedAmountMismatch,
            HtlcError::ZeroAmount,
            HtlcError::AlreadyActive,
            HtlcError::NotActive,
            HtlcError::InvalidSecret,
            HtlcError::TimelockNotExpired,
            HtlcError::InvalidAuthority,
            HtlcError::InvalidPda,
            HtlcError::InvalidTokenOwner,
            HtlcError::InvalidTokenMint,
            HtlcError::TimelockTooShort,
            HtlcError::TimelockTooFar,
            HtlcError::TimelockExpired,
            HtlcError::SelfSwapNotAllowed,
            HtlcError::ZeroHashlock,
            HtlcError::OnlyBeneficiaryCanCooperate,
            HtlcError::NoPendingWithdrawal,
            HtlcError::AccountFrozen,
            HtlcError::IllegalOwner,
            HtlcError::InvalidAccountData,
            HtlcError::NotEnoughAccountKeys,
            HtlcError::MissingRequiredSignature,
        ];
        for err in all {
            assert_ne!(
                u64::from(err),
                0,
                "HtlcError::{:?} MUST NOT map to 0 (Solana BPF SUCCESS)",
                err
            );
        }
    }
}
