use zeroize::Zeroize;
use super::base58::{base58_decode, base58_encode};
use super::hash::{generate_secret, hash160, sha256};

/// Converts a 20-byte PubKeyHash to a canonical TRU mainnet address (Version 0x41, starts with 'T')
pub fn pkh_to_tru_address(pkh: &[u8; 20]) -> String {
    let mut payload = Vec::with_capacity(25);
    payload.push(0x41); // MAINNET_P2PKH_VERSION
    payload.extend_from_slice(pkh);
    let checksum = sha256(&sha256(&payload));
    payload.extend_from_slice(&checksum[..4]);
    base58_encode(&payload)
}

/// Decodes a TRU mainnet address (Version 0x41) into its 20-byte PubKeyHash
pub fn tru_address_to_pkh(addr: &str) -> Option<[u8; 20]> {
    let raw = base58_decode(addr)?;
    if raw.len() != 25 || raw[0] != 0x41 {
        return None;
    }
    let checksum = sha256(&sha256(&raw[..21]));
    if checksum[..4] != raw[21..25] {
        return None;
    }
    let mut pkh = [0u8; 20];
    pkh.copy_from_slice(&raw[1..21]);
    Some(pkh)
}

/// Validates a hex-encoded 33-byte compressed secp256k1 public key on-curve and,
/// when `expected_tru_addr` is given, binds `hash160(pubkey)` to that canonical `T...` address.
pub fn validate_compressed_tru_pubkey_hex(raw_pk: &str, expected_tru_addr: Option<&str>) -> Option<String> {
    let clean = crate::core::strip_0x_prefix(raw_pk);
    if clean.len() != 66 || (!clean.starts_with("02") && !clean.starts_with("03")) {
        return None;
    }
    let bytes = hex::decode(clean).ok()?;
    if k256::PublicKey::from_sec1_bytes(&bytes).is_err() {
        return None;
    }
    let mut pk = [0u8; 33];
    pk.copy_from_slice(&bytes);
    if let Some(expected) = expected_tru_addr {
        let derived = pkh_to_tru_address(&hash160(&pk));
        if derived != expected.trim() {
            return None;
        }
    }
    Some(clean.to_ascii_lowercase())
}

/// Resolves an input `addr_or_pk` and optional explicit `explicit_pk` into
/// `(canonical_tru_address, validated_compressed_pubkey_hex)`, rejecting off-curve
/// keys or pubkeys whose derived `T...` address conflicts with a supplied `T...` address.
pub fn resolve_and_bind_tru_pubkey(
    addr_or_pk: &str,
    explicit_pk: Option<&str>,
) -> Result<(String, Option<String>), &'static str> {
    let trimmed = addr_or_pk.trim();
    let stripped = crate::core::strip_0x_prefix(trimmed);
    if stripped.len() == 66 && (stripped.starts_with("02") || stripped.starts_with("03")) {
        let pk_hex = validate_compressed_tru_pubkey_hex(stripped, None)
            .ok_or("Invalid compressed secp256k1 TRU public key")?;
        let raw = hex::decode(&pk_hex).map_err(|_| "Invalid TRU public key hex")?;
        let mut arr = [0u8; 33];
        arr.copy_from_slice(&raw);
        let canonical = pkh_to_tru_address(&hash160(&arr));
        if let Some(epk) = explicit_pk.map(str::trim).filter(|s| !s.is_empty()) {
            validate_compressed_tru_pubkey_hex(epk, Some(&canonical))
                .ok_or("Explicit TRU public key does not match address identity")?;
        }
        return Ok((canonical, Some(pk_hex)));
    }
    let pk_opt = match explicit_pk.map(str::trim).filter(|s| !s.is_empty()) {
        Some(epk) => {
            if tru_address_to_pkh(trimmed).is_none() {
                return Err("Explicit TRU public key requires a canonical P2PKH TRU address");
            }
            let valid = validate_compressed_tru_pubkey_hex(epk, Some(trimmed))
                .ok_or("TRU public key does not match canonical TRU address")?;
            Some(valid)
        }
        None => None,
    };
    Ok((trimmed.to_string(), pk_opt))
}

/// Canonical SECP256k1 KeyPair for TRU Vaults
#[derive(Clone)]
pub struct KeyPair {
    pub priv_key: [u8; 32],
    pub pub_key: [u8; 33],
    pub address: String,
}

