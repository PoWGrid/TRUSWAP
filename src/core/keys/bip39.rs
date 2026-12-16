use rand::RngCore;
use zeroize::Zeroize;

/// Converts a 32-byte private key (256-bit entropy) into a standard 24-word BIP-39 mnemonic phrase.
pub fn priv_key_to_mnemonic(priv_key: &[u8; 32]) -> Result<String, String> {
    let mnemonic = bip39::Mnemonic::from_entropy(priv_key)
        .map_err(|e| format!("Failed to generate BIP-39 mnemonic: {}", e))?;
    Ok(mnemonic.to_string())
}

/// Restores a 32-byte private key from a BIP-39 mnemonic phrase.
/// Supports both 24-word (256-bit entropy) and 12-word (128-bit entropy) mnemonics for import.
pub fn mnemonic_to_priv_key(phrase: &str) -> Result<[u8; 32], String> {
    let mnemonic = zeroize::Zeroizing::new(
        bip39::Mnemonic::parse_normalized(phrase)
            .map_err(|e| format!("Invalid BIP-39 mnemonic: {}", e))?,
    );
    let entropy = zeroize::Zeroizing::new(mnemonic.to_entropy());
    let mut key = [0u8; 32];
    if entropy.len() == 32 {
        key.copy_from_slice(&entropy);
        Ok(key)
    } else if entropy.len() == 16 {
        let mut hash = crate::core::keys::sha256(&entropy);
        key.copy_from_slice(&hash);
        hash.zeroize();
        Ok(key)
    } else {
        Err("Mnemonic entropy must be 16 bytes (12 words) or 32 bytes (24 words)".to_string())
    }
}

/// Generates a fresh random 24-word BIP-39 mnemonic phrase (256-bit entropy).
pub fn generate_master_mnemonic_24() -> String {
    loop {
        let mut entropy = [0u8; 32];
        rand::thread_rng().fill_bytes(&mut entropy);
        let res = bip39::Mnemonic::from_entropy(&entropy);
        entropy.zeroize();
        if let Ok(mnemonic) = res {
            return mnemonic.to_string();
        }
    }
}

pub use generate_master_mnemonic_24 as generate_master_mnemonic;
pub use generate_master_mnemonic_24 as generate_master_mnemonic_12;
pub use generate_master_mnemonic_24 as generate_base_mnemonic_12;

