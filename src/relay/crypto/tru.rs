use secp256k1::ecdsa::{RecoverableSignature, RecoveryId};
use secp256k1::{Message, Secp256k1};

/// Signs a text message according to the TRU message standard (BIP-137 / Bitcoin-style message envelope)
/// using a 32-byte SECP256k1 private key, returning a 65-byte compact recoverable signature in hex.
pub fn sign_tru_message(msg_text: &str, priv_key_bytes: &[u8; 32]) -> Result<String, String> {
    let secp = Secp256k1::new();
    let secret_key = secp256k1::SecretKey::from_slice(priv_key_bytes)
        .map_err(|e| format!("Invalid TRU private key: {}", e))?;

    let prefix = format!("\x18TRU Signed Message:\n{}", msg_text.len());
    let mut data = Vec::with_capacity(prefix.len() + msg_text.len());
    data.extend_from_slice(prefix.as_bytes());
    data.extend_from_slice(msg_text.as_bytes());

    let prehash = crate::core::keys::sha256(&crate::core::keys::sha256(&data));
    let secp_msg = Message::from_digest(prehash);
    let rec_sig = secp.sign_ecdsa_recoverable(&secp_msg, &secret_key);

    let (recovery_id, compact) = rec_sig.serialize_compact();
    let mut sig_bytes = Vec::with_capacity(65);
    sig_bytes.extend_from_slice(&compact);
    sig_bytes.push(recovery_id.to_i32() as u8 + 27);

    Ok(hex::encode(sig_bytes))
}

/// Recovers the canonical TRU address (starts with 'T') from a TRU signed message and 65-byte signature.
pub fn recover_tru_address(
    message_text: &str,
    signature_hex: &str,
) -> Result<String, String> {
    let trimmed = signature_hex.trim();
    let clean_sig = trimmed.strip_prefix("0x").or_else(|| trimmed.strip_prefix("0X")).unwrap_or(trimmed);
    let sig_bytes = hex::decode(clean_sig).map_err(|e| format!("Invalid hex signature: {}", e))?;
    if sig_bytes.len() != 65 {
        return Err(format!(
            "Signature must be exactly 65 bytes, received {}",
            sig_bytes.len()
        ));
    }
    if !super::evm::is_canonical_low_s(&sig_bytes[32..64]) {
        return Err("Non-canonical high-S TRU ECDSA signature rejected".to_string());
    }

    let prefix = format!("\x18TRU Signed Message:\n{}", message_text.len());
    let mut data = Vec::with_capacity(prefix.len() + message_text.len());
    data.extend_from_slice(prefix.as_bytes());
    data.extend_from_slice(message_text.as_bytes());

    let prehash = crate::core::keys::sha256(&crate::core::keys::sha256(&data));
    let secp_msg = Message::from_digest(prehash);

    let v_byte = sig_bytes[64];
    let v = match v_byte {
        0 | 1 => v_byte,
        27 | 28 => v_byte - 27,
        31 | 32 => v_byte - 31,
        _ => return Err(format!("Invalid canonical TRU signature recovery id v: {}", v_byte)),
    };

    let recovery_id = RecoveryId::from_i32(v as i32)
        .map_err(|e| format!("Invalid recovery ID: {}", e))?;

    let rec_sig = RecoverableSignature::from_compact(&sig_bytes[..64], recovery_id)
        .map_err(|e| format!("Failed to parse recoverable signature: {}", e))?;

    let secp = Secp256k1::new();
    let pubkey = secp
        .recover_ecdsa(&secp_msg, &rec_sig)
        .map_err(|e| format!("ECDSA recovery failed: {}", e))?;

    let compressed = pubkey.serialize();
    let pkh = crate::core::keys::hash160(&compressed);
    Ok(crate::core::keys::pkh_to_tru_address(&pkh))
}

