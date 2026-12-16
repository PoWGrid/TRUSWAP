use super::types::{SwapRecord, VaultAccountData, VaultWalletData};
use super::EncryptedVault;
use crate::core::keys::{
    derive_solana_address_from_mnemonic_index, derive_solana_wallet_from_mnemonic_index,
    generate_unified_vault, keypair_from_bytes, KeyPair,
};
use std::time::{SystemTime, UNIX_EPOCH};
use tracing::info;

impl EncryptedVault {
    /// Ensures a Unified BIP-39 Vault (TRU + Base) wallet exists in the encrypted vault.
    /// If not present, generates a fresh 24-word master mnemonic seed phrase deriving both TRU and Base EVM wallets.
    pub fn get_or_create_wallet(&mut self) -> Result<KeyPair, String> {
        if let Some(w) = &self.wallet {
            return keypair_from_bytes(&w.priv_key);
        }

        let (mut mnemonic, mut kp, mut base_priv_key, base_address) = generate_unified_vault();

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        let default_account = VaultAccountData {
            index: 0,
            name: "Account 1".to_string(),
            priv_key: kp.priv_key,
            address: kp.address.clone(),
            base_priv_key,
            base_address: base_address.clone(),
            created_at: now,
            mnemonic: mnemonic.clone(),
            derivation_index: 0,
        };

        self.wallet = Some(VaultWalletData {
            priv_key: kp.priv_key,
            address: kp.address.clone(),
            base_priv_key,
            base_address: base_address.clone(),
            base_mnemonic: mnemonic.clone(),
            created_at: now,
            active_account_index: 0,
            accounts: vec![default_account],
        });

        zeroize::Zeroize::zeroize(&mut mnemonic);
        zeroize::Zeroize::zeroize(&mut base_priv_key);
        if let Err(e) = self.save() {
            zeroize::Zeroize::zeroize(&mut kp.priv_key);
            self.wallet = None;
            return Err(e);
        }
        info!("[VAULT] Generated new 24-Word Unified BIP-39 Vault (TRU: {}, Base: {}) in encrypted vault.dat", kp.address, base_address);
        Ok(kp)
    }

    /// Returns the raw 32-byte TRU private key of the vault.
    pub fn get_priv_key(&mut self) -> Result<[u8; 32], String> {
        let kp = self.get_or_create_wallet()?;
        Ok(kp.priv_key)
    }

    /// Returns the 33-byte compressed SECP256k1 public key of the vault.
    pub fn get_pub_key(&mut self) -> Result<[u8; 33], String> {
        let kp = self.get_or_create_wallet()?;
        Ok(kp.pub_key)
    }

    /// Returns the public TRU address of the vault.
    pub fn get_address(&mut self) -> Result<String, String> {
        let kp = self.get_or_create_wallet()?;
        Ok(kp.address.clone())
    }

    /// Returns the raw 32-byte Base EVM private key of the vault.
    pub fn get_base_priv_key(&mut self) -> Result<[u8; 32], String> {
        self.get_or_create_wallet()?;
        if let Some(w) = &self.wallet {
            Ok(w.base_priv_key)
        } else {
            Err("No wallet in vault".to_string())
        }
    }

    /// Returns the public checksummed Base EVM address of the vault.
    pub fn get_base_address(&mut self) -> Result<String, String> {
        self.get_or_create_wallet()?;
        if let Some(w) = &self.wallet {
            Ok(w.base_address.clone())
        } else {
            Err("No wallet in vault".to_string())
        }
    }

    /// Returns the public Solana address for the active account without leaking private keys.
    pub fn get_solana_address(&mut self) -> Result<String, String> {
        self.get_or_create_wallet()?;
        if let Some(w) = &self.wallet {
            let active_acc = w.accounts.iter().find(|a| a.index == w.active_account_index)
                .or_else(|| w.accounts.first())
                .ok_or_else(|| "No accounts in wallet".to_string())?;
            let mnem = if !active_acc.mnemonic.is_empty() {
                &active_acc.mnemonic
            } else {
                &w.base_mnemonic
            };
            derive_solana_address_from_mnemonic_index(mnem, active_acc.derivation_index)
        } else {
            Err("No wallet in vault".to_string())
        }
    }

