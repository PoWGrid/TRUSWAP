//! TRUSWAP Solana HTLC Entrypoint
//!
//! Trustless Hash Time-Locked Contract (HTLC) for SPL-USDC on Solana (TRUSWAP v1.3.0).
//! Pure zero-dependency Rust native implementation.

#![cfg_attr(target_os = "solana", no_std)]
#![allow(unexpected_cfgs, clippy::missing_safety_doc)]
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

pub mod error;
pub mod instruction;
pub mod processor;
pub mod raw;
pub mod state;

#[cfg(target_os = "solana")]
#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    unsafe {
        raw::sol_panic_(b"panic".as_ptr(), 5, 0, 0);
    }
}

#[no_mangle]
pub unsafe extern "C" fn entrypoint(input: *mut u8) -> u64 {
    let mut accounts_storage = core::mem::MaybeUninit::<[raw::Account; raw::MAX_ACCOUNTS]>::uninit();
    let accounts_ref = &mut *(accounts_storage.as_mut_ptr()
        as *mut [core::mem::MaybeUninit<raw::Account>; raw::MAX_ACCOUNTS]);

    let (program_id, accounts, instruction_data) = match raw::deserialize(input, accounts_ref) {
        Ok(res) => res,
        Err(e) => return e,
    };

    match processor::Processor::process(program_id, accounts, instruction_data) {
        Ok(()) => 0,
        Err(e) => e as u64,
    }
}
