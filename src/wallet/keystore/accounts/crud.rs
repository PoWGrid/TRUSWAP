use std::time::{SystemTime, UNIX_EPOCH};
use tracing::info;

use crate::core::keys::{
    derive_solana_address_from_mnemonic, derive_solana_address_from_mnemonic_index,
    derive_unified_vault_from_mnemonic, generate_master_mnemonic_24,
};
use crate::wallet::keystore::types::{AccountSummary, VaultAccountData};
use crate::wallet::keystore::EncryptedVault;

impl EncryptedVault {
    /// Returns the list of all configured accounts with their status.
    pub fn get_accounts(&mut self) -> Result<Vec<AccountSummary>, String> {
        self.get_or_create_wallet()?;
        if let Some(w) = &self.wallet {
            let active_idx = w.active_account_index;
            Ok(w.accounts
                .iter()
                .map(|a| {
                    let mnem = if !a.mnemonic.is_empty() {
                        &a.mnemonic
                    } else {
                        &w.base_mnemonic
                    };
                    let sol_addr =
                        derive_solana_address_from_mnemonic_index(mnem, a.derivation_index)
                            .unwrap_or_default();
                    AccountSummary {
                        index: a.index,
                        name: a.name.clone(),
                        address: a.address.clone(),
                        base_address: a.base_address.clone(),
                        solana_address: sol_addr,
                        is_active: a.index == active_idx,
                        derivation_index: a.derivation_index,
                    }
                })
                .collect())
        } else {
            Err("Wallet not initialized".to_string())
        }
    }

    /// Derives and creates a new account with a brand-new independent 24-word BIP-39 seed phrase.
    pub fn create_account(&mut self, custom_name: Option<String>) -> Result<AccountSummary, String> {
        let clean_name = custom_name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty());
        if let Some(ref n) = clean_name {
            if n.len() > 64 {
                return Err("Account name cannot exceed 64 characters".to_string());
            }
        }
        self.get_or_create_wallet()?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        if let Some(w) = &mut self.wallet {
            if w.accounts.len() >= 64 {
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
            let new_mnemonic = zeroize::Zeroizing::new(generate_master_mnemonic_24());
            let (mut kp, mut bpk, baddr) = derive_unified_vault_from_mnemonic(&new_mnemonic)?;
            let sol_addr = match derive_solana_address_from_mnemonic(&new_mnemonic) {
                Ok(addr) => addr,
                Err(e) => {
                    zeroize::Zeroize::zeroize(&mut kp.priv_key);
                    zeroize::Zeroize::zeroize(&mut bpk);
                    return Err(format!("Solana derivation failed: {}", e));
                }
            };
            let acc_name = clean_name.unwrap_or_else(|| format!("Account {}", next_index + 1));

            let acc = VaultAccountData {
                index: next_index,
                name: acc_name.clone(),
                priv_key: kp.priv_key,
                address: kp.address.clone(),
                base_priv_key: bpk,
                base_address: baddr.clone(),
                created_at: now,
                mnemonic: new_mnemonic.as_str().to_string(),
                derivation_index: 0,
            };
            zeroize::Zeroize::zeroize(&mut kp.priv_key);
            zeroize::Zeroize::zeroize(&mut bpk);
            let backup_wallet = w.clone();
            w.accounts.push(acc);
            if let Err(e) = self.save() {
                self.wallet = Some(backup_wallet);
                return Err(e);
            }
            info!("[VAULT] Created new account '{}' (index: {}) with new unique 24-word seed phrase (TRU: {}, Base: {}, Solana: {})", acc_name, next_index, kp.address, baddr, sol_addr);
            Ok(AccountSummary {
                index: next_index,
                name: acc_name,
                address: kp.address.clone(),
                base_address: baddr,
                solana_address: sol_addr,
                is_active: false,
                derivation_index: 0,
            })
        } else {
            Err("Wallet not initialized".to_string())
        }
    }

