use sha2::Digest;
use zeroize::Zeroize;
use super::types::{ASSOCIATED_TOKEN_PROGRAM_ID_B58, TOKEN_PROGRAM_ID_B58};

/// Decodes a Base58 string enforcing exact 32-byte non-zero Solana public key/hash length
pub(crate) fn decode_nonzero_32(addr_b58: &str, label: &str) -> Result<[u8; 32], String> {
    let bytes = crate::core::keys::base58_decode(addr_b58.trim())
        .ok_or_else(|| format!("Invalid {} Base58 string", label))?;
    if bytes.len() != 32 || bytes.iter().all(|&b| b == 0) {
        return Err(format!(
            "{} must decode to a non-zero 32-byte value (got {})",
            label,
            bytes.len()
        ));
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&bytes);
    Ok(out)
}

/// Extracts and builds an Ed25519 signing key from a 64-byte Solana keypair with stack zeroization
pub(crate) fn signing_key_from_64(
    keypair_bytes: &[u8; 64],
) -> Result<ed25519_dalek::SigningKey, String> {
    let mut priv_bytes: [u8; 32] = keypair_bytes[0..32]
        .try_into()
        .map_err(|_| "Invalid keypair secret bytes".to_string())?;
    let signing_key = ed25519_dalek::SigningKey::from_bytes(&priv_bytes);
    priv_bytes.zeroize();
    Ok(signing_key)
}

/// Derives the canonical Program Derived Address (PDA) for given seeds and program ID
pub fn find_program_address(
    seeds: &[&[u8]],
    program_id_b58: &str,
) -> Result<(String, u8), String> {
    if seeds.is_empty() || seeds.len() > 16 {
        return Err("Solana PDA must have between 1 and 16 seeds".to_string());
    }
    for (i, s) in seeds.iter().enumerate() {
        if s.len() > 32 {
            return Err(format!("Solana PDA seed at index {} exceeds maximum 32 bytes (got {})", i, s.len()));
        }
    }

    let prog_bytes = decode_nonzero_32(program_id_b58, "Program ID")?;

    for bump in (0..=255u8).rev() {
        let mut hasher = sha2::Sha256::new();
        for s in seeds {
            hasher.update(s);
        }
        hasher.update([bump]);
        hasher.update(prog_bytes);
        hasher.update(b"ProgramDerivedAddress");
        let hash: [u8; 32] = hasher.finalize().into();

        if ed25519_dalek::VerifyingKey::from_bytes(&hash).is_err() {
            return Ok((crate::core::keys::base58_encode(&hash), bump));
        }
    }
    Err("Failed to find valid PDA bump".to_string())
}

/// Derives the canonical Associated Token Account (ATA) address for a given wallet and token mint
pub fn find_associated_token_address(
    wallet_b58: &str,
    mint_b58: &str,
) -> Result<String, String> {
    let wallet_bytes = decode_nonzero_32(wallet_b58, "Wallet address")?;
    let mint_bytes = decode_nonzero_32(mint_b58, "Mint address")?;
    let token_prog_bytes = decode_nonzero_32(TOKEN_PROGRAM_ID_B58, "Token program")?;

    let (addr, _) = find_program_address(
        &[&wallet_bytes, &token_prog_bytes, &mint_bytes],
        ASSOCIATED_TOKEN_PROGRAM_ID_B58,
    )?;
    Ok(addr)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_find_program_address_rejects_empty_seeds_and_zero_program() {
        let valid_prog = "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA";
        let zero_prog = "11111111111111111111111111111111";

        assert!(find_program_address(&[], valid_prog).is_err());
        let seed = b"test_seed";
        assert!(find_program_address(&[seed], zero_prog).is_err());
        assert!(find_program_address(&[seed], valid_prog).is_ok());
    }

    #[test]
    fn test_find_associated_token_address_valid_and_zero_rejection() {
        let wallet = "9LcYp5JB7vpUEPVhCnYjAQjznkCgYnTY42YyWAjBVaMQ";
        let mint = "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU";
        let zero_addr = "11111111111111111111111111111111";

        assert!(find_associated_token_address(zero_addr, mint).is_err());
        assert!(find_associated_token_address(wallet, zero_addr).is_err());
        assert!(find_associated_token_address(wallet, mint).is_ok());
    }
}

