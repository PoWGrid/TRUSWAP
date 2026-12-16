use super::super::pda::{find_associated_token_address, find_program_address, signing_key_from_64};
use super::super::tx::{build_and_sign_legacy_tx, decode_fixed_32, SolanaIx};
use super::super::types::{
    ASSOCIATED_TOKEN_PROGRAM_ID_B58, DEFAULT_SOLANA_HTLC_CU_LIMIT,
    DEFAULT_SOLANA_PRIORITY_FEE_MICROLAMPORTS, SYSVAR_CLOCK_ID_B58, TOKEN_PROGRAM_ID_B58,
};

/// Builds and signs a ClaimSwap transaction for TRUSWAP Solana HTLC program
#[allow(clippy::too_many_arguments)]
pub fn build_and_sign_claim_swap(
    keypair_bytes: &[u8; 64],
    mint_b58: &str,
    program_id_b58: &str,
    swap_id: &[u8; 32],
    secret: &[u8; 32],
    sender_pubkey: &[u8; 32],
    recent_blockhash_b58: &str,
) -> Result<Vec<u8>, String> {
    build_and_sign_claim_swap_with_priority(
        keypair_bytes,
        mint_b58,
        program_id_b58,
        swap_id,
        secret,
        sender_pubkey,
        recent_blockhash_b58,
        DEFAULT_SOLANA_HTLC_CU_LIMIT,
        DEFAULT_SOLANA_PRIORITY_FEE_MICROLAMPORTS,
    )
}

/// Builds and signs a ClaimSwap transaction with explicit ComputeBudget priority fee parameters.
#[allow(clippy::too_many_arguments)]
pub fn build_and_sign_claim_swap_with_priority(
    keypair_bytes: &[u8; 64],
    mint_b58: &str,
    program_id_b58: &str,
    swap_id: &[u8; 32],
    secret: &[u8; 32],
    sender_pubkey: &[u8; 32],
    recent_blockhash_b58: &str,
    compute_unit_limit: u32,
    micro_lamports_per_cu: u64,
) -> Result<Vec<u8>, String> {
    if swap_id == &[0u8; 32] {
        return Err("ClaimSwap swap_id cannot be all zeroes".to_string());
    }
    if secret == &[0u8; 32] {
        return Err("ClaimSwap secret cannot be all zeroes".to_string());
    }
    if sender_pubkey == &[0u8; 32] {
        return Err("ClaimSwap sender_pubkey cannot be all zeroes".to_string());
    }
    let signing_key = signing_key_from_64(keypair_bytes)?;
    let claimer_pubkey = signing_key.verifying_key().to_bytes();
    if sender_pubkey == &claimer_pubkey {
        return Err("ClaimSwap sender_pubkey cannot match claimer pubkey".to_string());
    }
    let claimer_wallet_b58 = crate::core::keys::base58_encode(&claimer_pubkey);

    let claimer_ata_b58 = find_associated_token_address(&claimer_wallet_b58, mint_b58)?;
    let (swap_pda_b58, _bump) = find_program_address(&[b"htlc_swap", swap_id], program_id_b58)?;
    let escrow_ata_b58 = find_associated_token_address(&swap_pda_b58, mint_b58)?;

    let claimer_ata_bytes = decode_fixed_32(&claimer_ata_b58, "claimer ATA")?;
    let escrow_ata_bytes = decode_fixed_32(&escrow_ata_b58, "escrow ATA")?;
    let swap_pda_bytes = decode_fixed_32(&swap_pda_b58, "swap PDA")?;
    let mint_bytes = decode_fixed_32(mint_b58, "mint")?;
    let system_prog_bytes = [0u8; 32];
    let token_prog_bytes = decode_fixed_32(TOKEN_PROGRAM_ID_B58, "token program")?;
    let ata_prog_bytes = decode_fixed_32(ASSOCIATED_TOKEN_PROGRAM_ID_B58, "ATA program")?;
    let clock_sysvar_bytes = decode_fixed_32(SYSVAR_CLOCK_ID_B58, "clock sysvar")?;
    let htlc_prog_bytes = decode_fixed_32(program_id_b58, "HTLC program")?;
    let blockhash_bytes = decode_fixed_32(recent_blockhash_b58, "blockhash")?;

    let create_ata_ix = SolanaIx {
        program_idx: 8,
        accounts: vec![0, 1, 0, 5, 6, 7],
        data: vec![1u8], // CreateIdempotent
    };

    let mut claim_data = Vec::with_capacity(65);
    claim_data.push(1u8); // Tag 1 = ClaimSwap
    claim_data.extend_from_slice(swap_id);
    claim_data.extend_from_slice(secret);
    let claim_ix = SolanaIx {
        program_idx: 10,
        accounts: vec![0, 1, 2, 3, 7, 9, 4],
        data: claim_data,
    };

    build_and_sign_legacy_tx(
        &signing_key,
        &[claimer_ata_bytes, escrow_ata_bytes, swap_pda_bytes, *sender_pubkey],
        &[
            mint_bytes,
            system_prog_bytes,
            token_prog_bytes,
            ata_prog_bytes,
            clock_sysvar_bytes,
            htlc_prog_bytes,
        ],
        &blockhash_bytes,
        &[create_ata_ix, claim_ix],
        Some(compute_unit_limit),
        Some(micro_lamports_per_cu),
    )
}

