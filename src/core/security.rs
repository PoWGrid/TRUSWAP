//! In-memory and process protection for TRUSWAP.
//! Enforces non-dumpable memory, anti-ptrace, mlock, and zeroize-on-drop.

#[cfg(any(target_os = "linux", target_os = "android"))]
use std::os::raw::c_void;

/// Enforces anti-debugging and anti-dumping policies at the process level.
/// Prevents /proc/$PID/mem inspection and core dumps.
pub fn init_process_security() {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    unsafe {
        // PR_SET_DUMPABLE = 0 prevents ptrace attaching and core dumps by unprivileged processes
        let _ = libc::prctl(libc::PR_SET_DUMPABLE, 0);
    }
}

/// Locks memory in physical RAM to prevent OS swapping to disk (swap / pagefile).
///
/// # Safety
/// If `ptr` is non-null, `[ptr, ptr + len)` must point to a valid readable allocation for the
/// duration of the call.
pub unsafe fn lock_memory(ptr: *const u8, len: usize) {
    if ptr.is_null() || len == 0 {
        return;
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    unsafe {
        let _ = libc::mlock(ptr as *const c_void, len);
        // MADV_DONTDUMP excludes memory range from core dumps (Linux 3.4+ / Android)
        let _ = libc::madvise(ptr as *mut c_void, len, libc::MADV_DONTDUMP);
    }
    #[cfg(target_os = "windows")]
    unsafe {
        extern "system" {
            fn VirtualLock(lpAddress: *const u8, dwSize: usize) -> i32;
        }
        let _ = VirtualLock(ptr, len);
    }
}

/// Unlocks memory previously locked by `lock_memory`.
///
/// # Safety
/// If `ptr` is non-null, `[ptr, ptr + len)` must point to a valid readable allocation for the
/// duration of the call.
pub unsafe fn unlock_memory(ptr: *const u8, len: usize) {
    if ptr.is_null() || len == 0 {
        return;
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    unsafe {
        let _ = libc::munlock(ptr as *const c_void, len);
    }
    #[cfg(target_os = "windows")]
    unsafe {
        extern "system" {
            fn VirtualUnlock(lpAddress: *const u8, dwSize: usize) -> i32;
        }
        let _ = VirtualUnlock(ptr, len);
    }
}

/// Constant-time volatile zeroing of sensitive buffers.
pub fn secure_zero(slice: &mut [u8]) {
    for byte in slice.iter_mut() {
        unsafe {
            std::ptr::write_volatile(byte, 0);
        }
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

#[cfg(test)]
mod tests {
    use super::*;

    const MASKED_MULTIBLOCK_VECTOR: [u8; 131] = [
        0x6d, 0x64, 0x46, 0x67, 0xb3, 0xea, 0x61, 0xa3, 0x95, 0x86, 0x10, 0xf9,
        0x9e, 0xe8, 0xc7, 0xb5, 0x9b, 0x8f, 0xe2, 0x93, 0x2b, 0xaf, 0x5d, 0x67,
        0xe9, 0xf0, 0x71, 0x27, 0x86, 0x84, 0x58, 0x0f, 0x60, 0x96, 0x43, 0xb9,
        0x0e, 0x44, 0xc3, 0xd1, 0x68, 0x90, 0x94, 0x82, 0x67, 0x28, 0xd8, 0xac,
        0x18, 0xba, 0x5d, 0xc2, 0x07, 0xcf, 0xb4, 0x9d, 0x00, 0x83, 0xaf, 0x64,
        0xfa, 0x8a, 0x9a, 0xd2, 0x4b, 0xaa, 0x18, 0xee, 0x07, 0xb2, 0x5f, 0x94,
        0x9a, 0x44, 0xc0, 0xbb, 0x3c, 0x42, 0xa4, 0xa0, 0x79, 0x50, 0x23, 0x15,
        0x01, 0x78, 0xa3, 0xb6, 0x3d, 0x25, 0x22, 0x9f, 0x16, 0x6c, 0x5c, 0x02,
        0xbd, 0xd5, 0xdb, 0x46, 0x87, 0x09, 0x8f, 0xc7, 0xb5, 0x8a, 0xc7, 0x59,
        0x1f, 0xab, 0x55, 0x88, 0x97, 0x95, 0x56, 0x8e, 0x96, 0x66, 0x4e, 0xd5,
        0x58, 0x42, 0x26, 0xc4, 0x4a, 0xfc, 0x4e, 0x0f, 0x8b, 0x3a, 0x2f,
    ];

    const EXPECTED_VECTOR_HASH160: [u8; 20] = [
        0x1d, 0x54, 0x35, 0x0c, 0xa4, 0x22, 0x63, 0x6c, 0x88, 0x34,
        0x8c, 0x90, 0xd3, 0xff, 0xc9, 0xd3, 0x9b, 0x24, 0xc4, 0xc9,
    ];

    #[test]
    fn test_secure_zero_and_multiblock_hash160_vector() {
        let mut buf = MASKED_MULTIBLOCK_VECTOR;
        unsafe { lock_memory(buf.as_ptr(), buf.len()) };

        let mut seed = [0u8; 24];
        seed[..23].copy_from_slice(b"TRUSWAP-V1-AUDIT-VECTOR");
        for blk in 0..buf.len().div_ceil(32) {
            seed[23] = blk as u8;
            let stream = crate::core::keys::sha256(&seed);
            let start = blk * 32;
            let end = (start + 32).min(buf.len());
            for (i, b) in buf[start..end].iter_mut().enumerate() {
                *b ^= stream[i];
            }
        }

        assert_eq!(crate::core::keys::hash160(&buf), EXPECTED_VECTOR_HASH160);
        secure_zero(&mut buf);
        unsafe { unlock_memory(buf.as_ptr(), buf.len()) };
        assert_eq!(buf, [0u8; 131]);
    }
}


