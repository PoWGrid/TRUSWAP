//! CPI signer seeds and shared invocation helper for Solana SBF.

#![allow(dead_code)]

use super::super::types::Account;
#[cfg(target_os = "solana")]
use core::mem::MaybeUninit;
#[cfg(target_os = "solana")]
use super::super::syscalls::sol_invoke_signed_c;
#[cfg(target_os = "solana")]
use super::super::types::{SolAccountInfo, SolAccountMeta, SolInstruction, SolSignerSeed, SolSignerSeeds};
#[cfg(not(target_os = "solana"))]
use super::super::types::{SolSignerSeed, SolSignerSeeds};

#[inline(always)]
pub fn build_signer_seeds<'a>(
    signer_seeds: Option<(&'a [u8], &'a [u8], &'a [u8])>,
    seeds: &mut [SolSignerSeed; 3],
    signers: &mut [SolSignerSeeds; 1],
) -> (*const SolSignerSeeds, u64) {
    if let Some((seed1, seed2, seed3)) = signer_seeds {
        seeds[0] = SolSignerSeed { addr: seed1.as_ptr(), len: seed1.len() as u64 };
        seeds[1] = SolSignerSeed { addr: seed2.as_ptr(), len: seed2.len() as u64 };
        seeds[2] = SolSignerSeed { addr: seed3.as_ptr(), len: seed3.len() as u64 };
        signers[0] = SolSignerSeeds { addr: seeds.as_ptr(), len: 3 };
        (signers.as_ptr(), 1)
    } else {
        (core::ptr::null(), 0)
    }
}

/// Invoke a CPI instruction with up to 3 account metas and optional 3-seed PDA signer.
#[inline(never)]
pub fn invoke_signed_raw(
    program: &Account,
    accounts: &[(&Account, bool, bool)],
    data: &[u8],
    signer_seeds: Option<(&[u8], &[u8], &[u8])>,
) -> Result<(), u64> {
    #[cfg(target_os = "solana")]
    {
        if accounts.len() > 3 {
            return Err(4);
        }

        let mut metas = MaybeUninit::<[SolAccountMeta; 3]>::uninit();
        let mut infos = MaybeUninit::<[SolAccountInfo; 4]>::uninit();
        let metas_ptr = metas.as_mut_ptr() as *mut SolAccountMeta;
        let infos_ptr = infos.as_mut_ptr() as *mut SolAccountInfo;

        unsafe {
            for i in 0..accounts.len() {
                let &(acc, is_signer, is_writable) = accounts.get_unchecked(i);
                metas_ptr.add(i).write(acc.to_meta(is_signer, is_writable));
                infos_ptr.add(i).write(acc.to_sol_info());
            }
            infos_ptr.add(accounts.len()).write(program.to_sol_info());
        }

        let ix = SolInstruction {
            program_id: program.key,
            accounts: metas_ptr,
            account_len: accounts.len() as u64,
            data: data.as_ptr(),
            data_len: data.len() as u64,
        };

        let mut seeds_buf = MaybeUninit::<[SolSignerSeed; 3]>::uninit();
        let mut signers_buf = MaybeUninit::<[SolSignerSeeds; 1]>::uninit();
        let (signers_ptr, signers_len) = if let Some((seed1, seed2, seed3)) = signer_seeds {
            unsafe {
                let sp = seeds_buf.as_mut_ptr() as *mut SolSignerSeed;
                sp.write(SolSignerSeed { addr: seed1.as_ptr(), len: seed1.len() as u64 });
                sp.add(1).write(SolSignerSeed { addr: seed2.as_ptr(), len: seed2.len() as u64 });
                sp.add(2).write(SolSignerSeed { addr: seed3.as_ptr(), len: seed3.len() as u64 });
                let sgp = signers_buf.as_mut_ptr() as *mut SolSignerSeeds;
                sgp.write(SolSignerSeeds { addr: sp, len: 3 });
                (sgp as *const SolSignerSeeds, 1u64)
            }
        } else {
            (core::ptr::null(), 0u64)
        };

        let res = unsafe {
            sol_invoke_signed_c(
                &ix as *const SolInstruction,
                infos_ptr,
                (accounts.len() + 1) as u64,
                signers_ptr,
                signers_len,
            )
        };

        if res != 0 {
            Err(res)
        } else {
            unsafe {
                for i in 0..accounts.len() {
                    let &(acc, _, is_writable) = accounts.get_unchecked(i);
                    if is_writable {
                        let updated_len = (*infos_ptr.add(i)).data_len as usize;
                        if updated_len != acc.data_len() {
                            acc.set_data_len(updated_len);
                        }
                    }
                }
            }
            Ok(())
        }
    }
    #[cfg(not(target_os = "solana"))]
    {
        let _ = (program, accounts, data, signer_seeds);
        Ok(())
    }
}
