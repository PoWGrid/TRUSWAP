//! System program CPI helpers for Solana SBF.

#![allow(dead_code)]

use super::seeds::invoke_signed_raw;
use super::super::types::{Account, Pubkey};

#[repr(C, packed)]
struct SystemCreateAccountData {
    instruction: u32,
    lamports: u64,
    space: u64,
    owner: [u8; 32],
}

pub fn system_create_account(
    system_program: &Account,
    payer: &Account,
    new_account: &Account,
    lamports: u64,
    space: u64,
    owner: &Pubkey,
    signer_seeds: Option<(&[u8], &[u8], &[u8])>,
) -> Result<(), u64> {
    let data = SystemCreateAccountData {
        instruction: 0,
        lamports,
        space,
        owner: owner.0,
    };
    let bytes = unsafe { core::slice::from_raw_parts(&data as *const _ as *const u8, 52) };
    invoke_signed_raw(
        system_program,
        &[(payer, true, true), (new_account, true, true)],
        bytes,
        signer_seeds,
    )
}

#[repr(C, packed)]
struct SystemTransferData {
    instruction: u32,
    lamports: u64,
}

pub fn system_transfer(
    system_program: &Account,
    from: &Account,
    to: &Account,
    lamports: u64,
) -> Result<(), u64> {
    let data = SystemTransferData {
        instruction: 2,
        lamports,
    };
    let bytes = unsafe { core::slice::from_raw_parts(&data as *const _ as *const u8, 12) };
    invoke_signed_raw(
        system_program,
        &[(from, true, true), (to, false, true)],
        bytes,
        None,
    )
}

#[repr(C, packed)]
struct SystemAllocateData {
    instruction: u32,
    space: u64,
}

pub fn system_allocate(
    system_program: &Account,
    account: &Account,
    space: u64,
    signer_seeds: Option<(&[u8], &[u8], &[u8])>,
) -> Result<(), u64> {
    let data = SystemAllocateData {
        instruction: 8,
        space,
    };
    let bytes = unsafe { core::slice::from_raw_parts(&data as *const _ as *const u8, 12) };
    invoke_signed_raw(
        system_program,
        &[(account, true, true)],
        bytes,
        signer_seeds,
    )
}

#[repr(C, packed)]
struct SystemAssignData {
    instruction: u32,
    owner: [u8; 32],
}

pub fn system_assign(
    system_program: &Account,
    account: &Account,
    owner: &Pubkey,
    signer_seeds: Option<(&[u8], &[u8], &[u8])>,
) -> Result<(), u64> {
    let data = SystemAssignData {
        instruction: 1,
        owner: owner.0,
    };
    let bytes = unsafe { core::slice::from_raw_parts(&data as *const _ as *const u8, 36) };
    invoke_signed_raw(
        system_program,
        &[(account, true, true)],
        bytes,
        signer_seeds,
    )
}
