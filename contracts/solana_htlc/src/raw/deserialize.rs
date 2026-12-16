//! Zero-copy input deserialization for Solana SBF environment.

use core::mem::MaybeUninit;
use super::types::{Account, Pubkey, MAX_ACCOUNTS};

pub unsafe fn deserialize(
    input: *mut u8,
    accounts_buf: &mut [MaybeUninit<Account>; MAX_ACCOUNTS],
) -> Result<(&Pubkey, &[Account], &[u8]), u64> {
    let mut offset: usize = 0;
    let num_accounts = core::ptr::read_unaligned(input.add(offset) as *const u64) as usize;
    offset += 8;

    if num_accounts > MAX_ACCOUNTS {
        return Err(4); // ERROR_INVALID_ACCOUNT_DATA
    }

    for i in 0..num_accounts {
        let dup_info = *input.add(offset);
        offset += 1;
        if dup_info == 0xff {
            let is_signer = *input.add(offset) != 0;
            offset += 1;
            let is_writable = *input.add(offset) != 0;
            offset += 1;
            let _executable = *input.add(offset) != 0;
            offset += 1;
            offset += 4; // padding

            let key = input.add(offset) as *const Pubkey;
            offset = offset.checked_add(32).ok_or(4u64)?;
            let owner = input.add(offset) as *const Pubkey;
            offset = offset.checked_add(32).ok_or(4u64)?;
            let lamports = input.add(offset) as *mut u64;
            offset = offset.checked_add(8).ok_or(4u64)?;
            let data_len_ptr = input.add(offset) as *mut u64;
            let data_len = core::ptr::read_unaligned(data_len_ptr) as usize;
            offset = offset.checked_add(8).ok_or(4u64)?;

            let data_ptr = input.add(offset);
            let add_len = data_len.checked_add(10240).ok_or(4u64)?;
            let aligned_end = offset
                .checked_add(add_len)
                .and_then(|o| o.checked_add(7))
                .ok_or(4u64)?;
            offset = aligned_end & !7;
            let rent_epoch = core::ptr::read_unaligned(input.add(offset) as *const u64);
            offset = offset.checked_add(8).ok_or(4u64)?;

            accounts_buf.get_unchecked_mut(i).write(Account {
                key,
                is_signer,
                is_writable,
                lamports,
                data_ptr,
                data_len_ptr,
                data_len: core::cell::Cell::new(data_len),
                owner,
                rent_epoch,
            });
        } else {
            let dup_idx = dup_info as usize;
            if dup_idx >= i {
                return Err(4);
            }
            offset = offset.checked_add(7).ok_or(4u64)?; // padding
            let cloned = accounts_buf.get_unchecked(dup_idx).assume_init_ref().clone();
            accounts_buf.get_unchecked_mut(i).write(cloned);
        }
    }

    let instruction_data_len = core::ptr::read_unaligned(input.add(offset) as *const u64) as usize;
    offset = offset.checked_add(8).ok_or(4u64)?;
    let next_offset = offset.checked_add(instruction_data_len).ok_or(4u64)?;
    let instruction_data = core::slice::from_raw_parts(input.add(offset), instruction_data_len);
    offset = next_offset;

    let program_id = &*(input.add(offset) as *const Pubkey);
    let accounts = core::slice::from_raw_parts(accounts_buf.as_ptr() as *const Account, num_accounts);

    Ok((program_id, accounts, instruction_data))
}