    /// Switches the active account to the given index.
    pub fn switch_account(&mut self, index: u32) -> Result<AccountSummary, String> {
        self.get_or_create_wallet()?;
        if let Some(w) = &mut self.wallet {
            let acc = w
                .accounts
                .iter()
                .find(|a| a.index == index)
                .cloned()
                .ok_or_else(|| format!("Account with index {} not found", index))?;

            let backup_wallet = w.clone();
            w.active_account_index = index;
            w.priv_key = acc.priv_key;
            w.address = acc.address.clone();
            w.base_priv_key = acc.base_priv_key;
            w.base_address = acc.base_address.clone();
            let mnem = if !acc.mnemonic.is_empty() {
                &acc.mnemonic
            } else {
                &w.base_mnemonic
            };
            let sol_addr = derive_solana_address_from_mnemonic_index(mnem, acc.derivation_index)
                .unwrap_or_default();
            if let Err(e) = self.save() {
                self.wallet = Some(backup_wallet);
                return Err(e);
            }
            info!("[VAULT] Switched active account to '{}' (index: {}, TRU: {}, Base: {}, Solana: {})", acc.name, index, acc.address, acc.base_address, sol_addr);
            Ok(AccountSummary {
                index: acc.index,
                name: acc.name.clone(),
                address: acc.address.clone(),
                base_address: acc.base_address.clone(),
                solana_address: sol_addr,
                is_active: true,
                derivation_index: acc.derivation_index,
            })
        } else {
            Err("Wallet not initialized".to_string())
        }
    }

    /// Renames an account.
    pub fn rename_account(&mut self, index: u32, new_name: &str) -> Result<AccountSummary, String> {
        let trimmed = new_name.trim();
        if trimmed.is_empty() || trimmed.len() > 64 {
            return Err("Account name cannot be empty or exceed 64 characters".to_string());
        }
        self.get_or_create_wallet()?;
        if let Some(w) = &mut self.wallet {
            let backup_wallet = w.clone();
            let active_idx = w.active_account_index;
            let acc = w
                .accounts
                .iter_mut()
                .find(|a| a.index == index)
                .ok_or_else(|| format!("Account with index {} not found", index))?;
            acc.name = trimmed.to_string();
            let mnem = if !acc.mnemonic.is_empty() {
                &acc.mnemonic
            } else {
                &w.base_mnemonic
            };
            let sol_addr = derive_solana_address_from_mnemonic_index(mnem, acc.derivation_index)
                .unwrap_or_default();
            let summary = AccountSummary {
                index: acc.index,
                name: acc.name.clone(),
                address: acc.address.clone(),
                base_address: acc.base_address.clone(),
                solana_address: sol_addr,
                is_active: active_idx == acc.index,
                derivation_index: acc.derivation_index,
            };
            if let Err(e) = self.save() {
                self.wallet = Some(backup_wallet);
                return Err(e);
            }
            Ok(summary)
        } else {
            Err("Wallet not initialized".to_string())
        }
    }

