use ed25519_dalek::Signer;
use super::pda::{decode_nonzero_32, signing_key_from_64};
use super::types::{
    ASSOCIATED_TOKEN_PROGRAM_ID_B58, COMPUTE_BUDGET_PROGRAM_ID_B58,
    DEFAULT_SOLANA_PRIORITY_FEE_MICROLAMPORTS, DEFAULT_SOLANA_TRANSFER_CU_LIMIT,
    TOKEN_PROGRAM_ID_B58,
};

#[derive(Debug, Clone)]
pub(crate) struct SolanaIx {
    pub program_idx: u8,
    pub accounts: Vec<u8>,
    pub data: Vec<u8>,
}

fn push_compact_u16(buf: &mut Vec<u8>, mut val: usize) {
    loop {
        let mut byte = (val & 0x7f) as u8;
        val >>= 7;
        if val != 0 {
            byte |= 0x80;
        }
        buf.push(byte);
        if val == 0 {
            break;
        }
    }
}

pub(crate) fn decode_fixed_32(addr_b58: &str, label: &str) -> Result<[u8; 32], String> {
    let bytes = decode_nonzero_32(addr_b58, label)?;
    <[u8; 32]>::try_from(bytes.as_slice())
        .map_err(|_| format!("{} must be exactly 32 bytes", label))
}

/// Serializes and signs a Solana legacy message, optionally prepending ComputeBudget limit/price instructions.
/// `ComputeBudget111...` is appended at the end of `readonly_unsigned` so caller account indices remain unchanged.
pub(crate) fn build_and_sign_legacy_tx(
    signing_key: &ed25519_dalek::SigningKey,
    writable_unsigned: &[[u8; 32]],
    readonly_unsigned: &[[u8; 32]],
    blockhash: &[u8; 32],
    instructions: &[SolanaIx],
    compute_unit_limit: Option<u32>,
    priority_fee_micro_lamports: Option<u64>,
) -> Result<Vec<u8>, String> {
    let prio = priority_fee_micro_lamports.filter(|&v| v > 0);
    let has_cb = compute_unit_limit.is_some() || prio.is_some();

    let ro_count = readonly_unsigned.len() + usize::from(has_cb);
    let total_accounts = 1 + writable_unsigned.len() + ro_count;
    if total_accounts > 64 || ro_count > 64 {
        return Err(format!("Solana account table exceeds safe bounds: {}", total_accounts));
    }

    let fee_payer = signing_key.verifying_key().to_bytes();
    let mut message = Vec::with_capacity(64 + total_accounts * 32 + instructions.len() * 64);
    // Header: 1 required signer (writable), 0 readonly signed, `ro_count` readonly unsigned
    message.extend_from_slice(&[1u8, 0u8, ro_count as u8]);
    push_compact_u16(&mut message, total_accounts);
    message.extend_from_slice(&fee_payer);
    for acc in writable_unsigned {
        message.extend_from_slice(acc);
    }
    for acc in readonly_unsigned {
        message.extend_from_slice(acc);
    }
    let cb_idx = if has_cb {
        let cb_bytes = decode_fixed_32(COMPUTE_BUDGET_PROGRAM_ID_B58, "ComputeBudget program")?;
        message.extend_from_slice(&cb_bytes);
        Some((1 + writable_unsigned.len() + readonly_unsigned.len()) as u8)
    } else {
        None
    };
    message.extend_from_slice(blockhash);

    let mut all_ixs = Vec::with_capacity(instructions.len() + 2);
    if let Some(idx) = cb_idx {
        if let Some(cu_limit) = compute_unit_limit {
            let mut data = Vec::with_capacity(5);
            data.push(2u8); // ComputeBudgetInstruction::SetComputeUnitLimit
            data.extend_from_slice(&cu_limit.to_le_bytes());
            all_ixs.push(SolanaIx {
                program_idx: idx,
                accounts: Vec::new(),
                data,
            });
        }
        if let Some(micro_lamports) = prio {
            let mut data = Vec::with_capacity(9);
            data.push(3u8); // ComputeBudgetInstruction::SetComputeUnitPrice
            data.extend_from_slice(&micro_lamports.to_le_bytes());
            all_ixs.push(SolanaIx {
                program_idx: idx,
                accounts: Vec::new(),
                data,
            });
        }
    }
    all_ixs.extend_from_slice(instructions);

    push_compact_u16(&mut message, all_ixs.len());
    for ix in &all_ixs {
        message.push(ix.program_idx);
        push_compact_u16(&mut message, ix.accounts.len());
        message.extend_from_slice(&ix.accounts);
        push_compact_u16(&mut message, ix.data.len());
        message.extend_from_slice(&ix.data);
    }

    let signature = signing_key.sign(&message);
    let mut tx = Vec::with_capacity(1 + 64 + message.len());
    tx.push(1u8); // compact-u16: 1 signature
    tx.extend_from_slice(&signature.to_bytes());
    tx.extend_from_slice(&message);
    Ok(tx)
}

