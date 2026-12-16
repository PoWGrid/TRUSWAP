//! Instruction definitions and deserialization for TRUSWAP Solana HTLC.

use crate::error::HtlcError;

#[derive(Clone, PartialEq, Eq)]
#[cfg_attr(not(target_os = "solana"), derive(Debug))]
pub enum HtlcInstruction {
    /// Initialize a new cross-chain atomic swap and deposit SPL-USDC into escrow PDA.
    InitSwap {
        swap_id: [u8; 32],
        hash160: [u8; 20],
        amount: u64,
        timelock: i64,
    },

    /// Claim SPL-USDC by revealing the preimage secret matching HASH160.
    ClaimSwap {
        swap_id: [u8; 32],
        secret: [u8; 32],
    },

    /// Refund SPL-USDC back to the sender after timelock expiration.
    RefundSwap {
        swap_id: [u8; 32],
    },

    /// Allows the designated beneficiary to cooperatively and early refund SPL-USDC back to sender.
    CooperativeRefund {
        swap_id: [u8; 32],
    },

    /// Withdraw funds held in pending withdrawal if recipient account was previously frozen.
    WithdrawPending {
        swap_id: [u8; 32],
    },
}

impl HtlcInstruction {
    #[inline(always)]
    pub fn unpack(input: &[u8]) -> Result<Self, HtlcError> {
        if input.is_empty() {
            return Err(HtlcError::InvalidInstruction);
        }
        let tag = unsafe { *input.get_unchecked(0) };
        let rest_len = input.len() - 1;
        let rest_ptr = unsafe { input.as_ptr().add(1) };

        match tag {
            0 => {
                if rest_len != 32 + 20 + 8 + 8 {
                    return Err(HtlcError::InvalidInstruction);
                }
                let mut swap_id = [0u8; 32];
                let mut hash160 = [0u8; 20];
                let mut amount_bytes = [0u8; 8];
                let mut timelock_bytes = [0u8; 8];
                unsafe {
                    core::ptr::copy_nonoverlapping(rest_ptr, swap_id.as_mut_ptr(), 32);
                    core::ptr::copy_nonoverlapping(rest_ptr.add(32), hash160.as_mut_ptr(), 20);
                    core::ptr::copy_nonoverlapping(rest_ptr.add(52), amount_bytes.as_mut_ptr(), 8);
                    core::ptr::copy_nonoverlapping(rest_ptr.add(60), timelock_bytes.as_mut_ptr(), 8);
                }
                let amount = u64::from_le_bytes(amount_bytes);
                let timelock = i64::from_le_bytes(timelock_bytes);

                Ok(Self::InitSwap {
                    swap_id,
                    hash160,
                    amount,
                    timelock,
                })
            }
            1 => {
                if rest_len != 32 + 32 {
                    return Err(HtlcError::InvalidInstruction);
                }
                let mut swap_id = [0u8; 32];
                let mut secret = [0u8; 32];
                unsafe {
                    core::ptr::copy_nonoverlapping(rest_ptr, swap_id.as_mut_ptr(), 32);
                    core::ptr::copy_nonoverlapping(rest_ptr.add(32), secret.as_mut_ptr(), 32);
                }

                Ok(Self::ClaimSwap { swap_id, secret })
            }
            2 => {
                if rest_len != 32 {
                    return Err(HtlcError::InvalidInstruction);
                }
                let mut swap_id = [0u8; 32];
                unsafe {
                    core::ptr::copy_nonoverlapping(rest_ptr, swap_id.as_mut_ptr(), 32);
                }

                Ok(Self::RefundSwap { swap_id })
            }
            3 => {
                if rest_len != 32 {
                    return Err(HtlcError::InvalidInstruction);
                }
                let mut swap_id = [0u8; 32];
                unsafe {
                    core::ptr::copy_nonoverlapping(rest_ptr, swap_id.as_mut_ptr(), 32);
                }

                Ok(Self::CooperativeRefund { swap_id })
            }
            4 => {
                if rest_len != 32 {
                    return Err(HtlcError::InvalidInstruction);
                }
                let mut swap_id = [0u8; 32];
                unsafe {
                    core::ptr::copy_nonoverlapping(rest_ptr, swap_id.as_mut_ptr(), 32);
                }

                Ok(Self::WithdrawPending { swap_id })
            }
            _ => Err(HtlcError::InvalidInstruction),
        }
    }

    #[cfg(not(target_os = "solana"))]
    #[inline(always)]
    pub fn pack_into_slice(&self, dst: &mut [u8]) -> usize {
        match self {
            Self::InitSwap {
                swap_id,
                hash160,
                amount,
                timelock,
            } => {
                dst[0] = 0;
                unsafe {
                    core::ptr::copy_nonoverlapping(swap_id.as_ptr(), dst.as_mut_ptr().add(1), 32);
                    core::ptr::copy_nonoverlapping(hash160.as_ptr(), dst.as_mut_ptr().add(33), 20);
                    core::ptr::copy_nonoverlapping(amount.to_le_bytes().as_ptr(), dst.as_mut_ptr().add(53), 8);
                    core::ptr::copy_nonoverlapping(timelock.to_le_bytes().as_ptr(), dst.as_mut_ptr().add(61), 8);
                }
                69
            }
            Self::ClaimSwap { swap_id, secret } => {
                dst[0] = 1;
                unsafe {
                    core::ptr::copy_nonoverlapping(swap_id.as_ptr(), dst.as_mut_ptr().add(1), 32);
                    core::ptr::copy_nonoverlapping(secret.as_ptr(), dst.as_mut_ptr().add(33), 32);
                }
                65
            }
            Self::RefundSwap { swap_id } => {
                dst[0] = 2;
                unsafe {
                    core::ptr::copy_nonoverlapping(swap_id.as_ptr(), dst.as_mut_ptr().add(1), 32);
                }
                33
            }
            Self::CooperativeRefund { swap_id } => {
                dst[0] = 3;
                unsafe {
                    core::ptr::copy_nonoverlapping(swap_id.as_ptr(), dst.as_mut_ptr().add(1), 32);
                }
                33
            }
            Self::WithdrawPending { swap_id } => {
                dst[0] = 4;
                unsafe {
                    core::ptr::copy_nonoverlapping(swap_id.as_ptr(), dst.as_mut_ptr().add(1), 32);
                }
                33
            }
        }
    }

    #[cfg(not(target_os = "solana"))]
    pub fn pack(&self) -> std::vec::Vec<u8> {
        let mut buf = [0u8; 128];
        let len = self.pack_into_slice(&mut buf);
        buf[..len].to_vec()
    }
}
