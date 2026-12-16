use std::str::FromStr;
use super::bip39::generate_master_mnemonic_24;
use super::evm::derive_base_wallet_from_mnemonic_index;
use super::tru::{keypair_from_bytes, KeyPair};

/// Derives canonical TRU KeyPair from a BIP-39 mnemonic phrase and account index.
/// Uses TRU-Core standard BIP-44 path m/44'/5526101'/{index}'/0/0 (coin_type = 0x00545255 "TRU").
pub fn derive_tru_wallet_from_mnemonic_index(phrase: &str, index: u32) -> Result<KeyPair, String> {
    let mnemonic = zeroize::Zeroizing::new(
        bip39::Mnemonic::parse_normalized(phrase)
            .map_err(|e| format!("Invalid BIP-39 mnemonic: {}", e))?,
    );
    let seed = zeroize::Zeroizing::new(mnemonic.to_seed(""));
    let path_str = format!("m/44'/5526101'/{}'/0/0", index);
    let path = bip32::DerivationPath::from_str(&path_str)
        .map_err(|e| format!("Invalid derivation path: {}", e))?;
    let child = bip32::XPrv::derive_from_path(&*seed, &path)
        .map_err(|e| format!("BIP-32 derivation failed: {}", e))?;
    let mut priv_key: [u8; 32] = child.private_key().to_bytes().into();
    let kp = keypair_from_bytes(&priv_key);
    zeroize::Zeroize::zeroize(&mut priv_key);
    kp
}

/// Derives canonical TRU KeyPair from a 24-word (or 12-word) BIP-39 mnemonic phrase (account index 0).
pub fn derive_tru_wallet_from_mnemonic(phrase: &str) -> Result<KeyPair, String> {
    derive_tru_wallet_from_mnemonic_index(phrase, 0)
}

/// Derives both TRU and Base EVM wallets from a master BIP-39 mnemonic phrase and account index.
pub fn derive_unified_vault_from_mnemonic_index(phrase: &str, index: u32) -> Result<(KeyPair, [u8; 32], String), String> {
    let tru_kp = derive_tru_wallet_from_mnemonic_index(phrase, index)?;
    let (base_priv, base_addr) = derive_base_wallet_from_mnemonic_index(phrase, index)?;
    Ok((tru_kp, base_priv, base_addr))
}

/// Derives both TRU and Base EVM wallets from a single master BIP-39 mnemonic phrase (index 0).
pub fn derive_unified_vault_from_mnemonic(phrase: &str) -> Result<(KeyPair, [u8; 32], String), String> {
    derive_unified_vault_from_mnemonic_index(phrase, 0)
}

/// Generates a fresh 24-word master mnemonic and derives unified TRU and Base wallets for account index 0.
pub fn generate_unified_vault() -> (String, KeyPair, [u8; 32], String) {
    loop {
        let mnemonic = generate_master_mnemonic_24();
        if let Ok((tru_kp, base_priv, base_addr)) = derive_unified_vault_from_mnemonic(&mnemonic) {
            return (mnemonic, tru_kp, base_priv, base_addr);
        }
    }
}

