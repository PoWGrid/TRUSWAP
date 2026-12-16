use hmac::{Hmac, Mac};
use sha2::Sha512;
use super::base58::base58_encode;

type HmacSha512 = Hmac<Sha512>;

/// Derives standard Solana Ed25519 private key and base58 public address from a BIP-39 mnemonic
/// using canonical Solana derivation path m/44'/501'/{index}'/0' (SLIP-0010).
/// 100% compatible with Phantom, Solflare, Backpack, and Solana CLI.
pub fn derive_solana_wallet_from_mnemonic_index(phrase: &str, index: u32) -> Result<([u8; 32], String), String> {
    let mnemonic = zeroize::Zeroizing::new(
        bip39::Mnemonic::parse_normalized(phrase)
            .map_err(|e| format!("Invalid BIP-39 mnemonic: {}", e))?,
    );
    let seed = zeroize::Zeroizing::new(mnemonic.to_seed(""));

    // Step 1: Master key derivation from seed
    let mut mac = HmacSha512::new_from_slice(b"ed25519 seed")
        .map_err(|e| format!("HMAC init failed: {}", e))?;
    mac.update(&*seed);
    drop(seed);
    drop(mnemonic);
    let mut master = mac.finalize().into_bytes();

    let mut key = master[..32].to_vec();
    let mut chain_code = master[32..].to_vec();
    zeroize::Zeroize::zeroize(master.as_mut_slice());

    // Standard Solana path: [44', 501', index', 0']
    let path_segments = [
        44 | 0x80000000,
        501 | 0x80000000,
        index | 0x80000000,
        0x80000000,
    ];

    for &segment in &path_segments {
        let mut data = Vec::with_capacity(37);
        data.push(0x00);
        data.extend_from_slice(&key);
        data.extend_from_slice(&segment.to_be_bytes());

        let mut mac = HmacSha512::new_from_slice(&chain_code).map_err(|e| {
            zeroize::Zeroize::zeroize(&mut data);
            zeroize::Zeroize::zeroize(&mut key);
            zeroize::Zeroize::zeroize(&mut chain_code);
            format!("HMAC child derivation failed: {}", e)
        })?;
        mac.update(&data);
        zeroize::Zeroize::zeroize(&mut data);
        let mut output = mac.finalize().into_bytes();

        zeroize::Zeroize::zeroize(&mut key);
        zeroize::Zeroize::zeroize(&mut chain_code);
        key = output[..32].to_vec();
        chain_code = output[32..].to_vec();
        zeroize::Zeroize::zeroize(output.as_mut_slice());
    }

    let mut priv_bytes = [0u8; 32];
    priv_bytes.copy_from_slice(&key);
    zeroize::Zeroize::zeroize(&mut key);
    zeroize::Zeroize::zeroize(&mut chain_code);

    let signing_key = ed25519_dalek::SigningKey::from_bytes(&priv_bytes);
    let verifying_key = signing_key.verifying_key();
    let addr = base58_encode(verifying_key.as_bytes());

    Ok((priv_bytes, addr))
}

pub fn derive_solana_wallet_from_mnemonic(phrase: &str) -> Result<([u8; 32], String), String> {
    derive_solana_wallet_from_mnemonic_index(phrase, 0)
}

/// Derives public base58 Solana address without leaking raw private key material on stack.
pub fn derive_solana_address_from_mnemonic_index(phrase: &str, index: u32) -> Result<String, String> {
    let (mut priv_bytes, addr) = derive_solana_wallet_from_mnemonic_index(phrase, index)?;
    zeroize::Zeroize::zeroize(&mut priv_bytes);
    Ok(addr)
}

/// Derives public base58 Solana address for account 0 without leaking private keys.
pub fn derive_solana_address_from_mnemonic(phrase: &str) -> Result<String, String> {
    derive_solana_address_from_mnemonic_index(phrase, 0)
}

/// Derives standard Solana Ed25519 64-byte keypair (base58) and base58 public address from a BIP-39 mnemonic.
pub fn derive_solana_keypair_base58_from_mnemonic_index(phrase: &str, index: u32) -> Result<(String, String), String> {
    let (mut priv_bytes, addr) = derive_solana_wallet_from_mnemonic_index(phrase, index)?;
    let signing_key = ed25519_dalek::SigningKey::from_bytes(&priv_bytes);
    zeroize::Zeroize::zeroize(&mut priv_bytes);
    let mut keypair_bytes = signing_key.to_keypair_bytes();
    let priv_b58 = base58_encode(&keypair_bytes);
    zeroize::Zeroize::zeroize(&mut keypair_bytes);
    Ok((priv_b58, addr))
}

pub fn derive_solana_keypair_base58_from_mnemonic(phrase: &str) -> Result<(String, String), String> {
    derive_solana_keypair_base58_from_mnemonic_index(phrase, 0)
}

