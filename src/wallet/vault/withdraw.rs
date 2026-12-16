use tracing::info;
use zeroize::Zeroize;

use super::client::TruLiteClient;

struct SecretKeyPairGuard(crate::crypto::KeyPair);

impl Drop for SecretKeyPairGuard {
    fn drop(&mut self) {
        self.0.priv_key.zeroize();
    }
}

impl TruLiteClient {
    /// Withdraws TRU coins to an external address using available vault UTXOs.
    /// Performs exact byte-by-byte fee calculation with +10 atoms buffer.
    pub async fn withdraw_with_utxos(
        &self,
        target_address: &str,
        amount_tru: f64,
        available_utxos: Vec<crate::tru_p2p::scanner::UtxoEntry>,
        account_index: Option<u32>,
    ) -> Result<(String, Vec<String>, Option<crate::tru_p2p::scanner::UtxoEntry>), String> {
        let _spend_guard = self.utxo_spend_mutex.lock().await;
        self.withdraw_with_utxos_unlocked(target_address, amount_tru, available_utxos, account_index)
            .await
    }

    /// Executes a TRU withdrawal assuming the caller already holds `utxo_spend_mutex` (`tru_lock_mutex`).
    pub(crate) async fn withdraw_with_utxos_unlocked(
        &self,
        target_address: &str,
        amount_tru: f64,
        available_utxos: Vec<crate::tru_p2p::scanner::UtxoEntry>,
        account_index: Option<u32>,
    ) -> Result<(String, Vec<String>, Option<crate::tru_p2p::scanner::UtxoEntry>), String> {
        let amount_atoms = crate::core::units::tru_to_atoms(amount_tru)
            .map_err(|e| format!("Invalid withdrawal amount: {}", e))?;
        if amount_atoms < Self::DUST_LIMIT_ATOMS {
            return Err(format!(
                "Withdrawal amount must be at least {} atoms ({:.8} TRU) to satisfy network dust limit",
                Self::DUST_LIMIT_ATOMS,
                crate::core::units::atoms_to_tru(Self::DUST_LIMIT_ATOMS)
            ));
        }

        let (kp_guard, vault_spk) = {
            let mut vault = self.vault.lock().await;
            let target_acc = account_index.unwrap_or_else(|| vault.get_active_account_index());
            let (mut priv_arr, addr, _) = vault.get_account_tru_key(target_acc)?;
            let kp = crate::crypto::keypair_from_bytes(&priv_arr)?;
            priv_arr.zeroize();
            let spk = crate::crypto::address_to_script_pubkey(&addr)?;
            (SecretKeyPairGuard(kp), spk)
        };
        let kp = &kp_guard.0;

        // Ensure target address is valid TRU P2PKH or Quantum WOTS+
        let clean_target = target_address.trim();
        if clean_target.is_empty() {
            return Err("Target withdrawal address cannot be empty".to_string());
        }
        let target_spk = crate::crypto::address_to_script_pubkey(clean_target)?;
        if target_spk == vault_spk {
            return Err("Self-transfer not allowed: target address matches sender vault address".to_string());
        }

        // Account for larger output scripts (e.g., 69B or 104B quantum WOTS+ destinations vs 25B P2PKH)
        let target_extra_bytes = target_spk.len().saturating_sub(25) as u64;

        // Detect if sweep (withdrawing total available balance minus 1-output fee, capped to MAX_SELECTABLE_UTXOS)
        if available_utxos.is_empty() {
            return Err("No spendable UTXOs available in vault".to_string());
        }
        let sweep_candidate_utxos = if available_utxos.len() > Self::MAX_SELECTABLE_UTXOS {
            &available_utxos[..Self::MAX_SELECTABLE_UTXOS]
        } else {
            &available_utxos[..]
        };
        let total_available: u64 = sweep_candidate_utxos
            .iter()
            .map(|u| u.amount_atoms)
            .fold(0u64, u64::saturating_add);
        if amount_atoms > total_available {
            return Err(format!(
                "Insufficient spendable balance: have {:.8} TRU, requested {:.8} TRU",
                crate::core::units::atoms_to_tru(total_available),
                amount_tru
            ));
        }
        let sweep_fee_atoms = (crate::crypto::estimate_tx_vsize(
            sweep_candidate_utxos.len().max(1),
            1,
            0,
        ) as u64)
            .saturating_add(target_extra_bytes)
            .saturating_add(10);
        let is_sweep = amount_atoms >= total_available.saturating_sub(sweep_fee_atoms);

        // Select UTXOs (strictly capped to MAX_SELECTABLE_UTXOS = 999 to respect consensus limit)
        let mut selected = Vec::new();
        let mut accumulated_atoms = 0u64;
        if is_sweep {
            selected = sweep_candidate_utxos.to_vec();
            accumulated_atoms = total_available;
        } else {
            for u in available_utxos {
                if selected.len() >= Self::MAX_SELECTABLE_UTXOS {
                    break;
                }
                selected.push(u.clone());
                accumulated_atoms = accumulated_atoms.saturating_add(u.amount_atoms);
                let est_fee = (crate::crypto::estimate_tx_vsize(
                    selected.len(),
                    2,
                    0,
                ) as u64)
                    .saturating_add(target_extra_bytes)
                    .saturating_add(10);
                if accumulated_atoms >= amount_atoms.saturating_add(est_fee) {
                    break;
                }
            }
        }

        let vin_count = selected.len();
        if vin_count == 0 {
            return Err("No spendable UTXOs available in vault".to_string());
        }

        let est_vout_count = if is_sweep { 1 } else { 2 };
        let est_fee_atoms = (crate::crypto::estimate_tx_vsize(
            vin_count,
            est_vout_count,
            0,
        ) as u64)
            .saturating_add(target_extra_bytes)
            .saturating_add(10);
        if is_sweep {
            if accumulated_atoms <= est_fee_atoms {
                return Err(format!(
                    "Insufficient spendable balance to cover fee: have {:.8} TRU, needed {:.8} TRU fee",
                    crate::core::units::atoms_to_tru(accumulated_atoms),
                    crate::core::units::atoms_to_tru(est_fee_atoms)
                ));
            }
        } else if accumulated_atoms < amount_atoms.saturating_add(est_fee_atoms) {
            return Err(format!(
                "Insufficient spendable balance: have {:.8} TRU, needed {:.8} TRU + {:.8} TRU estimated fee",
                crate::core::units::atoms_to_tru(accumulated_atoms),
                amount_tru,
                crate::core::units::atoms_to_tru(est_fee_atoms)
            ));
        }

        let send_atoms = if is_sweep {
            accumulated_atoms.saturating_sub(est_fee_atoms)
        } else {
            amount_atoms
        };

        // Build raw transaction
        let mut tx = crate::crypto::RawTransaction::new();
        for u in &selected {
            tx.inputs.push(crate::crypto::TxInput {
                txid: u.txid.clone(),
                vout: u.vout,
                script_sig: Vec::new(),
                sequence: 0xffffffff,
                pub_key: Vec::new(),
            });
        }

        // Output 0: recipient
        tx.outputs.push(crate::crypto::TxOutput {
            amount_atoms: send_atoms,
            script_pubkey: target_spk,
        });

        // Output 1: change (if not sweep and above dust limit)
        let trial_change = accumulated_atoms.saturating_sub(amount_atoms.saturating_add(est_fee_atoms));
        if !is_sweep && trial_change >= Self::DUST_LIMIT_ATOMS {
            tx.outputs.push(crate::crypto::TxOutput {
                amount_atoms: trial_change,
                script_pubkey: vault_spk.clone(),
            });
        }

        let (exact_fee_atoms, final_change) = Self::converge_tx_fee_and_change(
            &mut tx,
            accumulated_atoms,
            amount_atoms,
            1,
            is_sweep,
            0,
            &vault_spk,
            &kp.priv_key,
            &kp.pub_key,
        )?;

        let final_raw = tx.serialize_binary();
        let txid = tx.compute_txid();
        let raw_hex = hex::encode(&final_raw);
        let pipe_str = tx.to_pipe_string(&txid);

        info!(
            "[TRU-LITE] Withdrawal transaction signed! TXID: {}, size: {} bytes, fee: {} atoms, is_sweep: {}",
            txid, final_raw.len(), exact_fee_atoms, is_sweep
        );

        // Broadcast to TRU P2P network
        self.broadcast_raw_tx(&txid, &raw_hex, Some(&pipe_str)).await?;

        let spent_outpoints: Vec<String> = selected
            .iter()
            .map(|u| format!("{}:{}", u.txid, u.vout))
            .collect();

        let change_entry = if tx.outputs.len() == 2 && final_change >= Self::DUST_LIMIT_ATOMS {
            Some(crate::tru_p2p::scanner::UtxoEntry {
                txid: txid.clone(),
                vout: 1,
                amount_atoms: final_change,
                amount_tru: crate::core::units::atoms_to_tru(final_change),
                block_height: 0,
                script_pubkey: hex::encode(&vault_spk),
            })
        } else {
            None
        };

        drop(kp_guard);
        Ok((txid, spent_outpoints, change_entry))
    }