/// Builds and signs a standard Solana native SOL transfer transaction in raw wire format
pub fn build_and_sign_sol_transfer(
    keypair_bytes: &[u8; 64],
    recipient_b58: &str,
    lamports: u64,
    recent_blockhash_b58: &str,
) -> Result<Vec<u8>, String> {
    build_and_sign_sol_transfer_with_priority(
        keypair_bytes,
        recipient_b58,
        lamports,
        recent_blockhash_b58,
        DEFAULT_SOLANA_TRANSFER_CU_LIMIT,
        DEFAULT_SOLANA_PRIORITY_FEE_MICROLAMPORTS,
    )
}

/// Builds and signs a native SOL transfer transaction with explicit ComputeBudget priority fee parameters.
pub fn build_and_sign_sol_transfer_with_priority(
    keypair_bytes: &[u8; 64],
    recipient_b58: &str,
    lamports: u64,
    recent_blockhash_b58: &str,
    compute_unit_limit: u32,
    micro_lamports_per_cu: u64,
) -> Result<Vec<u8>, String> {
    if lamports == 0 {
        return Err("Transfer amount must be greater than 0 lamports".to_string());
    }
    let signing_key = signing_key_from_64(keypair_bytes)?;
    let sender_pubkey = signing_key.verifying_key().to_bytes();

    let recipient_bytes = decode_fixed_32(recipient_b58, "Recipient")?;
    if recipient_bytes == sender_pubkey {
        return Err("Self-transfer not allowed: recipient cannot be the same as sender".to_string());
    }

    let blockhash_bytes = decode_fixed_32(recent_blockhash_b58, "Blockhash")?;
    let system_program_id = [0u8; 32];

    let mut data = Vec::with_capacity(12);
    data.extend_from_slice(&2u32.to_le_bytes()); // SystemInstruction::Transfer
    data.extend_from_slice(&lamports.to_le_bytes());

    let ix = SolanaIx {
        program_idx: 2,
        accounts: vec![0, 1],
        data,
    };

    build_and_sign_legacy_tx(
        &signing_key,
        &[recipient_bytes],
        &[system_program_id],
        &blockhash_bytes,
        &[ix],
        Some(compute_unit_limit),
        Some(micro_lamports_per_cu),
    )
}

/// Builds and signs a standard SPL Token Transfer transaction in raw wire format
pub fn build_and_sign_spl_transfer(
    keypair_bytes: &[u8; 64],
    source_ata_b58: &str,
    dest_ata_b58: &str,
    amount_raw: u64,
    recent_blockhash_b58: &str,
) -> Result<Vec<u8>, String> {
    build_and_sign_spl_transfer_with_priority(
        keypair_bytes,
        source_ata_b58,
        dest_ata_b58,
        amount_raw,
        recent_blockhash_b58,
        DEFAULT_SOLANA_TRANSFER_CU_LIMIT,
        DEFAULT_SOLANA_PRIORITY_FEE_MICROLAMPORTS,
    )
}

