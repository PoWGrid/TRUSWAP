use super::super::pda::{find_associated_token_address, find_program_address, signing_key_from_64};
use super::super::tx::{build_and_sign_legacy_tx, decode_fixed_32, SolanaIx};
use super::super::types::{
    ASSOCIATED_TOKEN_PROGRAM_ID_B58, DEFAULT_SOLANA_HTLC_CU_LIMIT,
    DEFAULT_SOLANA_PRIORITY_FEE_MICROLAMPORTS, TOKEN_PROGRAM_ID_B58,
};

/// Builds and signs a WithdrawPending transaction for TRUSWAP Solana HTLC program
pub fn build_and_sign_withdraw_pending(
    keypair_bytes: &[u8; 64],
    mint_b58: &str,
    program_id_b58: &str,
    swap_id: &[u8; 32],
    sender_pubkey: &[u8; 32],
    recent_blockhash_b58: &str,
) -> Result<Vec<u8>, String> {
    build_and_sign_withdraw_pending_with_priority(
        keypair_bytes,
        mint_b58,
        program_id_b58,
        swap_id,
        sender_pubkey,
        recent_blockhash_b58,
        DEFAULT_SOLANA_HTLC_CU_LIMIT,
        DEFAULT_SOLANA_PRIORITY_FEE_MICROLAMPORTS,
    )
}

/// Builds and signs a WithdrawPending transaction with explicit ComputeBudget priority fee parameters.
#[allow(clippy::too_many_arguments)]
pub fn build_and_sign_withdraw_pending_with_priority(
    keypair_bytes: &[u8; 64],
    mint_b58: &str,
    program_id_b58: &str,
    swap_id: &[u8; 32],
    sender_pubkey: &[u8; 32],
    recent_blockhash_b58: &str,
    compute_unit_limit: u32,
    micro_lamports_per_cu: u64,
) -> Result<Vec<u8>, String> {
    if swap_id == &[0u8; 32] {
        return Err("WithdrawPending swap_id cannot be all zeroes".to_string());
    }
    if sender_pubkey == &[0u8; 32] {
        return Err("WithdrawPending sender_pubkey cannot be all zeroes".to_string());
    }
    let signing_key = signing_key_from_64(keypair_bytes)?;
    let beneficiary_pubkey = signing_key.verifying_key().to_bytes();
    let beneficiary_wallet_b58 = crate::core::keys::base58_encode(&beneficiary_pubkey);

    let beneficiary_ata_b58 = find_associated_token_address(&beneficiary_wallet_b58, mint_b58)?;
    let (swap_pda_b58, _bump) = find_program_address(&[b"htlc_swap", swap_id], program_id_b58)?;
    let escrow_ata_b58 = find_associated_token_address(&swap_pda_b58, mint_b58)?;

    let beneficiary_ata_bytes = decode_fixed_32(&beneficiary_ata_b58, "beneficiary ATA")?;
    let escrow_ata_bytes = decode_fixed_32(&escrow_ata_b58, "escrow ATA")?;
    let swap_pda_bytes = decode_fixed_32(&swap_pda_b58, "swap PDA")?;
    let mint_bytes = decode_fixed_32(mint_b58, "mint")?;
    let system_prog_bytes = [0u8; 32];
    let token_prog_bytes = decode_fixed_32(TOKEN_PROGRAM_ID_B58, "token program")?;
    let ata_prog_bytes = decode_fixed_32(ASSOCIATED_TOKEN_PROGRAM_ID_B58, "ATA program")?;
    let htlc_prog_bytes = decode_fixed_32(program_id_b58, "HTLC program")?;
    let blockhash_bytes = decode_fixed_32(recent_blockhash_b58, "blockhash")?;

    let is_sender_beneficiary = sender_pubkey == &beneficiary_pubkey;
    let mut writable = vec![beneficiary_ata_bytes, escrow_ata_bytes, swap_pda_bytes];
    let (ata_prog_idx, htlc_prog_idx, token_prog_idx, rent_dest_idx, mint_idx, sys_prog_idx) =
        if !is_sender_beneficiary {
            writable.push(*sender_pubkey);
            (8u8, 9u8, 7u8, 4u8, 5u8, 6u8)
        } else {
            (7u8, 8u8, 6u8, 0u8, 4u8, 5u8)
        };

    let create_ata_ix = SolanaIx {
        program_idx: ata_prog_idx,
        accounts: vec![0, 1, 0, mint_idx, sys_prog_idx, token_prog_idx],
        data: vec![1u8], // CreateIdempotent
    };
    let mut withdraw_data = Vec::with_capacity(33);
    withdraw_data.push(4u8); // Tag 4 = WithdrawPending
    withdraw_data.extend_from_slice(swap_id);
    let withdraw_ix = SolanaIx {
        program_idx: htlc_prog_idx,
        accounts: vec![0, 1, 2, 3, token_prog_idx, rent_dest_idx],
        data: withdraw_data,
    };

    build_and_sign_legacy_tx(
        &signing_key,
        &writable,
        &[
            mint_bytes,
            system_prog_bytes,
            token_prog_bytes,
            ata_prog_bytes,
            htlc_prog_bytes,
        ],
        &blockhash_bytes,
        &[create_ata_ix, withdraw_ix],
        Some(compute_unit_limit),
        Some(micro_lamports_per_cu),
    )
}

