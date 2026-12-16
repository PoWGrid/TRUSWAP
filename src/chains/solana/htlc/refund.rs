use super::super::pda::{find_associated_token_address, find_program_address, signing_key_from_64};
use super::super::tx::{build_and_sign_legacy_tx, decode_fixed_32, SolanaIx};
use super::super::types::{
    ASSOCIATED_TOKEN_PROGRAM_ID_B58, DEFAULT_SOLANA_HTLC_CU_LIMIT,
    DEFAULT_SOLANA_PRIORITY_FEE_MICROLAMPORTS, SYSVAR_CLOCK_ID_B58, TOKEN_PROGRAM_ID_B58,
};

/// Builds and signs a RefundSwap transaction for TRUSWAP Solana HTLC program
pub fn build_and_sign_refund_swap(
    keypair_bytes: &[u8; 64],
    mint_b58: &str,
    program_id_b58: &str,
    swap_id: &[u8; 32],
    recent_blockhash_b58: &str,
) -> Result<Vec<u8>, String> {
    build_and_sign_refund_swap_with_priority(
        keypair_bytes,
        mint_b58,
        program_id_b58,
        swap_id,
        recent_blockhash_b58,
        DEFAULT_SOLANA_HTLC_CU_LIMIT,
        DEFAULT_SOLANA_PRIORITY_FEE_MICROLAMPORTS,
    )
}

/// Builds and signs a RefundSwap transaction with explicit ComputeBudget priority fee parameters.
pub fn build_and_sign_refund_swap_with_priority(
    keypair_bytes: &[u8; 64],
    mint_b58: &str,
    program_id_b58: &str,
    swap_id: &[u8; 32],
    recent_blockhash_b58: &str,
    compute_unit_limit: u32,
    micro_lamports_per_cu: u64,
) -> Result<Vec<u8>, String> {
    if swap_id == &[0u8; 32] {
        return Err("RefundSwap swap_id cannot be all zeroes".to_string());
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
    let mint_bytes = decode_fixed_32(mint_b58, "mint")?;
    let system_prog_bytes = [0u8; 32];
    let token_prog_bytes = decode_fixed_32(TOKEN_PROGRAM_ID_B58, "token program")?;
    let ata_prog_bytes = decode_fixed_32(ASSOCIATED_TOKEN_PROGRAM_ID_B58, "ATA program")?;
    let clock_sysvar_bytes = decode_fixed_32(SYSVAR_CLOCK_ID_B58, "clock sysvar")?;
    let htlc_prog_bytes = decode_fixed_32(program_id_b58, "HTLC program")?;
    let blockhash_bytes = decode_fixed_32(recent_blockhash_b58, "blockhash")?;

    let create_ata_ix = SolanaIx {
        program_idx: 7,
        accounts: vec![0, 1, 0, 4, 5, 6],
        data: vec![1u8], // CreateIdempotent
    };

    let mut refund_data = Vec::with_capacity(33);
    refund_data.push(2u8); // Tag 2 = RefundSwap
    refund_data.extend_from_slice(swap_id);
    let refund_ix = SolanaIx {
        program_idx: 9,
        accounts: vec![0, 1, 2, 3, 6, 8],
        data: refund_data,
    };

    build_and_sign_legacy_tx(
        &signing_key,
        &[sender_ata_bytes, escrow_ata_bytes, swap_pda_bytes],
        &[
            mint_bytes,
            system_prog_bytes,
            token_prog_bytes,
            ata_prog_bytes,
            clock_sysvar_bytes,
            htlc_prog_bytes,
        ],
        &blockhash_bytes,
        &[create_ata_ix, refund_ix],
        Some(compute_unit_limit),
        Some(micro_lamports_per_cu),
    )
}
