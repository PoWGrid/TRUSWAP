use std::time::{SystemTime, UNIX_EPOCH};
use tracing::info;
use zeroize::{Zeroize, Zeroizing};

use crate::core::keys::{
    derive_base_mnemonic_12, derive_base_wallet_from_mnemonic,
    derive_solana_address_from_mnemonic_index, derive_solana_keypair_base58_from_mnemonic_index,
    derive_unified_vault_from_mnemonic, evm_address_from_priv_key, generate_base_mnemonic_12,
    priv_key_to_wif,
};
use crate::wallet::keystore::types::{
    AccountSummary, VaultAccountData, VaultWalletData, WalletExport,
};
use crate::wallet::keystore::EncryptedVault;

fn sync_active_base_wallet(w: &mut VaultWalletData, base_priv_key: [u8; 32], base_address: &str) {
    w.base_priv_key = base_priv_key;
    w.base_address = base_address.to_string();
    let active_idx = w.active_account_index;
    let target_pos = w
        .accounts
        .iter()
        .position(|a| a.index == active_idx)
        .or(if w.accounts.is_empty() { None } else { Some(0) });
    if let Some(pos) = target_pos {
        let acc = &mut w.accounts[pos];
        acc.base_priv_key = base_priv_key;
        acc.base_address = base_address.to_string();
    }
}

impl EncryptedVault {
    /// Generates a new independent Base EVM wallet inside the vault with a 12-word seed phrase.
    pub fn regenerate_base_wallet(&mut self) -> Result<String, String> {
        self.get_or_create_wallet()?;
        let mut base_mnemonic = generate_base_mnemonic_12();
        let (mut base_priv_key, base_address) = match derive_base_wallet_from_mnemonic(&base_mnemonic) {
            Ok(pair) => pair,
            Err(e) => {
                base_mnemonic.zeroize();
                return Err(e);
            }
        };

        if let Some(w) = &mut self.wallet {
            let backup_wallet = w.clone();
            if !w.base_mnemonic.is_empty() {
                for acc in &mut w.accounts {
                    if acc.mnemonic.is_empty() {
                        acc.mnemonic = w.base_mnemonic.clone();
                    }
                }
            }
            w.base_mnemonic = base_mnemonic;
            sync_active_base_wallet(w, base_priv_key, &base_address);
            base_priv_key.zeroize();
            if let Err(e) = self.save() {
                self.wallet = Some(backup_wallet);
                return Err(e);
            }
            info!("[VAULT] Regenerated independent Base wallet: {}", base_address);
            Ok(base_address)
        } else {
            base_mnemonic.zeroize();
            base_priv_key.zeroize();
            Err("Wallet not initialized".to_string())
        }
    }

    /// Sets or resets the master 12-word (or 24-word) BIP-39 mnemonic phrase for the vault.
    pub fn set_master_mnemonic(&mut self, phrase: &str) -> Result<(String, String), String> {
        if self
            .records
            .iter()
            .any(|r| r.status == 0 || r.status == 3 || r.status == 4)
        {
            return Err(
                "Cannot reset master mnemonic while active swaps or pending withdrawals exist. Wait for completion or refund first."
                    .to_string(),
            );
        }
        let clean_phrase = super::import::normalize_seed_phrase(phrase);
        if clean_phrase.len() > 255 {
            return Err("Normalized mnemonic exceeds 255-byte vault storage limit".to_string());
        }
        let (mut tru_kp, mut base_priv_key, base_address) =
            derive_unified_vault_from_mnemonic(&clean_phrase)?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        let default_acc = VaultAccountData {
            index: 0,
            name: "Account 1".to_string(),
            priv_key: tru_kp.priv_key,
            address: tru_kp.address.clone(),
            base_priv_key,
            base_address: base_address.clone(),
            created_at: now,
            mnemonic: clean_phrase.as_str().to_string(),
            derivation_index: 0,
        };

        let backup_wallet = self.wallet.clone();
        self.wallet = Some(VaultWalletData {
            priv_key: tru_kp.priv_key,
            address: tru_kp.address.clone(),
            base_priv_key,
            base_address: base_address.clone(),
            base_mnemonic: clean_phrase.as_str().to_string(),
            created_at: now,
            active_account_index: 0,
            accounts: vec![default_acc],
        });
        let ret_tru = tru_kp.address.clone();
        tru_kp.priv_key.zeroize();
        base_priv_key.zeroize();

        if let Err(e) = self.save() {
            self.wallet = backup_wallet;
            return Err(e);
        }
        info!("[VAULT] Reset master BIP-39 mnemonic phrase (TRU: {}, Base: {})", ret_tru, base_address);
        Ok((ret_tru, base_address))
    }

