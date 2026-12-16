use std::time::{SystemTime, UNIX_EPOCH};
use tracing::info;

use crate::core::keys::{
    derive_base_wallet_from_mnemonic_index, derive_solana_address_from_mnemonic_index,
    derive_tru_wallet_from_mnemonic_index,
};
use crate::wallet::keystore::types::{AccountSummary, VaultAccountData, VaultWalletData};
use crate::wallet::keystore::EncryptedVault;

/// Normalizes a user-supplied BIP-39 mnemonic (collapses whitespace and ASCII lowercases)
/// so mobile keyboard autocapitalization or line wraps do not break key derivation.
pub(crate) fn normalize_seed_phrase(phrase: &str) -> zeroize::Zeroizing<String> {
    let mut out = zeroize::Zeroizing::new(String::with_capacity(phrase.len()));
    for (idx, word) in phrase.split_whitespace().enumerate() {
        if idx > 0 {
            out.push(' ');
        }
        for c in word.chars() {
            out.push(c.to_ascii_lowercase());
        }
    }
    out
}

impl EncryptedVault {
    /// Imports a 12-word or 24-word BIP-39 mnemonic seed phrase into the vault with optional derivation index.
    pub fn import_seed_phrase(
        &mut self,
        phrase: &str,
        derivation_index: Option<u32>,
        custom_name: Option<String>,
    ) -> Result<AccountSummary, String> {
        let clean_phrase = normalize_seed_phrase(phrase);
        let d_idx = derivation_index.unwrap_or(0);
        let mut tru_kp = derive_tru_wallet_from_mnemonic_index(&clean_phrase, d_idx)?;
        let (base_priv_key, base_address) = match derive_base_wallet_from_mnemonic_index(&clean_phrase, d_idx) {
            Ok(pair) => pair,
            Err(e) => {
                zeroize::Zeroize::zeroize(&mut tru_kp.priv_key);
                return Err(e);
            }
        };
        let base_priv_key = zeroize::Zeroizing::new(base_priv_key);
        let sol_addr = match derive_solana_address_from_mnemonic_index(&clean_phrase, d_idx) {
            Ok(addr) => addr,
            Err(e) => {
                zeroize::Zeroize::zeroize(&mut tru_kp.priv_key);
                return Err(format!("Solana derivation failed: {}", e));
            }
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        let valid_custom_name = custom_name
            .map(|n| n.trim().to_string())
            .filter(|n| !n.is_empty() && n.len() <= 64);
        let backup_wallet = self.wallet.clone();
        let summary = if let Some(w) = &mut self.wallet {
            let existing_idx = w
                .accounts
                .iter()
                .position(|a| a.address == tru_kp.address && a.base_address == base_address);
            let target_idx = if let Some(pos) = existing_idx {
                w.accounts[pos].mnemonic = clean_phrase.as_str().to_string();
                w.accounts[pos].derivation_index = d_idx;
                if let Some(name) = valid_custom_name {
                    w.accounts[pos].name = name;
                }
                w.accounts[pos].index
            } else {
                if w.accounts.len() >= 64 {
                    zeroize::Zeroize::zeroize(&mut tru_kp.priv_key);
                    return Err("Maximum account limit reached (64 accounts per vault)".to_string());
                }
                let next_index = w
                    .accounts
                    .iter()
                    .map(|a| a.index)
                    .max()
                    .unwrap_or(0)
                    .max(self.records.iter().map(|r| r.account_index).max().unwrap_or(0))
                    .saturating_add(1);
                let acc_name = valid_custom_name.unwrap_or_else(|| {
                    if d_idx > 0 {
                        let sub_len = std::cmp::min(base_address.len(), 8);
                        format!(
                            "Account {} (#{}: {})",
                            next_index + 1,
                            d_idx,
                            &base_address[..sub_len]
                        )
                    } else {
                        format!("Account {}", next_index + 1)
                    }
                });
                let new_acc = VaultAccountData {
                    index: next_index,
                    name: acc_name,
                    priv_key: tru_kp.priv_key,
                    address: tru_kp.address.clone(),
                    base_priv_key: *base_priv_key,
                    base_address: base_address.clone(),
                    created_at: now,
                    mnemonic: clean_phrase.as_str().to_string(),
                    derivation_index: d_idx,
                };
                w.accounts.push(new_acc);
                next_index
            };

            w.active_account_index = target_idx;
            w.priv_key = tru_kp.priv_key;
            w.address = tru_kp.address.clone();
            w.base_priv_key = *base_priv_key;
            w.base_address = base_address.clone();
            let target_name = w
                .accounts
                .iter()
                .find(|a| a.index == target_idx)
                .map(|a| a.name.clone())
                .unwrap_or_else(|| format!("Account {}", target_idx + 1));

            AccountSummary {
                index: target_idx,
                name: target_name,
                address: tru_kp.address.clone(),
                base_address,
                solana_address: sol_addr,
                is_active: true,
                derivation_index: d_idx,
            }
        } else {
            let acc_name = valid_custom_name.unwrap_or_else(|| {
                if d_idx > 0 {
                    let sub_len = std::cmp::min(base_address.len(), 8);
                    format!("Account 1 (#{}: {})", d_idx, &base_address[..sub_len])
                } else {
                    "Account 1".to_string()
                }
            });
            let default_acc = VaultAccountData {
                index: 0,
                name: acc_name.clone(),
                priv_key: tru_kp.priv_key,
                address: tru_kp.address.clone(),
                base_priv_key: *base_priv_key,
                base_address: base_address.clone(),
                created_at: now,
                mnemonic: clean_phrase.as_str().to_string(),
                derivation_index: d_idx,
            };

            self.wallet = Some(VaultWalletData {
                priv_key: tru_kp.priv_key,
                address: tru_kp.address.clone(),
                base_priv_key: *base_priv_key,
                base_address: base_address.clone(),
                base_mnemonic: clean_phrase.as_str().to_string(),
                created_at: now,
                active_account_index: 0,
                accounts: vec![default_acc],
            });

            AccountSummary {
                index: 0,
                name: acc_name,
                address: tru_kp.address.clone(),
                base_address,
                solana_address: sol_addr,
                is_active: true,
                derivation_index: d_idx,
            }
        };

        zeroize::Zeroize::zeroize(&mut tru_kp.priv_key);
        drop(base_priv_key);
        if let Err(e) = self.save() {
            self.wallet = backup_wallet;
            return Err(e);
        }
        info!("[VAULT] Imported account '{}' (index: {}, d_idx: {}) with mnemonic (TRU: {}, Base: {}, Solana: {})", summary.name, summary.index, summary.derivation_index, summary.address, summary.base_address, summary.solana_address);
        Ok(summary)
    }
}