    /// Returns the raw 32-byte Solana Ed25519 private key for the active account.
    pub fn get_solana_priv_key(&mut self) -> Result<[u8; 32], String> {
        self.get_or_create_wallet()?;
        if let Some(w) = &self.wallet {
            let active_acc = w.accounts.iter().find(|a| a.index == w.active_account_index)
                .or_else(|| w.accounts.first())
                .ok_or_else(|| "No accounts in wallet".to_string())?;
            let mnem = if !active_acc.mnemonic.is_empty() {
                &active_acc.mnemonic
            } else {
                &w.base_mnemonic
            };
            let (priv_key, _) = derive_solana_wallet_from_mnemonic_index(mnem, active_acc.derivation_index)?;
            Ok(priv_key)
        } else {
            Err("No wallet in vault".to_string())
        }
    }

    /// Returns the currently active account index in the vault.
    pub fn get_active_account_index(&self) -> u32 {
        self.wallet.as_ref().map(|w| w.active_account_index).unwrap_or(0)
    }

    /// Returns the TRU private key, address, and 33-byte public key for a designated account index.
    pub fn get_account_tru_key(&mut self, account_index: u32) -> Result<([u8; 32], String, [u8; 33]), String> {
        self.get_or_create_wallet()?;
        if let Some(w) = &self.wallet {
            let acc = w.accounts.iter().find(|a| a.index == account_index)
                .ok_or_else(|| format!("Account with index {} not found in wallet", account_index))?;
            let kp = crate::core::keys::keypair_from_bytes(&acc.priv_key)
                .map_err(|e| format!("Invalid account TRU key: {}", e))?;
            Ok((acc.priv_key, acc.address.clone(), kp.pub_key))
        } else {
            Err("No wallet in vault".to_string())
        }
    }

    /// Returns the public TRU address for a designated account index without exposing private keys.
    pub fn get_account_tru_address(&mut self, account_index: u32) -> Result<String, String> {
        self.get_or_create_wallet()?;
        if let Some(w) = &self.wallet {
            let acc = w.accounts.iter().find(|a| a.index == account_index)
                .ok_or_else(|| format!("Account with index {} not found in wallet", account_index))?;
            Ok(acc.address.clone())
        } else {
            Err("No wallet in vault".to_string())
        }
    }

    /// Returns the public Solana address for a designated account index without exposing private keys.
    pub fn get_account_solana_address(&mut self, account_index: u32) -> Result<String, String> {
        self.get_or_create_wallet()?;
        if let Some(w) = &self.wallet {
            let acc = w.accounts.iter().find(|a| a.index == account_index)
                .ok_or_else(|| format!("Account with index {} not found in wallet", account_index))?;
            let mnem = if !acc.mnemonic.is_empty() {
                &acc.mnemonic
            } else {
                &w.base_mnemonic
            };
            derive_solana_address_from_mnemonic_index(mnem, acc.derivation_index)
        } else {
            Err("No wallet in vault".to_string())
        }
    }

    /// Returns the 33-byte compressed public key for a designated account index without exposing private keys.
    pub fn get_account_tru_pubkey(&mut self, account_index: u32) -> Result<[u8; 33], String> {
        self.get_or_create_wallet()?;
        if let Some(w) = &self.wallet {
            let acc = w.accounts.iter().find(|a| a.index == account_index)
                .ok_or_else(|| format!("Account with index {} not found in wallet", account_index))?;
            let kp = crate::core::keys::keypair_from_bytes(&acc.priv_key)
                .map_err(|e| format!("Invalid account TRU key: {}", e))?;
            Ok(kp.pub_key)
        } else {
            Err("No wallet in vault".to_string())
        }
    }

