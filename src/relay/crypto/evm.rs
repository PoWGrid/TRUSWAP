use secp256k1::ecdsa::{RecoverableSignature, RecoveryId};
use secp256k1::{Message, Secp256k1};
use sha3::{Digest, Keccak256};

/// Computes Keccak-256 hash of byte slice
pub fn keccak256(data: &[u8]) -> [u8; 32] {
    let mut hasher = Keccak256::new();
    hasher.update(data);
    hasher.finalize().into()
}

/// Derives 20-byte Ethereum address string (with 0x prefix) from uncompressed public key
pub fn pubkey_to_eth_address(pubkey: &secp256k1::PublicKey) -> String {
    let uncompressed = pubkey.serialize_uncompressed(); // 65 bytes, starts with 0x04
    let hash = keccak256(&uncompressed[1..65]);
    format!("0x{}", hex::encode(&hash[12..32]))
}

/// Secp256k1 half curve order `N/2` for strict EIP-2 / BIP-62 low-S signature enforcement.
pub(crate) const SECP256K1_HALF_ORDER: [u8; 32] = [
    0x7F, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
    0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
    0x5D, 0x57, 0x6E, 0x73, 0x57, 0xA4, 0x50, 0x1D,
    0xDF, 0xE9, 0x2F, 0x46, 0x68, 0x1B, 0x20, 0xA0,
];

/// Returns true iff `s` is strictly in `[1, N/2]` (prevents ECDSA `(r, N-s)` malleability).
pub(crate) fn is_canonical_low_s(s: &[u8]) -> bool {
    if s.len() != 32 || s.iter().all(|&b| b == 0) {
        return false;
    }
    s <= &SECP256K1_HALF_ORDER[..]
}

/// Recovers the signer's Ethereum address from a standard personal_sign message and 65-byte signature
pub fn recover_personal_sign_address(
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
    if !is_canonical_low_s(&sig_bytes[32..64]) {
        return Err("Non-canonical high-S ECDSA signature rejected".to_string());
    }

    // Prepare standard Ethereum personal_sign envelope: "\x19Ethereum Signed Message:\n<len><msg>"
    let prefix = format!("\x19Ethereum Signed Message:\n{}", message_text.len());
    let mut eth_signed_data = Vec::with_capacity(prefix.len() + message_text.len());
    eth_signed_data.extend_from_slice(prefix.as_bytes());
    eth_signed_data.extend_from_slice(message_text.as_bytes());

    let prehash = keccak256(&eth_signed_data);
    let secp_msg = Message::from_digest(prehash);

    let v_byte = sig_bytes[64];
    let v = match v_byte {
        0 | 1 => v_byte,
        27 | 28 => v_byte - 27,
        _ => return Err(format!("Invalid canonical signature recovery id v: {}", v_byte)),
    };

    let recovery_id = RecoveryId::from_i32(v as i32)
        .map_err(|e| format!("Invalid recovery ID: {}", e))?;

    let rec_sig = RecoverableSignature::from_compact(&sig_bytes[..64], recovery_id)
        .map_err(|e| format!("Failed to parse recoverable signature: {}", e))?;

    let secp = Secp256k1::new();
    let pubkey = secp
        .recover_ecdsa(&secp_msg, &rec_sig)
        .map_err(|e| format!("ECDSA recovery failed: {}", e))?;

    Ok(pubkey_to_eth_address(&pubkey))
}

/// Signs a text message according to Ethereum personal_sign (EIP-191) with a 32-byte private key
pub fn sign_personal_message(msg_text: &str, priv_key_bytes: &[u8; 32]) -> Result<String, String> {
    let secp = Secp256k1::new();
    let secret_key = secp256k1::SecretKey::from_slice(priv_key_bytes)
        .map_err(|e| format!("Invalid private key: {}", e))?;

    let prefix = format!("\x19Ethereum Signed Message:\n{}", msg_text.len());
    let mut eth_signed_data = Vec::with_capacity(prefix.len() + msg_text.len());
    eth_signed_data.extend_from_slice(prefix.as_bytes());
    eth_signed_data.extend_from_slice(msg_text.as_bytes());

    let prehash = keccak256(&eth_signed_data);
    let secp_msg = Message::from_digest(prehash);
    let rec_sig = secp.sign_ecdsa_recoverable(&secp_msg, &secret_key);

    let (recovery_id, compact) = rec_sig.serialize_compact();
    let mut sig_bytes = Vec::with_capacity(65);
    sig_bytes.extend_from_slice(&compact);
    sig_bytes.push(recovery_id.to_i32() as u8 + 27);

    Ok(hex::encode(sig_bytes))
}