impl std::fmt::Debug for KeyPair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeyPair")
            .field("priv_key", &"[REDACTED]")
            .field("pub_key", &hex::encode(self.pub_key))
            .field("address", &self.address)
            .finish()
    }
}

impl Drop for KeyPair {
    fn drop(&mut self) {
        self.priv_key.zeroize();
    }
}

pub fn generate_keypair() -> KeyPair {
    loop {
        let mut secret = generate_secret();
        let res = keypair_from_bytes(&secret);
        secret.zeroize();
        if let Ok(kp) = res {
            return kp;
        }
    }
}

pub fn keypair_from_bytes(priv_bytes: &[u8; 32]) -> Result<KeyPair, String> {
    let signing_key = k256::ecdsa::SigningKey::from_bytes(priv_bytes.into())
        .map_err(|e| format!("Invalid private key: {}", e))?;
    Ok(keypair_from_signing_key(&signing_key))
}

pub fn keypair_from_signing_key(signing_key: &k256::ecdsa::SigningKey) -> KeyPair {
    let verifying_key = signing_key.verifying_key();
    let pub_point = verifying_key.to_sec1_point(true);
    let mut pub_key = [0u8; 33];
    pub_key.copy_from_slice(pub_point.as_bytes());
    let pkh = hash160(&pub_key);
    let address = pkh_to_tru_address(&pkh);
    KeyPair {
        priv_key: signing_key.to_bytes().into(),
        pub_key,
        address,
    }
}

/// Converts a 32-byte SECP256k1 private key to canonical WIF (Wallet Import Format).
/// Uses prefix 0x80 (Mainnet private key) and compressed pubkey flag 0x01.
pub fn priv_key_to_wif(priv_key: &[u8; 32]) -> String {
    let mut payload = Vec::with_capacity(38);
    payload.push(0x80); // MAINNET_PRIVATE_KEY_VERSION
    payload.extend_from_slice(priv_key);
    payload.push(0x01); // Compressed public key flag
    let checksum = sha256(&sha256(&payload));
    payload.extend_from_slice(&checksum[..4]);
    let wif = base58_encode(&payload);
    payload.zeroize();
    wif
}

/// Decodes a WIF private key string into raw 32-byte private key.
pub fn wif_to_priv_key(wif: &str) -> Option<[u8; 32]> {
    let mut raw = base58_decode(wif)?;
    if raw.len() == 38 && raw[0] == 0x80 && raw[33] == 0x01 {
        // Compressed (34 bytes payload + 4 checksum)
        let checksum = sha256(&sha256(&raw[..34]));
        if checksum[..4] != raw[34..38] {
            raw.zeroize();
            return None;
        }
        let mut key = [0u8; 32];
        key.copy_from_slice(&raw[1..33]);
        raw.zeroize();
        Some(key)
    } else if raw.len() == 37 && raw[0] == 0x80 {
        // Uncompressed (33 bytes payload + 4 checksum)
        let checksum = sha256(&sha256(&raw[..33]));
        if checksum[..4] != raw[33..37] {
            raw.zeroize();
            return None;
        }
        let mut key = [0u8; 32];
        key.copy_from_slice(&raw[1..33]);
        raw.zeroize();
        Some(key)
    } else {
        raw.zeroize();
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_validate_and_bind_compressed_tru_pubkey() {
        let kp1 = keypair_from_bytes(&[0x11u8; 32]).unwrap();
        let kp2 = keypair_from_bytes(&[0x22u8; 32]).unwrap();
        let pk1_hex = hex::encode(kp1.pub_key);
        let pk2_hex = hex::encode(kp2.pub_key);

        assert_eq!(validate_compressed_tru_pubkey_hex(&pk1_hex, Some(&kp1.address)), Some(pk1_hex.clone()));
        assert!(validate_compressed_tru_pubkey_hex(&pk2_hex, Some(&kp1.address)).is_none());
        // Off-curve 33-byte value must be rejected even with 02 prefix
        let off_curve = format!("02{}", "ff".repeat(32));
        assert!(validate_compressed_tru_pubkey_hex(&off_curve, None).is_none());
        assert!(resolve_and_bind_tru_pubkey(&kp1.address, Some(&pk2_hex)).is_err());
        assert_eq!(
            resolve_and_bind_tru_pubkey(&kp1.address, Some(&pk1_hex)).unwrap(),
            (kp1.address.clone(), Some(pk1_hex.clone()))
        );
    }
}