    /// Convenience wrapper for withdrawal supplying available spendable UTXOs.
    pub async fn withdraw(
        &self,
        target_address: &str,
        amount_tru: f64,
        available_utxos: Vec<crate::tru_p2p::scanner::UtxoEntry>,
        account_index: Option<u32>,
    ) -> Result<String, String> {
        self.withdraw_with_utxos(target_address, amount_tru, available_utxos, account_index)
            .await
            .map(|(txid, _, _)| txid)
    }
}

#[cfg(test)]
mod tests {
    use super::SecretKeyPairGuard;

    #[test]
    fn test_secret_keypair_guard_and_saturating_math() {
        let mut guard = SecretKeyPairGuard(crate::crypto::KeyPair {
            priv_key: [0xA5u8; 32],
            pub_key: [0u8; 33],
            address: String::new(),
        });
        assert_eq!(guard.0.priv_key[0], 0xA5);
        zeroize::Zeroize::zeroize(&mut guard.0.priv_key);
        assert_eq!(guard.0.priv_key, [0u8; 32]);
        drop(guard);

        let large_amounts = [u64::MAX - 50, 500u64];
        let total = large_amounts.iter().copied().fold(0u64, u64::saturating_add);
        assert_eq!(total, u64::MAX);
        assert_eq!(total.saturating_sub(u64::MAX.saturating_add(10)), 0);
    }

