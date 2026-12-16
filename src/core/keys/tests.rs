#[cfg(test)]
#[allow(clippy::module_inception)]
mod tests {
    use crate::core::keys::*;

    #[test]
    fn test_wif_roundtrip() {
        let secret = [0x55u8; 32];
        let wif = priv_key_to_wif(&secret);
        assert!(wif.starts_with('K') || wif.starts_with('L'));
        let recovered = wif_to_priv_key(&wif).expect("Failed to decode WIF");
        assert_eq!(secret, recovered);
    }

    #[test]
    fn test_bip39_mnemonic_roundtrip() {
        let secret = [0x42u8; 32];
        let phrase = priv_key_to_mnemonic(&secret).expect("Failed to derive mnemonic");
        let words: Vec<&str> = phrase.split_whitespace().collect();
        assert_eq!(words.len(), 24);
        let recovered = mnemonic_to_priv_key(&phrase).expect("Failed to recover key from mnemonic");
        assert_eq!(secret, recovered);
    }

    #[test]
    fn test_bip39_mnemonic_12_import() {
        let phrase_12 = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
        let words: Vec<&str> = phrase_12.split_whitespace().collect();
        assert_eq!(words.len(), 12);
        let recovered = mnemonic_to_priv_key(phrase_12).expect("Failed to recover key from 12-word mnemonic");
        assert_ne!(recovered, [0u8; 32]);
    }

    #[test]
    fn test_evm_address_derivation() {
        // Standard test vector: privkey = 1 -> 0x7E5F4552091A69125d5DfCb7b8C2659029395Bdf (checksummed)
        let mut priv_bytes = [0u8; 32];
        priv_bytes[31] = 1;
        let addr = evm_address_from_priv_key(&priv_bytes).expect("Failed to derive EVM address");
        assert_eq!(addr, "0x7E5F4552091A69125d5DfCb7b8C2659029395Bdf");

        let base_key = derive_base_key(&priv_bytes);
        assert_ne!(base_key, priv_bytes);
        let base_addr = evm_address_from_priv_key(&base_key).expect("Base address valid");
        assert!(base_addr.starts_with("0x") && base_addr.len() == 42);
    }

    #[test]
    fn test_bip32_derivation() {
        use ::bip32::{DerivationPath, XPrv};
        use std::str::FromStr as _;
        let phrase = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
        let mnemonic = ::bip39::Mnemonic::parse_normalized(phrase).unwrap();
        let seed = mnemonic.to_seed("");
        let path = DerivationPath::from_str("m/44'/60'/0'/0/0").unwrap();
        let child = XPrv::derive_from_path(&seed, &path).unwrap();
        let priv_key: [u8; 32] = child.private_key().to_bytes().into();
        let addr = evm_address_from_priv_key(&priv_key).unwrap();
        // Known Ethereum BIP-44 address for 'abandon ... about' at m/44'/60'/0'/0/0:
        // 0x9858EfFD232B4033E47d90003D41EC34EcaEda94
        assert_eq!(addr, "0x9858EfFD232B4033E47d90003D41EC34EcaEda94");
    }

    #[test]
    fn test_unified_bip39_derivation() {
        let (mnemonic, tru_kp, base_priv, base_addr) = generate_unified_vault();
        assert_eq!(mnemonic.split_whitespace().count(), 24);
        assert!(tru_kp.address.starts_with('T'));
        assert!(base_addr.starts_with("0x") && base_addr.len() == 42);

        // Deterministic recovery for account 0
        let (rec_tru, rec_base_priv, rec_base_addr) = derive_unified_vault_from_mnemonic(&mnemonic).unwrap();
        assert_eq!(tru_kp.address, rec_tru.address);
        assert_eq!(tru_kp.priv_key, rec_tru.priv_key);
        assert_eq!(base_priv, rec_base_priv);
        assert_eq!(base_addr, rec_base_addr);

        // Multi-account derivation (account 1) differs from account 0
        let (tru_kp_1, base_priv_1, base_addr_1) = derive_unified_vault_from_mnemonic_index(&mnemonic, 1).unwrap();
        assert_ne!(tru_kp.address, tru_kp_1.address);
        assert_ne!(base_addr, base_addr_1);
        assert_ne!(tru_kp.priv_key, tru_kp_1.priv_key);
        assert_ne!(base_priv, base_priv_1);
    }

    #[test]
    fn test_solana_derivation() {
        let phrase = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
        let (sol_priv_0, sol_addr_0) = derive_solana_wallet_from_mnemonic_index(phrase, 0).unwrap();
        assert_eq!(sol_priv_0.len(), 32);
        assert!(!sol_addr_0.is_empty());

        let (sol_priv_1, sol_addr_1) = derive_solana_wallet_from_mnemonic_index(phrase, 1).unwrap();
        assert_ne!(sol_priv_0, sol_priv_1);
        assert_ne!(sol_addr_0, sol_addr_1);

        let (sol_kp_b58_0, sol_b58_addr_0) = derive_solana_keypair_base58_from_mnemonic_index(phrase, 0).unwrap();
        assert_eq!(sol_b58_addr_0, sol_addr_0);
        assert!(!sol_kp_b58_0.is_empty());
    }

    #[test]
    fn test_is_valid_swap_hash160_rejects_zero_and_zero_secret() {
        assert_eq!(hash160(&[0u8; 32]), HASH160_ZERO_SECRET);
        assert_eq!(hex::encode(HASH160_ZERO_SECRET), HASH160_ZERO_SECRET_HEX);
        assert!(!is_valid_swap_hash160(&[0u8; 20]));
        assert!(!is_valid_swap_hash160(&HASH160_ZERO_SECRET));
        let valid_secret = generate_secret();
        assert_ne!(valid_secret, [0u8; 32]);
        assert!(is_valid_swap_hash160(&hash160(&valid_secret)));
    }
}