/// Builds and signs an SPL Token Transfer transaction with explicit ComputeBudget priority fee parameters.
pub fn build_and_sign_spl_transfer_with_priority(
    keypair_bytes: &[u8; 64],
    source_ata_b58: &str,
    dest_ata_b58: &str,
    amount_raw: u64,
    recent_blockhash_b58: &str,
    compute_unit_limit: u32,
    micro_lamports_per_cu: u64,
) -> Result<Vec<u8>, String> {
    if amount_raw == 0 {
        return Err("Transfer amount must be greater than 0 atomic units".to_string());
    }
    let signing_key = signing_key_from_64(keypair_bytes)?;
    let sender_pubkey = signing_key.verifying_key().to_bytes();

    let source_ata_bytes = decode_fixed_32(source_ata_b58, "Source ATA")?;
    let dest_ata_bytes = decode_fixed_32(dest_ata_b58, "Destination ATA")?;
    let token_prog_bytes = decode_fixed_32(TOKEN_PROGRAM_ID_B58, "Token program")?;
    let blockhash_bytes = decode_fixed_32(recent_blockhash_b58, "Blockhash")?;
    if source_ata_bytes == dest_ata_bytes {
        return Err("Source and destination token accounts cannot be identical".to_string());
    }
    if dest_ata_bytes == sender_pubkey {
        return Err("Destination must be an SPL token account (ATA), not the raw wallet address".to_string());
    }

    let mut data = Vec::with_capacity(9);
    data.push(3u8); // TokenInstruction::Transfer
    data.extend_from_slice(&amount_raw.to_le_bytes());

    let ix = SolanaIx {
        program_idx: 3,
        accounts: vec![1, 2, 0],
        data,
    };

    build_and_sign_legacy_tx(
        &signing_key,
        &[source_ata_bytes, dest_ata_bytes],
        &[token_prog_bytes],
        &blockhash_bytes,
        &[ix],
        Some(compute_unit_limit),
        Some(micro_lamports_per_cu),
    )
}

/// Builds and signs an SPL Token Transfer transaction that also creates the recipient's ATA (idempotent)
pub fn build_and_sign_spl_transfer_with_create_ata(
    keypair_bytes: &[u8; 64],
    source_ata_b58: &str,
    dest_ata_b58: &str,
    recipient_wallet_b58: &str,
    mint_b58: &str,
    amount_raw: u64,
    recent_blockhash_b58: &str,
) -> Result<Vec<u8>, String> {
    build_and_sign_spl_transfer_with_create_ata_priority(
        keypair_bytes,
        source_ata_b58,
        dest_ata_b58,
        recipient_wallet_b58,
        mint_b58,
        amount_raw,
        recent_blockhash_b58,
        DEFAULT_SOLANA_TRANSFER_CU_LIMIT,
        DEFAULT_SOLANA_PRIORITY_FEE_MICROLAMPORTS,
    )
}

