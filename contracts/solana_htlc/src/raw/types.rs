//! Low-level Solana SBF runtime types and memory representations.

#![allow(dead_code, clippy::mut_from_ref, clippy::missing_safety_doc, clippy::needless_lifetimes)]

/// 32-byte public key representation
#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(not(target_os = "solana"), derive(Debug))]
pub struct Pubkey(pub [u8; 32]);

impl Pubkey {
    pub const fn new_from_array(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub fn to_bytes(&self) -> [u8; 32] {
        self.0
    }

    #[cfg(not(target_os = "solana"))]
    pub fn new_unique() -> Self {
        use core::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(1);
        let val = COUNTER.fetch_add(1, Ordering::Relaxed);
        let mut bytes = [0u8; 32];
        bytes[0..8].copy_from_slice(&val.to_le_bytes());
        Self(bytes)
    }
}

impl AsRef<[u8]> for Pubkey {
    #[inline(always)]
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl AsMut<[u8]> for Pubkey {
    #[inline(always)]
    fn as_mut(&mut self) -> &mut [u8] {
        &mut self.0
    }
}

impl From<[u8; 32]> for Pubkey {
    #[inline(always)]
    fn from(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }
}

impl From<Pubkey> for [u8; 32] {
    #[inline(always)]
    fn from(p: Pubkey) -> Self {
        p.0
    }
}

/// Zero-copy account reference parsed directly from Solana BPF input buffer.
#[derive(Clone)]
pub struct Account {
    pub key: *const Pubkey,
    pub is_signer: bool,
    pub is_writable: bool,
    pub lamports: *mut u64,
    pub data_ptr: *mut u8,
    pub data_len_ptr: *mut u64,
    pub data_len: core::cell::Cell<usize>,
    pub owner: *const Pubkey,
    pub rent_epoch: u64,
}

impl Account {
    #[inline(always)]
    pub fn key(&self) -> &Pubkey {
        unsafe { &*self.key }
    }

    #[inline(always)]
    pub fn lamports(&self) -> u64 {
        unsafe { *self.lamports }
    }

    #[inline(always)]
    pub fn owner(&self) -> &Pubkey {
        unsafe { &*self.owner }
    }

    #[inline(always)]
    pub fn data_len(&self) -> usize {
        if self.data_ptr.is_null() {
            0
        } else {
            self.data_len.get()
        }
    }

    #[inline(always)]
    pub fn set_data_len(&self, len: usize) {
        self.data_len.set(len);
        if !self.data_len_ptr.is_null() {
            unsafe {
                core::ptr::write_unaligned(self.data_len_ptr, len as u64);
            }
        }
    }

    #[inline(always)]
    pub fn data(&self) -> &[u8] {
        if self.data_ptr.is_null() {
            &[]
        } else {
            unsafe { core::slice::from_raw_parts(self.data_ptr, self.data_len()) }
        }
    }

    #[inline(always)]
    pub fn data_mut(&self) -> &mut [u8] {
        if self.data_ptr.is_null() {
            &mut []
        } else {
            unsafe { core::slice::from_raw_parts_mut(self.data_ptr, self.data_len()) }
        }
    }

    #[inline(always)]
    pub fn to_meta(&self, is_signer: bool, is_writable: bool) -> SolAccountMeta {
        SolAccountMeta {
            pubkey: self.key,
            is_writable,
            is_signer,
        }
    }

    #[inline(always)]
    pub fn to_sol_info(&self) -> SolAccountInfo {
        SolAccountInfo {
            key: self.key,
            lamports: self.lamports,
            data_len: self.data_len() as u64,
            data: self.data_ptr,
            owner: self.owner,
            rent_epoch: self.rent_epoch,
            is_signer: self.is_signer,
            is_writable: self.is_writable,
            executable: false,
        }
    }
}

#[repr(C)]
pub struct SolAccountMeta {
    pub pubkey: *const Pubkey,
    pub is_writable: bool,
    pub is_signer: bool,
}

#[repr(C)]
pub struct SolInstruction {
    pub program_id: *const Pubkey,
    pub accounts: *const SolAccountMeta,
    pub account_len: u64,
    pub data: *const u8,
    pub data_len: u64,
}

#[repr(C)]
pub struct SolAccountInfo {
    pub key: *const Pubkey,
    pub lamports: *mut u64,
    pub data_len: u64,
    pub data: *mut u8,
    pub owner: *const Pubkey,
    pub rent_epoch: u64,
    pub is_signer: bool,
    pub is_writable: bool,
    pub executable: bool,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SolSignerSeed {
    pub addr: *const u8,
    pub len: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SolSignerSeeds {
    pub addr: *const SolSignerSeed,
    pub len: u64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SolBytes {
    pub addr: *const u8,
    pub len: u64,
}

pub const MAX_ACCOUNTS: usize = 16;
pub const DUMMY_PUBKEY: Pubkey = Pubkey([0u8; 32]);
pub const SYSTEM_PROGRAM_ID: Pubkey = Pubkey([0u8; 32]);
pub const SYSVAR_PROGRAM_ID: Pubkey = Pubkey([
    6, 167, 213, 23, 24, 117, 247, 41, 199, 61, 147, 64, 143, 33, 97, 32, 6, 126, 216, 140,
    118, 224, 140, 40, 127, 193, 148, 96, 0, 0, 0, 0,
]);
pub const SYSVAR_CLOCK_ID: Pubkey = Pubkey([
    6, 167, 213, 23, 24, 199, 116, 201, 40, 86, 99, 152, 105, 29, 94, 182, 139, 94, 184, 163,
    155, 75, 109, 92, 115, 85, 91, 33, 0, 0, 0, 0,
]);
pub const SPL_TOKEN_PROGRAM_ID: Pubkey = Pubkey([
    6, 221, 246, 225, 215, 101, 161, 147, 217, 203, 225, 70, 206, 235, 121, 172, 28, 180, 133,
    237, 95, 91, 55, 145, 58, 140, 245, 133, 126, 255, 0, 169,
]);
pub const ASSOCIATED_TOKEN_PROGRAM_ID: Pubkey = Pubkey([
    140, 151, 37, 143, 78, 36, 137, 241, 187, 61, 16, 41, 20, 142, 13, 131, 11, 90, 19, 153,
    218, 255, 16, 132, 4, 142, 123, 216, 219, 233, 248, 89,
]);
pub const HASH160_ZERO_SECRET: [u8; 20] = [
    0xb8, 0xbc, 0xb0, 0x7f, 0x63, 0x44, 0xb4, 0x2a, 0xb0, 0x42, 0x50, 0xc8, 0x6a, 0x6e, 0x8b,
    0x75, 0xd3, 0xfd, 0xbb, 0xc6,
];
pub const USDC_MINT_MAINNET: Pubkey = Pubkey([
    198, 250, 122, 243, 190, 219, 173, 58, 61, 101, 243, 106, 171, 201, 116, 49, 177, 187, 228,
    194, 210, 246, 224, 228, 124, 166, 2, 3, 69, 47, 93, 97,
]);
pub const USDC_MINT_DEVNET: Pubkey = Pubkey([
    59, 68, 44, 179, 145, 33, 87, 241, 58, 147, 61, 1, 52, 40, 45, 3, 43, 95, 254, 205, 1,
    162, 219, 241, 183, 121, 6, 8, 223, 0, 46, 167,
]);

