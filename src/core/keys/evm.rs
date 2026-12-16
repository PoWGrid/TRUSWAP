use std::str::FromStr;
use sha3::{Digest as _, Keccak256};
use zeroize::Zeroize;
use super::hash::sha256;

/// Converts a 20-byte address to an EIP-55 mixed-case checksummed Ethereum/Base address string.
pub fn to_checksum_address(addr_bytes: &[u8]) -> String {
    let hex_addr = hex::encode(addr_bytes).to_lowercase();
    let hash = Keccak256::digest(hex_addr.as_bytes());
    let hash_hex = hex::encode(hash);

    let mut checksummed = String::with_capacity(42);
    checksummed.push_str("0x");
    for (i, c) in hex_addr.chars().enumerate() {
        let hash_nibble = u8::from_str_radix(&hash_hex[i..i + 1], 16).unwrap_or(0);
        if hash_nibble >= 8 {
            checksummed.push(c.to_ascii_uppercase());
        } else {
            checksummed.push(c.to_ascii_lowercase());
        }
    }
    checksummed
}

/// Derives a standard EIP-55 checksummed EVM address (0x...) from a 32-byte SECP256k1 private key.
pub fn evm_address_from_priv_key(priv_bytes: &[u8; 32]) -> Result<String, String> {
    let signing_key = k256::ecdsa::SigningKey::from_bytes(priv_bytes.into())
        .map_err(|e| format!("Invalid private key for EVM: {}", e))?;
    let verifying_key = signing_key.verifying_key();
    let pub_point = verifying_key.to_sec1_point(false);
    let pub_bytes = pub_point.as_bytes();
    if pub_bytes.len() != 65 || pub_bytes[0] != 0x04 {
        return Err("Invalid uncompressed SECP256k1 point".to_string());
    }
    // Keccak256 of the 64-byte uncompressed public key (omitting 0x04 prefix)
    let hash = Keccak256::digest(&pub_bytes[1..]);
    let addr_bytes = &hash[12..32];
    Ok(to_checksum_address(addr_bytes))
}

/// Derives standard EVM / Base private key and EIP-55 address from a BIP-39 mnemonic using standard BIP-44 path m/44'/60'/0'/0/{index}.
/// 100% compatible with MetaMask, Rabby, TrustWallet, Rainbow, Phantom, and Ledger.
pub fn derive_base_wallet_from_mnemonic_index(phrase: &str, index: u32) -> Result<([u8; 32], String), String> {
    let mnemonic = zeroize::Zeroizing::new(
        bip39::Mnemonic::parse_normalized(phrase)
            .map_err(|e| format!("Invalid BIP-39 mnemonic: {}", e))?,
    );
    let seed = zeroize::Zeroizing::new(mnemonic.to_seed(""));
    let path_str = format!("m/44'/60'/0'/0/{}", index);
    let path = bip32::DerivationPath::from_str(&path_str)
        .map_err(|e| format!("Invalid derivation path: {}", e))?;
    let child = bip32::XPrv::derive_from_path(&*seed, &path)
        .map_err(|e| format!("BIP-32 derivation failed: {}", e))?;
    let priv_key = zeroize::Zeroizing::new(child.private_key().to_bytes().into());
    let addr = evm_address_from_priv_key(&priv_key)?;
    Ok((*priv_key, addr))
}

pub fn derive_base_wallet_from_mnemonic(phrase: &str) -> Result<([u8; 32], String), String> {
    derive_base_wallet_from_mnemonic_index(phrase, 0)
}

/// Deterministically derives a 12-word BIP-39 mnemonic phrase from a primary TRU private key.
pub fn derive_base_mnemonic_12(tru_priv_key: &[u8; 32]) -> String {
    let mut payload = Vec::with_capacity(32 + 28);
    payload.extend_from_slice(tru_priv_key);
    payload.extend_from_slice(b"TRUSWAP_BASE_MNEMONIC_12_V1");
    let mut hash = sha256(&payload);
    payload.zeroize();
    let mut entropy = [0u8; 16];
    entropy.copy_from_slice(&hash[..16]);
    hash.zeroize();
    let mnemonic = bip39::Mnemonic::from_entropy(&entropy)
        .map(|m| m.to_string())
        .unwrap_or_default();
    entropy.zeroize();
    mnemonic
}

/// Deterministically derives a secondary Base EVM key from the primary TRU vault private key.
/// Ensures single 24-word seed phrase securely backs up BOTH TRU and Base wallets!
pub fn derive_base_key(tru_priv_key: &[u8; 32]) -> [u8; 32] {
    let mut payload = Vec::with_capacity(32 + 24);
    payload.extend_from_slice(tru_priv_key);
    payload.extend_from_slice(b"TRUSWAP_BASE_BURNER_V1");
    let key = sha256(&payload);
    payload.zeroize();
    key
}

pub use derive_base_key as derive_base_burner_key;