    #[tokio::test]
    async fn test_withdraw_over_balance_rejects_instead_of_sweeping() {
        let tmp_dir = std::env::temp_dir().join(format!("truswap_wd_over_{}", rand::random::<u64>()));
        let mut v = crate::wallet::keystore::EncryptedVault::open(&tmp_dir).unwrap();
        let kp = v.get_or_create_wallet().unwrap();
        let other = crate::core::keys::generate_keypair();
        let vault = std::sync::Arc::new(tokio::sync::Mutex::new(v));
        let p2p = std::sync::Arc::new(crate::tru_p2p::TruP2PNode::new(vec![]));
        let client = crate::wallet::vault::TruLiteClient::new(p2p, vault);
        let spk = crate::core::script::tru_address_to_spk(&kp.address).unwrap();
        let utxos = vec![crate::tru_p2p::scanner::UtxoEntry {
            txid: "11".repeat(32),
            vout: 0,
            amount_atoms: 1_000_000_000, // 10 TRU
            amount_tru: 10.0,
            block_height: 10,
            script_pubkey: spk,
        }];

        let err = client
            .withdraw_with_utxos(&other.address, 500.0, utxos, Some(0))
            .await
            .unwrap_err();
        let _ = std::fs::remove_dir_all(&tmp_dir);
        assert!(
            err.contains("Insufficient spendable balance"),
            "Requesting 500 TRU with 10 TRU balance must fail instead of sweeping; got: {}",
            err
        );
    }
}