    /// Allows setting or importing a specific 12-word or 24-word Base BIP-39 mnemonic phrase into the vault.
    pub fn set_base_mnemonic(&mut self, phrase: &str) -> Result<String, String> {
        let acc = self.import_seed_phrase(phrase, Some(0), None)?;
        Ok(acc.base_address)
    }

    /// Parses a Base EVM hex private key (`0x` or `0X`, optional whitespace), rejecting invalid lengths and all-zero keys.
    pub(crate) fn parse_base_priv_key_hex(priv_key_hex: &str) -> Result<[u8; 32], String> {
        let trimmed = priv_key_hex.trim();
        let clean = trimmed
            .strip_prefix("0x")
            .or_else(|| trimmed.strip_prefix("0X"))
            .unwrap_or(trimmed);
        let mut bytes = hex::decode(clean).map_err(|e| format!("Invalid hex: {}", e))?;
        if bytes.len() != 32 {
            bytes.zeroize();
            return Err("Base private key must be exactly 32 bytes (64 hex characters)".to_string());
        }
        let mut arr = [0u8; 32];
        arr.copy_from_slice(&bytes);
        bytes.zeroize();
        if arr.iter().all(|&b| b == 0) {
            return Err("Base private key cannot be all zeroes".to_string());
        }
        Ok(arr)
    }

    /// Allows setting or importing a specific Base EVM private key into the vault.
    pub fn set_base_priv_key(&mut self, priv_key_hex: &str) -> Result<String, String> {
        let mut arr = Self::parse_base_priv_key_hex(priv_key_hex)?;
        let addr = match evm_address_from_priv_key(&arr) {
            Ok(a) => a,
            Err(e) => {
                arr.zeroize();
                return Err(e);
            }
        };

        if let Err(e) = self.get_or_create_wallet() {
            arr.zeroize();
            return Err(e);
        }
        if let Some(w) = &mut self.wallet {
            let backup_wallet = w.clone();
            if !w.base_mnemonic.is_empty() {
                for acc in &mut w.accounts {
                    if acc.mnemonic.is_empty() {
                        acc.mnemonic = w.base_mnemonic.clone();
                    }
                }
            }
            // Preserve master base_mnemonic rather than zeroizing it, maintaining backup integrity
            sync_active_base_wallet(w, arr, &addr);
            arr.zeroize();
            if let Err(e) = self.save() {
                self.wallet = Some(backup_wallet);
                return Err(e);
            }
            info!("[VAULT] Imported Base wallet: {}", addr);
            Ok(addr)
        } else {
            arr.zeroize();
            Err("Wallet not initialized".to_string())
        }
    }

