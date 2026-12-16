//! Low-level Solana SBF syscall interfaces.

use super::types::Pubkey;
#[cfg(target_os = "solana")]
use super::types::{SolAccountInfo, SolInstruction, SolSignerSeeds};

#[cfg(any(all(target_os = "solana", target_feature = "static-syscalls"), test))]
const fn murmur3_32(buf: &[u8], seed: u32) -> u32 {
    const fn pre_mix(b: [u8; 4]) -> u32 {
        u32::from_le_bytes(b)
            .wrapping_mul(0xcc9e_2d51)
            .rotate_left(15)
            .wrapping_mul(0x1b87_3593)
    }

    let mut hash = seed;
    let mut i = 0;
    while i < buf.len() / 4 {
        let chunk = [buf[i * 4], buf[i * 4 + 1], buf[i * 4 + 2], buf[i * 4 + 3]];
        hash ^= pre_mix(chunk);
        hash = hash.rotate_left(13);
        hash = hash.wrapping_mul(5).wrapping_add(0xe654_6b64);
        i += 1;
    }

    match buf.len() % 4 {
        0 => {}
        1 => hash ^= pre_mix([buf[i * 4], 0, 0, 0]),
        2 => hash ^= pre_mix([buf[i * 4], buf[i * 4 + 1], 0, 0]),
        3 => hash ^= pre_mix([buf[i * 4], buf[i * 4 + 1], buf[i * 4 + 2], 0]),
        _ => {}
    }

    hash ^= buf.len() as u32;
    hash ^= hash.wrapping_shr(16);
    hash = hash.wrapping_mul(0x85eb_ca6b);
    hash ^= hash.wrapping_shr(13);
    hash = hash.wrapping_mul(0xc2b2_ae35);
    hash ^= hash.wrapping_shr(16);
    hash
}

#[cfg(all(target_os = "solana", target_feature = "static-syscalls"))]
const fn sys_hash(name: &str) -> usize {
    murmur3_32(name.as_bytes(), 0) as usize
}

/// Defines a Solana runtime syscall using SIMD-0178 static Murmur3-32 call targets on SBPFv3+
/// (`target_feature = "static-syscalls"`) and classic dynamic `extern "C"` linkage on SBPFv0-v2.
#[cfg(all(target_os = "solana", target_feature = "static-syscalls"))]
macro_rules! define_solana_syscall {
    (fn $name:ident($($arg:ident: $typ:ty),* $(,)?) -> $ret:ty) => {
        #[inline]
        pub unsafe fn $name($($arg: $typ),*) -> $ret {
            #[repr(usize)]
            enum Syscall {
                Code = sys_hash(stringify!($name)),
            }
            let syscall: extern "C" fn($($arg: $typ),*) -> $ret =
                core::mem::transmute(Syscall::Code);
            syscall($($arg),*)
        }
    };
    (fn $name:ident($($arg:ident: $typ:ty),* $(,)?)) => {
        define_solana_syscall!(fn $name($($arg: $typ),*) -> ());
    };
}

#[cfg(all(target_os = "solana", not(target_feature = "static-syscalls")))]
macro_rules! define_solana_syscall {
    (fn $name:ident($($arg:ident: $typ:ty),* $(,)?) -> $ret:ty) => {
        extern "C" {
            pub fn $name($($arg: $typ),*) -> $ret;
        }
    };
    (fn $name:ident($($arg:ident: $typ:ty),* $(,)?)) => {
        extern "C" {
            pub fn $name($($arg: $typ),*);
        }
    };
}

