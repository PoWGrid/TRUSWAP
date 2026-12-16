use super::super::pda::{find_associated_token_address, find_program_address, signing_key_from_64};
use super::super::tx::{build_and_sign_legacy_tx, decode_fixed_32, SolanaIx};
use super::super::types::{
    ASSOCIATED_TOKEN_PROGRAM_ID_B58, DEFAULT_SOLANA_HTLC_CU_LIMIT,
    DEFAULT_SOLANA_PRIORITY_FEE_MICROLAMPORTS, SYSVAR_CLOCK_ID_B58, TOKEN_PROGRAM_ID_B58,
};

/// Builds and signs an InitSwap transaction for TRUSWAP Solana HTLC program
#[allow(clippy::too_many_arguments)]
pub fn build_and_sign_init_swap(
    keypair_bytes: &[u8; 64],
    recipient_wallet_b58: &str,
    mint_b58: &str,
    program_id_b58: &str,
    swap_id: &[u8; 32],
    hash160: &[u8; 20],
    amount_raw: u64,
    timelock: i64,
    recent_blockhash_b58: &str,
) -> Result<Vec<u8>, String> {
    build_and_sign_init_swap_with_priority(
        keypair_bytes,
        recipient_wallet_b58,
        mint_b58,
        program_id_b58,
        swap_id,
        hash160,
        amount_raw,
        timelock,
        recent_blockhash_b58,
        DEFAULT_SOLANA_HTLC_CU_LIMIT,
        DEFAULT_SOLANA_PRIORITY_FEE_MICROLAMPORTS,
    )
}

/// Builds and signs an InitSwap transaction with explicit ComputeBudget priority fee parameters.
#[allow(clippy::too_many_arguments)]
pub fn build_and_sign_init_swap_with_priority(
    keypair_bytes: &[u8; 64],
    recipient_wallet_b58: &str,
    mint_b58: &str,
    program_id_b58: &str,
    swap_id: &[u8; 32],
    hash160: &[u8; 20],
    amount_raw: u64,
    timelock: i64,
    recent_blockhash_b58: &str,
    compute_unit_limit: u32,
    micro_lamports_per_cu: u64,
) -> Result<Vec<u8>, String> {
    if amount_raw == 0 {
        return Err("InitSwap amount must be greater than 0".to_string());
    }
    if swap_id == &[0u8; 32] {
        return Err("InitSwap swap_id cannot be all zeroes".to_string());
    }
    if !crate::core::keys::is_valid_swap_hash160(hash160) {
        return Err("InitSwap hash160 cannot be all zeroes or HASH160(0)".to_string());
    }
    let signing_key = signing_key_from_64(keypair_bytes)?;
    let sender_pubkey = signing_key.verifying_key().to_bytes();
    let sender_wallet_b58 = crate::core::keys::base58_encode(&sender_pubkey);

    let sender_ata_b58 = find_associated_token_address(&sender_wallet_b58, mint_b58)?;
    let (swap_pda_b58, _bump) = find_program_address(&[b"htlc_swap", swap_id], program_id_b58)?;
    let escrow_ata_b58 = find_associated_token_address(&swap_pda_b58, mint_b58)?;

    let sender_ata_bytes = decode_fixed_32(&sender_ata_b58, "sender ATA")?;
    let escrow_ata_bytes = decode_fixed_32(&escrow_ata_b58, "escrow ATA")?;
    let swap_pda_bytes = decode_fixed_32(&swap_pda_b58, "swap PDA")?;
    let recipient_bytes = decode_fixed_32(recipient_wallet_b58, "recipient wallet")?;
    let mint_bytes = decode_fixed_32(mint_b58, "mint")?;
    let system_prog_bytes = [0u8; 32];
    let token_prog_bytes = decode_fixed_32(TOKEN_PROGRAM_ID_B58, "token program")?;
    let ata_prog_bytes = decode_fixed_32(ASSOCIATED_TOKEN_PROGRAM_ID_B58, "ATA program")?;
    let clock_sysvar_bytes = decode_fixed_32(SYSVAR_CLOCK_ID_B58, "clock sysvar")?;
    let htlc_prog_bytes = decode_fixed_32(program_id_b58, "HTLC program")?;
    let blockhash_bytes = decode_fixed_32(recent_blockhash_b58, "blockhash")?;

    if recipient_bytes == sender_pubkey {
        return Err("InitSwap recipient cannot be the sender".to_string());
    }
    if recipient_bytes == htlc_prog_bytes {
        return Err("InitSwap recipient cannot be the HTLC program".to_string());
    }

    let create_ata_ix = SolanaIx {
        program_idx: 8,
        accounts: vec![0, 2, 3, 5, 6, 7],
        data: vec![1u8], // CreateIdempotent
    };

    let mut init_data = Vec::with_capacity(69);
    init_data.push(0u8); // Tag 0 = InitSwap
    init_data.extend_from_slice(swap_id);
    init_data.extend_from_slice(hash160);
    init_data.extend_from_slice(&amount_raw.to_le_bytes());
    init_data.extend_from_slice(&timelock.to_le_bytes());
    let init_ix = SolanaIx {
        program_idx: 10,
        accounts: vec![0, 4, 1, 2, 3, 5, 7, 6, 9],
        data: init_data,
    };

    build_and_sign_legacy_tx(
        &signing_key,
        &[sender_ata_bytes, escrow_ata_bytes, swap_pda_bytes],
        &[
            recipient_bytes,
            mint_bytes,
            system_prog_bytes,
            token_prog_bytes,
            ata_prog_bytes,
            clock_sysvar_bytes,
            htlc_prog_bytes,
        ],
        &blockhash_bytes,
        &[create_ata_ix, init_ix],
        Some(compute_unit_limit),
        Some(micro_lamports_per_cu),
    )
}