    /// Returns `(account_index, compressed_pubkey)` pairs for all loaded accounts without mutating or initializing state.
    pub fn get_all_tru_pubkeys(&self) -> Vec<(u32, [u8; 33])> {
        let Some(w) = &self.wallet else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(w.accounts.len().max(1));
        for acc in &w.accounts {
            if let Ok(kp) = crate::core::keys::keypair_from_bytes(&acc.priv_key) {
                out.push((acc.index, kp.pub_key));
            }
        }
        if out.is_empty() && w.priv_key != [0u8; 32] {
            if let Ok(kp) = crate::core::keys::keypair_from_bytes(&w.priv_key) {
                out.push((w.active_account_index, kp.pub_key));
            }
        }
        out
    }

    /// Returns the Solana private key for a designated account index.
    pub fn get_account_solana_priv_key(&mut self, account_index: u32) -> Result<[u8; 32], String> {
        self.get_or_create_wallet()?;
        if let Some(w) = &self.wallet {
            let acc = w.accounts.iter().find(|a| a.index == account_index)
                .ok_or_else(|| format!("Account with index {} not found in wallet", account_index))?;
            let mnem = if !acc.mnemonic.is_empty() {
                &acc.mnemonic
            } else {
                &w.base_mnemonic
            };
            let (priv_key, _) = derive_solana_wallet_from_mnemonic_index(mnem, acc.derivation_index)?;
            Ok(priv_key)
        } else {
            Err("No wallet in vault".to_string())
        }
    }

    /// Returns the Base EVM private key and address for a designated account index.
    pub fn get_account_base_key(&mut self, account_index: u32) -> Result<([u8; 32], String), String> {
        self.get_or_create_wallet()?;
        if let Some(w) = &self.wallet {
            let acc = w.accounts.iter().find(|a| a.index == account_index)
                .ok_or_else(|| format!("Account with index {} not found in wallet", account_index))?;
            Ok((acc.base_priv_key, acc.base_address.clone()))
        } else {
            Err("No wallet in vault".to_string())
        }
    }

    /// Returns the Solana Ed25519 private key and address for a designated account index.
    pub fn get_account_solana_key(&mut self, account_index: u32) -> Result<([u8; 32], String), String> {
        self.get_or_create_wallet()?;
        if let Some(w) = &self.wallet {
            let acc = w.accounts.iter().find(|a| a.index == account_index)
                .ok_or_else(|| format!("Account with index {} not found in wallet", account_index))?;
            let mnem = if !acc.mnemonic.is_empty() {
                &acc.mnemonic
            } else {
                &w.base_mnemonic
            };
            let (priv_key, addr) = derive_solana_wallet_from_mnemonic_index(mnem, acc.derivation_index)?;
            Ok((priv_key, addr))
        } else {
            Err("No wallet in vault".to_string())
        }
    }

    /// Loads all swap records.
    pub fn load_records(&self) -> Result<Vec<SwapRecord>, String> {
        Ok(self.records.clone())
    }

    /// Saves all swap records to disk encrypted and compressed.
    pub fn save_records(&mut self, records: &[SwapRecord]) -> Result<(), String> {
        self.records = records.to_vec();
        self.save()
    }

    /// Persists the verified counterparty compressed TRU pubkey for a swap hash160 in vault.dat.
    pub fn set_counterparty_pubkey(&mut self, hash160: [u8; 20], pubkey_hex: &str) -> Result<(), String> {
        let clean = crate::core::keys::validate_compressed_tru_pubkey_hex(pubkey_hex, None)
            .ok_or_else(|| "Invalid compressed TRU counterparty pubkey".to_string())?;
        self.counterparty_pubkeys.insert(hash160, clean);
        self.save()
    }

    /// Retrieves a persisted counterparty compressed TRU pubkey for a swap hash160.
    pub fn get_counterparty_pubkey(&self, hash160: &[u8; 20]) -> Option<String> {
        self.counterparty_pubkeys.get(hash160).cloned()
    }

    /// Returns a snapshot of all persisted counterparty compressed TRU pubkeys.
    pub fn all_counterparty_pubkeys(&self) -> std::collections::HashMap<[u8; 20], String> {
        self.counterparty_pubkeys.clone()
    }
}