/// Builds and signs an SPL transfer + ATA creation transaction with explicit ComputeBudget priority fees.
#[allow(clippy::too_many_arguments)]
pub fn build_and_sign_spl_transfer_with_create_ata_priority(
    keypair_bytes: &[u8; 64],
    source_ata_b58: &str,
    dest_ata_b58: &str,
    recipient_wallet_b58: &str,
    mint_b58: &str,
    amount_raw: u64,
    recent_blockhash_b58: &str,
    compute_unit_limit: u32,
    micro_lamports_per_cu: u64,
) -> Result<Vec<u8>, String> {
    if amount_raw == 0 {
        return Err("Transfer amount must be greater than 0 atomic units".to_string());
    }
    let signing_key = signing_key_from_64(keypair_bytes)?;
    let sender_pubkey = signing_key.verifying_key().to_bytes();

    let source_ata_bytes = decode_fixed_32(source_ata_b58, "Source ATA")?;
    let dest_ata_bytes = decode_fixed_32(dest_ata_b58, "Destination ATA")?;
    let recipient_wallet_bytes = decode_fixed_32(recipient_wallet_b58, "Recipient wallet")?;
    let mint_bytes = decode_fixed_32(mint_b58, "Token mint")?;
    let system_prog_bytes = [0u8; 32];
    let token_prog_bytes = decode_fixed_32(TOKEN_PROGRAM_ID_B58, "Token program")?;
    let ata_prog_bytes = decode_fixed_32(ASSOCIATED_TOKEN_PROGRAM_ID_B58, "ATA program")?;
    let blockhash_bytes = decode_fixed_32(recent_blockhash_b58, "Blockhash")?;

    if source_ata_bytes == dest_ata_bytes {
        return Err("Source and destination token accounts cannot be identical".to_string());
    }
    if dest_ata_bytes == sender_pubkey {
        return Err("Destination must be an SPL token account (ATA), not the raw wallet address".to_string());
    }
    if recipient_wallet_bytes == sender_pubkey {
        return Err("Self-transfer not allowed: recipient cannot be the same as sender".to_string());
    }

    let create_ata_ix = SolanaIx {
        program_idx: 7,
        accounts: vec![0, 2, 3, 4, 5, 6],
        data: vec![1u8], // CreateIdempotent
    };
    let mut transfer_data = Vec::with_capacity(9);
    transfer_data.push(3u8); // TokenInstruction::Transfer
    transfer_data.extend_from_slice(&amount_raw.to_le_bytes());
    let transfer_ix = SolanaIx {
        program_idx: 6,
        accounts: vec![1, 2, 0],
        data: transfer_data,
    };

    build_and_sign_legacy_tx(
        &signing_key,
        &[source_ata_bytes, dest_ata_bytes],
        &[
            recipient_wallet_bytes,
            mint_bytes,
            system_prog_bytes,
            token_prog_bytes,
            ata_prog_bytes,
        ],
        &blockhash_bytes,
        &[create_ata_ix, transfer_ix],
        Some(compute_unit_limit),
        Some(micro_lamports_per_cu),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_build_and_sign_sol_transfer_rejects_invalid_inputs() {
        let dummy_kp = [1u8; 64];
        let bh = "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU";
        let valid_rec = "88W4kY6Kq2m9uD5pE7fFvQ8yZ2x1w3u4v5t6s7r8q9p0";
        let zero_rec = "11111111111111111111111111111111";

        assert!(build_and_sign_sol_transfer(&dummy_kp, valid_rec, 0, bh).is_err());
        assert!(build_and_sign_sol_transfer(&dummy_kp, zero_rec, 1000, bh).is_err());
        assert!(build_and_sign_sol_transfer(&dummy_kp, valid_rec, 1000, zero_rec).is_err());
    }

    #[test]
    fn test_build_and_sign_spl_transfer_rejects_invalid_inputs() {
        let dummy_kp = [1u8; 64];
        let bh = "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU";
        let ata1 = "88W4kY6Kq2m9uD5pE7fFvQ8yZ2x1w3u4v5t6s7r8q9p0";
        let zero_ata = "11111111111111111111111111111111";

        assert!(build_and_sign_spl_transfer(&dummy_kp, ata1, ata1, 1000, bh).is_err());
        assert!(build_and_sign_spl_transfer(&dummy_kp, ata1, zero_ata, 1000, bh).is_err());
        assert!(build_and_sign_spl_transfer(&dummy_kp, ata1, "9LcYp5JB7vpUEPVhCnYjAQjznkCgYnTY42YyWAjBVaMQ", 0, bh).is_err());
    }

    #[test]
    fn test_build_and_sign_spl_transfer_with_create_ata_rejects_invalid_inputs() {
        let dummy_kp = [1u8; 64];
        let bh = "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU";
        let ata1 = "88W4kY6Kq2m9uD5pE7fFvQ8yZ2x1w3u4v5t6s7r8q9p0";
        let ata2 = "9LcYp5JB7vpUEPVhCnYjAQjznkCgYnTY42YyWAjBVaMQ";
        let mint = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v";
        let zero_rec = "11111111111111111111111111111111";

        assert!(build_and_sign_spl_transfer_with_create_ata(&dummy_kp, ata1, ata1, ata2, mint, 1000, bh).is_err());
        assert!(build_and_sign_spl_transfer_with_create_ata(&dummy_kp, ata1, zero_rec, ata2, mint, 1000, bh).is_err());
        assert!(build_and_sign_spl_transfer_with_create_ata(&dummy_kp, ata1, ata2, ata2, zero_rec, 1000, bh).is_err());
        assert!(build_and_sign_spl_transfer_with_create_ata(&dummy_kp, ata1, ata2, zero_rec, mint, 1000, bh).is_err());
        assert!(build_and_sign_spl_transfer_with_create_ata(&dummy_kp, ata1, ata2, ata2, mint, 0, bh).is_err());
    }
}