    /// Exports public address, private key (Hex & WIF), unified master BIP-39 mnemonic phrase, and accounts list.
    pub fn export_wallet(&mut self) -> Result<WalletExport, String> {
        let mut kp = self.get_or_create_wallet()?;
        let priv_key_wif = priv_key_to_wif(&kp.priv_key);
        let priv_key_hex = hex::encode(kp.priv_key);
        let address = kp.address.clone();
        let pub_key_hex = hex::encode(kp.pub_key);
        kp.priv_key.zeroize();

        let (
            base_address,
            base_priv_key_hex,
            master_mnemonic,
            exported_base_mnemonic,
            solana_address,
            solana_priv_key_base58,
            active_idx,
            accounts,
        ) = if let Some(w) = &self.wallet {
            let active_acc = w
                .accounts
                .iter()
                .find(|a| a.index == w.active_account_index)
                .cloned()
                .unwrap_or_else(|| w.accounts[0].clone());

            let mnem = Zeroizing::new(if !active_acc.mnemonic.is_empty() {
                active_acc.mnemonic.clone()
            } else if !w.base_mnemonic.is_empty() {
                w.base_mnemonic.clone()
            } else {
                derive_base_mnemonic_12(&active_acc.priv_key)
            });

            let base_mnem_export = if !w.base_mnemonic.is_empty()
                && derive_base_wallet_from_mnemonic(&w.base_mnemonic)
                    .map(|(mut pk, a)| {
                        pk.zeroize();
                        a.eq_ignore_ascii_case(&active_acc.base_address)
                    })
                    .unwrap_or(false)
            {
                w.base_mnemonic.clone()
            } else if !mnem.is_empty()
                && crate::core::keys::derive_base_wallet_from_mnemonic_index(
                    &mnem,
                    active_acc.derivation_index,
                )
                .map(|(mut pk, a)| {
                    pk.zeroize();
                    a.eq_ignore_ascii_case(&active_acc.base_address)
                })
                .unwrap_or(false)
            {
                mnem.as_str().to_string()
            } else {
                String::new()
            };

            let (sol_priv, sol_addr) = if !mnem.is_empty() {
                derive_solana_keypair_base58_from_mnemonic_index(&mnem, active_acc.derivation_index)
                    .unwrap_or_default()
            } else {
                (String::new(), String::new())
            };

            let acc_summaries = w
                .accounts
                .iter()
                .map(|a| {
                    let acc_m = if !a.mnemonic.is_empty() {
                        &a.mnemonic
                    } else {
                        &w.base_mnemonic
                    };
                    let sa = derive_solana_address_from_mnemonic_index(acc_m, a.derivation_index)
                        .unwrap_or_default();
                    AccountSummary {
                        index: a.index,
                        name: a.name.clone(),
                        address: a.address.clone(),
                        base_address: a.base_address.clone(),
                        solana_address: sa,
                        is_active: a.index == w.active_account_index,
                        derivation_index: a.derivation_index,
                    }
                })
                .collect();

            (
                active_acc.base_address.clone(),
                format!("0x{}", hex::encode(active_acc.base_priv_key)),
                mnem.as_str().to_string(),
                base_mnem_export,
                sol_addr,
                sol_priv,
                w.active_account_index,
                acc_summaries,
            )
        } else {
            (
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                0,
                Vec::new(),
            )
        };

        Ok(WalletExport {
            address,
            pub_key_hex,
            priv_key_hex,
            priv_key_wif,
            mnemonic: master_mnemonic,
            base_address,
            base_priv_key_hex,
            base_mnemonic: exported_base_mnemonic,
            solana_address,
            solana_priv_key_base58,
            active_account_index: active_idx,
            accounts,
        })
    }
}


#[cfg(test)]
mod v69_export_tests {
    use super::super::super::EncryptedVault;

    #[test]
    fn test_parse_base_priv_key_hex_handles_upper_0x_and_rejects_zero() {
        let key_hex = format!(" 0X{} ", "ab".repeat(32));
        let parsed = EncryptedVault::parse_base_priv_key_hex(&key_hex).unwrap();
        assert_eq!(parsed, [0xabu8; 32]);

        let zero_hex = format!("0X{}", "00".repeat(32));
        assert!(EncryptedVault::parse_base_priv_key_hex(&zero_hex).is_err());
        assert!(EncryptedVault::parse_base_priv_key_hex("0X1234").is_err());
    }
}
