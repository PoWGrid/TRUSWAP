use tracing::info;

use super::client::TruLiteClient;

impl TruLiteClient {
    /// Locks TRU funds into the canonical 103-byte HTLC script on the TRU network.
    pub async fn lock_htlc_with_utxos(
        &self,
        amount_tru: f64,
        hash160: &[u8; 20],
        claim_pubkey: &[u8; 33],
        timelock: u32,
        available_utxos: Vec<crate::tru_p2p::scanner::UtxoEntry>,
        account_index: Option<u32>,
    ) -> Result<(String, u32, Vec<String>, Option<crate::tru_p2p::scanner::UtxoEntry>), String> {
        let _spend_guard = self.utxo_spend_mutex.lock().await;
        self.lock_htlc_with_utxos_unlocked(
            amount_tru,
            hash160,
            claim_pubkey,
            timelock,
            available_utxos,
            account_index,
        )
        .await
    }

    /// Executes a TRU HTLC lock assuming the caller already holds `utxo_spend_mutex` (`tru_lock_mutex`).
    pub(crate) async fn lock_htlc_with_utxos_unlocked(
        &self,
        amount_tru: f64,
        hash160: &[u8; 20],
        claim_pubkey: &[u8; 33],
        timelock: u32,
        available_utxos: Vec<crate::tru_p2p::scanner::UtxoEntry>,
        account_index: Option<u32>,
    ) -> Result<(String, u32, Vec<String>, Option<crate::tru_p2p::scanner::UtxoEntry>), String> {
        let deal_atoms = crate::core::units::tru_to_atoms(amount_tru)
            .map_err(|e| format!("Invalid HTLC deal amount: {}", e))?;
        if deal_atoms < Self::DUST_LIMIT_ATOMS {
            return Err(format!(
                "HTLC lock amount must be at least {} atoms ({:.8} TRU) to satisfy network dust limit",
                Self::DUST_LIMIT_ATOMS,
                crate::core::units::atoms_to_tru(Self::DUST_LIMIT_ATOMS)
            ));
        }
        if !crate::core::keys::is_valid_swap_hash160(hash160) {
            return Err("HTLC hash160 cannot be all zeroes or HASH160(0)".to_string());
        }
        if timelock < 500_000_000 {
            return Err("HTLC timelock must be a Unix timestamp (>= 500000000); height-domain CLTV is rejected by TRU-Core".to_string());
        }
        if claim_pubkey == &[0u8; 33]
            || (claim_pubkey[0] != 0x02 && claim_pubkey[0] != 0x03)
            || k256::PublicKey::from_sec1_bytes(claim_pubkey).is_err()
        {
            return Err("Invalid 33-byte compressed secp256k1 claim public key".to_string());
        }

        let now_sec = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as u32;
        if timelock <= now_sec {
            return Err("HTLC timelock timestamp must be in the future".to_string());
        }

        let (kp, vault_spk, all_pubkeys) = {
            let mut vault = self.vault.lock().await;
            let target_acc = account_index.unwrap_or_else(|| vault.get_active_account_index());
            let (mut priv_arr, addr, _) = vault.get_account_tru_key(target_acc)?;
            let kp = crate::crypto::keypair_from_bytes(&priv_arr)?;
            use zeroize::Zeroize;
            priv_arr.zeroize();
            let spk = crate::crypto::address_to_script_pubkey(&addr)?;
            let mut pks = std::collections::HashSet::new();
            pks.insert(kp.pub_key);
            if let Ok(accs) = vault.get_accounts() {
                for a in accs {
                    if let Ok(pk) = vault.get_account_tru_pubkey(a.index) {
                        pks.insert(pk);
                    }
                }
            }
            (kp, spk, pks)
        };

        if all_pubkeys.contains(claim_pubkey) {
            return Err("Self-lock not allowed: claim public key matches a local vault account".to_string());
        }

        // Build canonical 103-byte HTLC script with refund_pubkey = vault account public key
        let htlc_script = Self::build_canonical_htlc_script(hash160, claim_pubkey, &kp.pub_key, timelock);

        // OP_RETURN metadata: TRU_CONTRACT:HTLC_Atomic_Swap_V1 (32 bytes)
        let op_return_spk = hex::decode("6a205452555f434f4e54524143543a48544c435f41746f6d69635f537761705f5631")
            .map_err(|e| e.to_string())?;

        // Select UTXOs (strictly capped to MAX_SELECTABLE_UTXOS = 999)
        let mut selected = Vec::new();
        let mut accumulated_atoms = 0u64;
        let lock_atoms = deal_atoms.saturating_add(Self::HTLC_CLAIM_FEE_SURPLUS_ATOMS);
        for u in available_utxos {
            if selected.len() >= Self::MAX_SELECTABLE_UTXOS {
                break;
            }
            selected.push(u.clone());
            accumulated_atoms = accumulated_atoms.saturating_add(u.amount_atoms);
            let est_fee = (((crate::crypto::estimate_tx_vsize(selected.len(), 1, 1) + 43) as u64) + 10)
                .max(Self::HTLC_LOCK_FEE_ATOMS);
            if accumulated_atoms >= lock_atoms.saturating_add(est_fee) {
                break;
            }
        }

        let vin_count = selected.len();
        if vin_count == 0 {
            return Err("No spendable UTXOs available in vault".to_string());
        }

        let est_fee = (((crate::crypto::estimate_tx_vsize(vin_count, 1, 1) + 43) as u64) + 10)
            .max(Self::HTLC_LOCK_FEE_ATOMS);
        if accumulated_atoms < lock_atoms.saturating_add(est_fee) {
            return Err(format!(
                "Insufficient spendable balance: have {:.8} TRU, needed {:.8} TRU + {} atoms lock fee + {} atoms claim fee",
                crate::core::units::atoms_to_tru(accumulated_atoms),
                amount_tru,
                est_fee,
                Self::HTLC_CLAIM_FEE_SURPLUS_ATOMS
            ));
        }
        let trial_change = accumulated_atoms.saturating_sub(lock_atoms.saturating_add(est_fee));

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

        // Output 0: OP_RETURN metadata
        tx.outputs.push(crate::crypto::TxOutput {
            amount_atoms: 0,
            script_pubkey: op_return_spk,
        });

        // Output 1: HTLC Lock (103-byte script) with surplus fee included
        tx.outputs.push(crate::crypto::TxOutput {
            amount_atoms: lock_atoms,
            script_pubkey: htlc_script.clone(),
        });

        // Output 2: Change (only if above dust limit)
        if trial_change >= Self::DUST_LIMIT_ATOMS {
            tx.outputs.push(crate::crypto::TxOutput {
                amount_atoms: trial_change,
                script_pubkey: vault_spk.clone(),
            });
        }

        let (exact_fee_atoms, final_change) = Self::converge_tx_fee_and_change(
            &mut tx,
            accumulated_atoms,
            lock_atoms,
            2,
            false,
            Self::HTLC_LOCK_FEE_ATOMS,
            &vault_spk,
            &kp.priv_key,
            &kp.pub_key,
        )?;

        let final_raw = tx.serialize_binary();
        let txid = tx.compute_txid();
        let raw_hex = hex::encode(&final_raw);
        let pipe_str = tx.to_pipe_string(&txid);

        info!(
            "[TRU-HTLC] HTLC lock transaction signed! TXID: {}, deal: {:.4} TRU (locked: {} atoms, fee: {} atoms)",
            txid, amount_tru, lock_atoms, exact_fee_atoms
        );

        self.broadcast_raw_tx(&txid, &raw_hex, Some(&pipe_str)).await?;

        let spent_outpoints: Vec<String> = selected
            .iter()
            .map(|u| format!("{}:{}", u.txid, u.vout))
            .collect();

        let change_entry = if tx.outputs.len() == 3 && final_change >= Self::DUST_LIMIT_ATOMS {
            Some(crate::tru_p2p::scanner::UtxoEntry {
                txid: txid.clone(),
                vout: 2,
                amount_atoms: final_change,
                amount_tru: crate::core::units::atoms_to_tru(final_change),
                block_height: 0,
                script_pubkey: hex::encode(&vault_spk),
            })
        } else {
            None
        };

        Ok((txid, 1, spent_outpoints, change_entry))
    }