    /// Deletes an account from the vault.
    pub fn delete_account(&mut self, index: u32) -> Result<AccountSummary, String> {
        self.get_or_create_wallet()?;
        if self
            .records
            .iter()
            .any(|r| r.account_index == index && (r.status == 0 || r.status == 3 || r.status == 4))
        {
            return Err("Cannot delete account with active in-flight atomic swaps or pending withdrawals. Wait for completion or refund first.".to_string());
        }
        if let Some(w) = &mut self.wallet {
            if w.accounts.len() <= 1 {
                return Err("Cannot delete the only remaining account in the vault".to_string());
            }

            let pos = w
                .accounts
                .iter()
                .position(|a| a.index == index)
                .ok_or_else(|| format!("Account with index {} not found", index))?;

            let backup_wallet = w.clone();
            let mut deleted = w.accounts.remove(pos);

            if w.active_account_index == index {
                let first = w.accounts[0].clone();
                w.active_account_index = first.index;
                w.priv_key = first.priv_key;
                w.address = first.address.clone();
                w.base_priv_key = first.base_priv_key;
                w.base_address = first.base_address.clone();
                info!("[VAULT] Switched active account to '{}' (index: {}) after deleting previous active account", first.name, first.index);
            }

            let active_acc = w
                .accounts
                .iter()
                .find(|a| a.index == w.active_account_index)
                .cloned()
                .unwrap_or_else(|| w.accounts[0].clone());

            // Never retain a deleted Account 0's (or matching deleted account's) mnemonic in vault-level `w.base_mnemonic`.
            if deleted.index == 0
                || (!deleted.mnemonic.is_empty() && w.base_mnemonic == deleted.mnemonic)
            {
                zeroize::Zeroize::zeroize(&mut w.base_mnemonic);
                w.base_mnemonic = active_acc.mnemonic.clone();
            }

            let mnem = if !active_acc.mnemonic.is_empty() {
                &active_acc.mnemonic
            } else {
                &w.base_mnemonic
            };
            let sol_addr =
                derive_solana_address_from_mnemonic_index(mnem, active_acc.derivation_index)
                    .unwrap_or_default();

            if let Err(e) = self.save() {
                self.wallet = Some(backup_wallet);
                return Err(e);
            }
            info!("[VAULT] Deleted account '{}' (index: {}, TRU: {}, Base: {})", deleted.name, deleted.index, deleted.address, deleted.base_address);
            zeroize::Zeroize::zeroize(&mut deleted.priv_key);
            zeroize::Zeroize::zeroize(&mut deleted.base_priv_key);
            zeroize::Zeroize::zeroize(&mut deleted.mnemonic);

            Ok(AccountSummary {
                index: active_acc.index,
                name: active_acc.name.clone(),
                address: active_acc.address.clone(),
                base_address: active_acc.base_address.clone(),
                solana_address: sol_addr,
                is_active: true,
                derivation_index: active_acc.derivation_index,
            })
        } else {
            Err("Wallet not initialized".to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::wallet::keystore::{EncryptedVault, SwapRecord};

    #[test]
    fn test_delete_account_blocked_during_pending_withdrawal() {
        let temp_dir = std::env::temp_dir().join(format!("truswap_del_pending_{}", rand::random::<u32>()));
        let mut vault = EncryptedVault::open(&temp_dir).unwrap();
        let _ = vault.get_or_create_wallet().unwrap();
        let acc2 = vault.create_account(Some("SolPending".to_string())).unwrap();
        vault.records.push(SwapRecord {
            swap_id: [0x99u8; 32], secret: [0u8; 32], hash160: [0x88u8; 20],
            direction: 3, step: 0, status: 4, tru_atoms: 0, usdc_atomic: 1_000_000,
            timelock: 0, created_at: 1_750_000_000, beneficiary: String::new(), account_index: acc2.index,
        });
        assert!(vault.delete_account(acc2.index).is_err(), "status=4 PendingWithdrawal must block delete_account");
        vault.records[0].status = 1;
        assert!(vault.delete_account(acc2.index).is_ok());
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_delete_account_zero_when_another_account_exists() {
        let temp_dir = std::env::temp_dir().join(format!("truswap_del_zero_{}", rand::random::<u32>()));
        let mut vault = EncryptedVault::open(&temp_dir).unwrap();
        let _ = vault.get_or_create_wallet().unwrap();
        assert!(vault.delete_account(0).is_err(), "Cannot delete sole remaining account 0");

        let acc1 = vault.create_account(Some("MainImported".to_string())).unwrap();
        assert_eq!(acc1.index, 1);
        vault.switch_account(acc1.index).unwrap();

        let remaining = vault.delete_account(0).expect("Deleting account 0 when another exists must succeed");
        assert_eq!(remaining.index, acc1.index);
        assert_eq!(remaining.address, acc1.address);

        // Reopen vault from disk and verify account 1 is sole active account with clean base_mnemonic
        let mut reopened = EncryptedVault::open(&temp_dir).unwrap();
        let accs = reopened.get_accounts().unwrap();
        assert_eq!(accs.len(), 1);
        assert_eq!(accs[0].index, acc1.index);
        assert!(accs[0].is_active);
        assert_eq!(accs[0].address, acc1.address);
        assert!(reopened.delete_account(acc1.index).is_err(), "Sole remaining account 1 must not be deletable");
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_create_account_does_not_reuse_deleted_account_index_with_records() {
        let temp_dir = std::env::temp_dir().join(format!("truswap_acc_idx_{}", rand::random::<u32>()));
        let mut vault = EncryptedVault::open(&temp_dir).unwrap();
        let _ = vault.get_or_create_wallet().unwrap();
        let acc1 = vault.create_account(Some("Transient".to_string())).unwrap();
        assert_eq!(acc1.index, 1);
        vault.records.push(SwapRecord {
            swap_id: [0x77u8; 32],
            secret: [0u8; 32],
            hash160: [0x66u8; 20],
            direction: 1,
            step: 4,
            status: 1, // settled
            tru_atoms: 100_000_000,
            usdc_atomic: 1_000_000,
            timelock: 0,
            created_at: 1_750_000_000,
            beneficiary: String::new(),
            account_index: acc1.index,
        });
        vault.save_records(&vault.records.clone()).unwrap();
        vault.delete_account(acc1.index).unwrap();

        let acc_next = vault.create_account(Some("Fresh".to_string())).unwrap();
        assert!(
            acc_next.index > acc1.index,
            "New account index ({}) must never reuse deleted index {} referenced by historical SwapRecords",
            acc_next.index,
            acc1.index
        );
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_create_account_enforces_64_account_limit_and_reopens_cleanly() {
        let temp_dir = std::env::temp_dir().join(format!("truswap_acc_cap_{}", rand::random::<u32>()));
        let mut vault = EncryptedVault::open(&temp_dir).unwrap();
        vault.get_or_create_wallet().unwrap();
        for i in 1..64 {
            vault.create_account(Some(format!("Acc {}", i))).unwrap();
        }
        assert_eq!(vault.get_accounts().unwrap().len(), 64);
        let err = vault.create_account(Some("Overflow".to_string())).unwrap_err();
        assert!(err.contains("64"), "65th account must fail with 64-account cap error, got: {}", err);

        // Must reopen cleanly from disk without triggering parser limit failure
        let mut reopened = EncryptedVault::open(&temp_dir).expect("64-account vault must reopen cleanly");
        assert_eq!(reopened.get_accounts().unwrap().len(), 64);
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_delete_account_blocks_status_3_pending_claim() {
        let temp_dir = std::env::temp_dir().join(format!("truswap_del_st3_{}", rand::random::<u32>()));
        let mut vault = EncryptedVault::open(&temp_dir).unwrap();
        vault.get_or_create_wallet().unwrap();
        let acc1 = vault.create_account(Some("PendingClaimAcc".to_string())).unwrap();
        vault.records.push(crate::wallet::keystore::SwapRecord {
            swap_id: [0x33; 32],
            secret: [0x44; 32],
            hash160: [0x55; 20],
            direction: 1,
            step: 3,
            status: 3, // PendingClaim
            tru_atoms: 100_000_000,
            usdc_atomic: 1_000_000,
            timelock: 1_900_000_000,
            created_at: 1_700_000_000,
            beneficiary: String::new(),
            account_index: acc1.index,
        });
        vault.save_records(&vault.records.clone()).unwrap();
        let err = vault.delete_account(acc1.index).unwrap_err();
        assert!(
            err.contains("active in-flight"),
            "Deleting account with status == 3 (PendingClaim) must be rejected, got: {}",
            err
        );
        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}

