//! State storage representation for TRUSWAP Solana HTLC.

use crate::error::HtlcError;
use crate::raw::Pubkey;

#[repr(u8)]
#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(target_os = "solana"), derive(Debug))]
pub enum SwapStatus {
    Uninitialized = 0,
    Active = 1,
    Claimed = 2,
    Refunded = 3,
    PendingWithdrawal = 4,
}

impl From<u8> for SwapStatus {
    #[inline(always)]
    fn from(val: u8) -> Self {
        match val {
            1 => SwapStatus::Active,
            2 => SwapStatus::Claimed,
            3 => SwapStatus::Refunded,
            4 => SwapStatus::PendingWithdrawal,
            _ => SwapStatus::Uninitialized,
        }
    }
}

/// On-chain state stored in a Program Derived Address (PDA) for each swap.
/// Seeds: `[b"htlc_swap", swap_id.as_ref()]`
#[repr(C, packed)]
#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(target_os = "solana"), derive(Debug))]
pub struct SwapState {
    /// Initialization flag
    pub is_initialized: bool,
    /// Lifecycle status of the swap
    pub status: SwapStatus,
    /// Unique 32-byte identifier for the swap
    pub swap_id: [u8; 32],
    /// Maker (sender) who locked the SPL-USDC tokens
    pub sender: Pubkey,
    /// Taker (beneficiary) who can claim with the secret preimage
    pub receiver: Pubkey,
    /// Mint address of the token (e.g. USDC mint)
    pub mint: Pubkey,
    /// Escrow token account owned by the program PDA holding the funds
    pub escrow_token_account: Pubkey,
    /// Amount of tokens locked (in base atomic units, e.g. 6 decimals for USDC)
    pub amount: u64,
    /// HASH160(secret) = RIPEMD160(SHA256(secret)) - exactly matching TRU OP_HASH160
    pub hash160: [u8; 20],
    /// Unix timestamp after which sender can reclaim via refund
    pub timelock: i64,
    /// Revealed preimage secret (filled upon claim, 0-filled while active)
    pub secret: [u8; 32],
    /// PDA bump seed
    pub bump: u8,
}

impl SwapState {
    pub const LEN: usize = 231;

    #[inline(always)]
    pub fn is_initialized(&self) -> bool {
        self.is_initialized
    }

    #[inline(always)]
    pub fn validate_header(src: &[u8]) -> Result<(), HtlcError> {
        if src.len() < Self::LEN {
            return Err(HtlcError::InvalidAccountData);
        }
        let (init_b, status_b) = unsafe { (*src.get_unchecked(0), *src.get_unchecked(1)) };
        if init_b > 1 || status_b > 4 {
            return Err(HtlcError::InvalidAccountData);
        }
        Ok(())
    }

    /// Borrow a validated packed state reference without copying 231 bytes onto the stack.
    #[inline(always)]
    pub fn borrow(src: &[u8]) -> Result<&Self, HtlcError> {
        Self::validate_header(src)?;
        // `SwapState` is `#[repr(C, packed)]` (alignment = 1) and header bytes were validated.
        Ok(unsafe { &*(src.as_ptr() as *const Self) })
    }

    /// Mutably borrow a validated packed state in place.
    #[inline(always)]
    pub fn borrow_mut(dst: &mut [u8]) -> Result<&mut Self, HtlcError> {
        Self::validate_header(dst)?;
        Ok(unsafe { &mut *(dst.as_mut_ptr() as *mut Self) })
    }

    /// Write initial swap state fields directly into account data via raw pointers
    /// without forming a `&mut Self` over unvalidated/uninitialized bytes.
    #[allow(clippy::too_many_arguments)]
    pub fn write_init(
        dst: &mut [u8],
        swap_id: &[u8; 32],
        sender: &Pubkey,
        receiver: &Pubkey,
        mint: &Pubkey,
        escrow_token_account: &Pubkey,
        amount: u64,
        hash160: &[u8; 20],
        timelock: i64,
        bump: u8,
    ) -> Result<(), HtlcError> {
        if dst.len() < Self::LEN {
            return Err(HtlcError::InvalidAccountData);
        }
        let ptr = dst.as_mut_ptr() as *mut Self;
        unsafe {
            core::ptr::addr_of_mut!((*ptr).is_initialized).write_unaligned(true);
            core::ptr::addr_of_mut!((*ptr).status).write_unaligned(SwapStatus::Active);
            core::ptr::addr_of_mut!((*ptr).swap_id).write_unaligned(*swap_id);
            core::ptr::addr_of_mut!((*ptr).sender).write_unaligned(*sender);
            core::ptr::addr_of_mut!((*ptr).receiver).write_unaligned(*receiver);
            core::ptr::addr_of_mut!((*ptr).mint).write_unaligned(*mint);
            core::ptr::addr_of_mut!((*ptr).escrow_token_account).write_unaligned(*escrow_token_account);
            core::ptr::addr_of_mut!((*ptr).amount).write_unaligned(amount);
            core::ptr::addr_of_mut!((*ptr).hash160).write_unaligned(*hash160);
            core::ptr::addr_of_mut!((*ptr).timelock).write_unaligned(timelock);
            core::ptr::addr_of_mut!((*ptr).secret).write_unaligned([0u8; 32]);
            core::ptr::addr_of_mut!((*ptr).bump).write_unaligned(bump);
        }
        Ok(())
    }

    #[inline(always)]
    pub fn pack_into_slice(&self, dst: &mut [u8]) {
        unsafe {
            core::ptr::copy_nonoverlapping(
                self as *const Self as *const u8,
                dst.as_mut_ptr(),
                Self::LEN,
            );
        }
    }

    #[inline(always)]
    pub fn unpack_from_slice(src: &[u8]) -> Result<Self, HtlcError> {
        Self::validate_header(src)?;
        unsafe {
            Ok(core::ptr::read_unaligned(src.as_ptr() as *const Self))
        }
    }

    #[inline(always)]
    pub fn pack(src: Self, dst: &mut [u8]) -> Result<(), HtlcError> {
        if dst.len() < Self::LEN {
            return Err(HtlcError::InvalidAccountData);
        }
        src.pack_into_slice(dst);
        Ok(())
    }

    #[inline(always)]
    pub fn unpack(src: &[u8]) -> Result<Self, HtlcError> {
        Self::unpack_from_slice(src)
    }
}