    /// Constructs the canonical 103-byte TRU HTLC script.
    /// Format:
    /// OP_IF OP_HASH160 <hash160> OP_EQUALVERIFY <claim_pub> OP_CHECKSIG OP_ELSE <timelock> OP_CHECKLOCKTIMEVERIFY OP_DROP <refund_pub> OP_CHECKSIG OP_ENDIF
    pub fn build_canonical_htlc_script(
        hash160: &[u8; 20],
        claim_pubkey: &[u8; 33],
        refund_pubkey: &[u8; 33],
        timelock: u32,
    ) -> Vec<u8> {
        let mut script = Vec::with_capacity(103);
        script.push(0x63); // OP_IF
        script.push(0xa9); // OP_HASH160
        script.push(0x14); // PUSH 20 bytes
        script.extend_from_slice(hash160);
        script.push(0x88); // OP_EQUALVERIFY
        script.push(0x21); // PUSH 33 bytes (compressed pubkey)
        script.extend_from_slice(claim_pubkey);
        script.push(0xac); // OP_CHECKSIG
        script.push(0x67); // OP_ELSE
        script.push(0x04); // PUSH 4 bytes (timelock LE)
        script.extend_from_slice(&timelock.to_le_bytes());
        script.push(0xb1); // OP_CHECKLOCKTIMEVERIFY
        script.push(0x75); // OP_DROP
        script.push(0x21); // PUSH 33 bytes (compressed refund pubkey)
        script.extend_from_slice(refund_pubkey);
        script.push(0xac); // OP_CHECKSIG
        script.push(0x68); // OP_ENDIF
        script
    }
}

