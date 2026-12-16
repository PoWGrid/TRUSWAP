/// Signs a text message with a Solana Ed25519 secret key (32 or 64 bytes) and returns Base58 signature
pub fn sign_solana_message(msg_text: &str, secret_or_keypair: &[u8]) -> Result<String, String> {
    use ed25519_dalek::Signer;
    use zeroize::Zeroize;
    if secret_or_keypair.len() < 32 {
        return Err("Invalid secret key bytes: must be at least 32 bytes".to_string());
    }
    let mut priv_bytes = [0u8; 32];
    priv_bytes.copy_from_slice(&secret_or_keypair[0..32]);
    let signing_key = ed25519_dalek::SigningKey::from_bytes(&priv_bytes);
    priv_bytes.zeroize();
    let signature = signing_key.sign(msg_text.as_bytes());
    Ok(crate::core::keys::base58_encode(&signature.to_bytes()))
}

/// Verifies an Ed25519 signature of a text message given a Base58 pubkey and signature
pub fn verify_solana_signature(
    msg_text: &str,
    signature_b58: &str,
    pubkey_b58: &str,
) -> Result<bool, String> {
    let sig_bytes = crate::core::keys::base58_decode(signature_b58)
        .ok_or_else(|| "Invalid Base58 signature".to_string())?;
    if sig_bytes.len() != 64 {
        return Err(format!(
            "Solana signature must be 64 bytes, got {}",
            sig_bytes.len()
        ));
    }
    let mut sig_arr = [0u8; 64];
    sig_arr.copy_from_slice(&sig_bytes);
    let signature = ed25519_dalek::Signature::from_bytes(&sig_arr);

    let pubkey_bytes = crate::core::keys::base58_decode(pubkey_b58)
        .ok_or_else(|| "Invalid Base58 pubkey".to_string())?;
    if pubkey_bytes.len() != 32 {
        return Err(format!(
            "Solana pubkey must be 32 bytes, got {}",
            pubkey_bytes.len()
        ));
    }
    let mut pubkey_arr = [0u8; 32];
    pubkey_arr.copy_from_slice(&pubkey_bytes);
    let verifying_key = ed25519_dalek::VerifyingKey::from_bytes(&pubkey_arr)
        .map_err(|e| format!("Invalid Solana verifying key: {}", e))?;

    Ok(verifying_key.verify_strict(msg_text.as_bytes(), &signature).is_ok())
}