#[cfg(target_os = "solana")]
define_solana_syscall!(fn sol_log_(message: *const u8, len: u64));
#[cfg(target_os = "solana")]
define_solana_syscall!(fn sol_panic_(file: *const u8, len: u64, line: u64, column: u64) -> !);
#[cfg(target_os = "solana")]
define_solana_syscall!(fn sol_sha256(bytes: *const u8, num_bytes: u64, result: *mut u8) -> u64);
#[cfg(target_os = "solana")]
define_solana_syscall!(fn sol_invoke_signed_c(
    instruction: *const SolInstruction,
    account_infos: *const SolAccountInfo,
    account_infos_len: u64,
    signers_seeds: *const SolSignerSeeds,
    signers_seeds_len: u64,
) -> u64);
#[cfg(target_os = "solana")]
define_solana_syscall!(fn sol_try_find_program_address(
    seeds: *const u8,
    num_seeds: u64,
    program_id: *const u8,
    program_address: *mut u8,
    bump_seed: *mut u8,
) -> u64);

#[inline(always)]
pub fn log(msg: &str) {
    #[cfg(target_os = "solana")]
    unsafe {
        sol_log_(msg.as_ptr(), msg.len() as u64);
    }
    #[cfg(not(target_os = "solana"))]
    {
        let _ = msg;
    }
}

pub fn sha256_syscall(data: &[u8]) -> [u8; 32] {
    #[allow(unused_mut)]
    let mut out = [0u8; 32];
    #[cfg(target_os = "solana")]
    unsafe {
        let slices = [data];
        sol_sha256(slices.as_ptr() as *const u8, 1, out.as_mut_ptr());
    }
    #[cfg(all(not(target_os = "solana"), test))]
    {
        use sha2::Digest;
        let mut hasher = sha2::Sha256::new();
        hasher.update(data);
        out.copy_from_slice(&hasher.finalize());
    }
    #[cfg(all(not(target_os = "solana"), not(test)))]
    {
        let _ = data;
    }
    out
}

pub fn try_find_program_address(
    seeds: &[&[u8]],
    program_id: &Pubkey,
) -> Option<(Pubkey, u8)> {
    #[cfg(target_os = "solana")]
    {
        let mut bytes = [0u8; 32];
        let mut bump_seed = 255u8;
        let result = unsafe {
            sol_try_find_program_address(
                seeds.as_ptr() as *const _ as *const u8,
                seeds.len() as u64,
                program_id.as_ref().as_ptr(),
                bytes.as_mut_ptr(),
                &mut bump_seed as *mut u8,
            )
        };
        if result == 0 {
            Some((Pubkey(bytes), bump_seed))
        } else {
            None
        }
    }
    #[cfg(all(not(target_os = "solana"), test))]
    {
        use sha2::Digest;
        let mut hasher = sha2::Sha256::new();
        for seed in seeds {
            hasher.update(seed);
        }
        hasher.update(program_id.as_ref());
        hasher.update(b"ProgramDerivedAddress");
        let mut bytes: [u8; 32] = hasher.finalize().into();
        if bytes == [0u8; 32] {
            bytes[0] |= 1;
        }
        Some((Pubkey(bytes), 254))
    }
    #[cfg(all(not(target_os = "solana"), not(test)))]
    {
        let _ = seeds;
        let _ = program_id;
        Some((Pubkey([1u8; 32]), 254))
    }
}

pub fn derive_associated_token_address(
    wallet: &Pubkey,
    token_program_id: &Pubkey,
    mint: &Pubkey,
) -> Option<Pubkey> {
    try_find_program_address(
        &[wallet.as_ref(), token_program_id.as_ref(), mint.as_ref()],
        &super::types::ASSOCIATED_TOKEN_PROGRAM_ID,
    )
    .map(|(ata, _)| ata)
}

#[cfg(test)]
mod tests {
    use super::murmur3_32;

    #[test]
    fn test_static_syscall_murmur3_hashes_match_solana_runtime() {
        assert_eq!(murmur3_32(b"sol_log_", 0), 0x2075_59bd);
        assert_eq!(murmur3_32(b"sol_panic_", 0), 0x6860_93bb);
        assert_eq!(murmur3_32(b"sol_sha256", 0), 0x11f4_9d86);
        assert_eq!(murmur3_32(b"sol_invoke_signed_c", 0), 0xa22b_9c85);
        assert_eq!(murmur3_32(b"sol_try_find_program_address", 0), 0x4850_4a38);
    }
}
