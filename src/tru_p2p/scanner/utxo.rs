use std::sync::atomic::Ordering;

use super::types::UtxoEntry;
use super::BlockScanner;

impl BlockScanner {
    pub async fn set_vault_address(&self, address: &str) {
        if let Some(spk) = crate::crypto::tru_address_to_spk(address) {
            *self.vault_address.write().await = Some(address.to_string());
            *self.vault_spk.write().await = Some(spk.clone());

            // 1. Clear previous vault confirmed & mempool UTXOs, while preserving unexpired
            // `local:<ts>` in-flight spend locks so account switching cannot expose just-spent UTXOs.
            // Canonical lock order matching reorg/prune/mempool_evict: vault_utxos -> vault_mempool_spends -> vault_mempool_utxos
            let mut v_utxos = self.vault_utxos.write().await;
            v_utxos.clear();
            let now_sec = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            let mut v_spends = self.vault_mempool_spends.write().await;
            v_spends.retain(|_, v| {
                v.strip_prefix("local:")
                    .and_then(|ts| ts.parse::<u64>().ok())
                    .map(|ts| now_sec.saturating_sub(ts) <= 3600)
                    .unwrap_or(false)
            });
            let mut v_mempool = self.vault_mempool_utxos.write().await;
            v_mempool.clear();

            // 2. Rebuild vault_utxos from address_utxos index for the new address
            let addr_utxos = self.address_utxos.read().await;
            let tx_cache = self.tx_cache.read().await;
            let cb_heights = self.coinbase_heights.read().await;
            let current_height = self
                .verified_height
                .load(Ordering::Relaxed)
                .max(self.scanned_height.load(Ordering::Relaxed)) as u32;

            for (utxo_id, (owner_addr, amount_atoms)) in addr_utxos.iter() {
                if owner_addr == address {
                    if let Some((txid, vout_str)) = utxo_id.split_once(':') {
                        if let Ok(vout) = vout_str.parse::<u32>() {
                            let block_height = tx_cache
                                .get(&txid.to_lowercase())
                                .and_then(|tx| tx.block_height)
                                .unwrap_or(current_height);
                            let script_pubkey = tx_cache
                                .get(&txid.to_lowercase())
                                .and_then(|tx| {
                                    tx.outputs
                                        .iter()
                                        .find(|o| o.vout == vout)
                                        .map(|o| o.script_pubkey.clone())
                                    })
                                .unwrap_or_else(|| spk.clone());

                            v_utxos.insert(
                                utxo_id.clone(),
                                UtxoEntry {
                                    txid: txid.to_string(),
                                    vout,
                                    amount_atoms: *amount_atoms,
                                    amount_tru: crate::core::units::atoms_to_tru(*amount_atoms),
                                    block_height,
                                    script_pubkey,
                                },
                            );
                        }
                    }
                }
            }

            // Check live mempool for verified unconfirmed outputs and spends for the new vault address
            let mempool = self.mempool.read().await;
            for entry in mempool.values() {
                if !entry.inputs_verified {
                    continue;
                }
                for out in &entry.outputs {
                    if let Some(ref addr) = out.address {
                        if addr == address {
                            let op = format!("{}:{}", entry.txid, out.vout);
                            v_mempool.insert(
                                op,
                                UtxoEntry {
                                    txid: entry.txid.clone(),
                                    vout: out.vout,
                                    amount_atoms: out.amount_atoms,
                                    amount_tru: crate::core::units::atoms_to_tru(out.amount_atoms),
                                    block_height: 0,
                                    script_pubkey: out.script_pubkey.clone(),
                                },
                            );
                        }
                    }
                }
                for op in &entry.spent_inputs {
                    if v_utxos.contains_key(op) {
                        v_spends.insert(op.clone(), entry.txid.clone());
                    }
                }
            }
            for entry in mempool.values() {
                if !entry.inputs_verified {
                    continue;
                }
                for op in &entry.spent_inputs {
                    v_mempool.remove(op);
                }
            }

            // 3. Immediately set vault_balance_atoms respecting pending mempool spends & coinbase maturity
            let spendable_atoms = super::tx_verify::sum_mature_vault_atoms(
                &v_utxos, Some(&v_spends), current_height, &tx_cache, &cb_heights,
            );
            self.vault_balance_atoms.store(spendable_atoms, Ordering::Relaxed);
        }
    }

    /// Recomputes `vault_balance_atoms` using mature, non-WOTS+, non-mempool-spent UTXOs.
    pub(crate) async fn refresh_mature_vault_balance(&self, min_height: u32) {
        let eff_h = self
            .verified_height
            .load(Ordering::Relaxed)
            .max(self.scanned_height.load(Ordering::Relaxed))
            .max(min_height as u64) as u32;
        let v_utxos = self.vault_utxos.read().await;
        let v_spends = self.vault_mempool_spends.read().await;
        let tx_cache = self.tx_cache.read().await;
        let cb_heights = self.coinbase_heights.read().await;
        let spendable_atoms = super::tx_verify::sum_mature_vault_atoms(
            &v_utxos,
            Some(&v_spends),
            eff_h,
            &tx_cache,
            &cb_heights,
        );
        self.vault_balance_atoms
            .store(spendable_atoms, Ordering::Relaxed);
    }

    pub fn vault_balance_atoms(&self) -> u64 {
        self.vault_balance_atoms.load(Ordering::Relaxed)
    }

    pub fn vault_confirmed_balance_atoms(&self) -> u64 {
        self.vault_balance_atoms.load(Ordering::Relaxed)
    }

    pub async fn vault_unconfirmed_balance_atoms(&self) -> u64 {
        let lock_conf = self.vault_utxos.read().await;
        let lock_mempool = self.vault_mempool_utxos.read().await;
        lock_mempool
            .iter()
            .filter(|(op, _)| !lock_conf.contains_key(*op))
            .map(|(_, u)| u.amount_atoms)
            .sum()
    }

    pub fn vault_balance_tru(&self) -> f64 {
        crate::core::units::atoms_to_tru(self.vault_balance_atoms.load(Ordering::Relaxed))
    }

    pub async fn vault_address(&self) -> Option<String> {
        self.vault_address.read().await.clone()
    }

    /// Returns only on-chain confirmed spendable UTXOs (required by TRU core node policy)
    pub async fn get_vault_spendable_utxos(&self) -> Vec<UtxoEntry> {
        let eff_h = self.verified_height.load(Ordering::Relaxed).max(self.scanned_height.load(Ordering::Relaxed)) as u32;
        let lock_conf = self.vault_utxos.read().await;
        let lock_spends = self.vault_mempool_spends.read().await;
        let tx_cache = self.tx_cache.read().await;
        let cb_heights = self.coinbase_heights.read().await;
        let mut list = super::tx_verify::filter_mature_vault_utxos(
            &lock_conf, &lock_spends, eff_h, &tx_cache, &cb_heights,
        );
        list.sort_by_key(|a| std::cmp::Reverse(a.block_height));
        list
    }

    pub async fn get_vault_utxos(&self) -> Vec<UtxoEntry> {
        let eff_h = self.verified_height.load(Ordering::Relaxed).max(self.scanned_height.load(Ordering::Relaxed)) as u32;
        let lock_conf = self.vault_utxos.read().await;
        let lock_spends = self.vault_mempool_spends.read().await;
        let lock_mempool = self.vault_mempool_utxos.read().await;
        let tx_cache = self.tx_cache.read().await;
        let cb_heights = self.coinbase_heights.read().await;
        let mut list = super::tx_verify::filter_mature_vault_utxos(
            &lock_conf, &lock_spends, eff_h, &tx_cache, &cb_heights,
        );
        for (op, entry) in lock_mempool.iter() {
            if !lock_conf.contains_key(op) && !lock_spends.contains_key(op) {
                list.push(entry.clone());
            }
        }
        // Sort: confirmed first (higher block_height), then unconfirmed change
        list.sort_by_key(|a| std::cmp::Reverse(a.block_height));
        list
    }

    pub async fn add_vault_mempool_utxo(&self, entry: UtxoEntry) {
        let active_spk = self.vault_spk.read().await.clone();
        let entry_spk = entry.script_pubkey.trim();
        if entry_spk.is_empty() {
            return;
        }
        // Strictly scope `vault_mempool_utxos` to the active vault scriptPubKey so change
        // from non-active accounts never inflates the active account's unconfirmed balance.
        let matches_active = active_spk
            .as_deref()
            .map(|s| entry_spk.eq_ignore_ascii_case(s.trim()))
            .unwrap_or(false);
        if !matches_active {
            return;
        }
        let op = format!("{}:{}", entry.txid.to_lowercase(), entry.vout);
        let mut lock = self.vault_mempool_utxos.write().await;
        lock.insert(op, entry);
    }

    pub async fn mark_spent_outpoints(&self, outpoints: &[String]) {
        if outpoints.is_empty() {
            return;
        }
        let now_sec = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let local_marker = format!("local:{}", now_sec);
        // Canonical lock order: vault_utxos -> vault_mempool_spends -> vault_mempool_utxos -> address_utxos.
        // Preserve confirmed UTXOs in `vault_utxos` and `address_utxos` so P2P mempool echoes of our own
        // transaction verify `inputs_verified = true` cleanly and block indexing keeps full undo/balance deltas.
        {
            let utxos = self.vault_utxos.read().await;
            let mut spends = self.vault_mempool_spends.write().await;
            {
                let mut mempool_utxos = self.vault_mempool_utxos.write().await;
                let addr_utxos = self.address_utxos.read().await;
                for op in outpoints {
                    if utxos.contains_key(op) || addr_utxos.contains_key(op) {
                        spends.entry(op.clone()).or_insert_with(|| local_marker.clone());
                    }
                    mempool_utxos.remove(op);
                }
            }
            let eff_h = self.verified_height.load(Ordering::Relaxed).max(self.scanned_height.load(Ordering::Relaxed)) as u32;
            let tx_cache = self.tx_cache.read().await;
            let cb_heights = self.coinbase_heights.read().await;
            let total_atoms = super::tx_verify::sum_mature_vault_atoms(
                &utxos, Some(&spends), eff_h, &tx_cache, &cb_heights,
            );
            self.vault_balance_atoms.store(total_atoms, Ordering::Relaxed);
        }
    }

    /// Filters out mempool-spent outputs, outputs below MIN_OUTPUT_DUST_ATOMS (546),
    /// and non-P2PKH scripts (tokens/HTLCs/contracts) for a designated TRU address.
    pub async fn get_spendable_utxos_for_address(&self, target_addr: &str) -> Vec<UtxoEntry> {
        let q = target_addr.trim();
        if q.is_empty() {
            return Vec::new();
        }

        let mut mempool_spent: std::collections::HashSet<String> = {
            let spends = self.vault_mempool_spends.read().await;
            spends.keys().map(|s| s.to_lowercase()).collect()
        };
        {
            let mem = self.mempool.read().await;
            mempool_spent.extend(
                mem.values()
                    .filter(|e| e.inputs_verified)
                    .flat_map(|e| e.spent_inputs.iter().map(|s| s.to_lowercase())),
            );
        };

        let u_lock = self.address_utxos.read().await;
        let tx_cache = self.tx_cache.read().await;
        let cb_heights = self.coinbase_heights.read().await;
        let current_height = self
            .verified_height
            .load(Ordering::Relaxed)
            .max(self.scanned_height.load(Ordering::Relaxed)) as u32;

        let mut utxos = Vec::new();

        for (utxo_id, (addr, atoms)) in u_lock.iter() {
            if addr == q {
                if *atoms < 546 || mempool_spent.contains(&utxo_id.to_lowercase()) {
                    continue;
                }

                if let Some((txid, vout_str)) = utxo_id.split_once(':') {
                    if let Ok(vout) = vout_str.parse::<u32>() {
                        let mut spk_hex = String::new();
                        let mut block_height = current_height;

                        if let Some(cached_tx) = tx_cache.get(&txid.to_lowercase()) {
                            block_height = cached_tx.block_height.unwrap_or(current_height);
                            if let Some(out) = cached_tx.outputs.iter().find(|o| o.vout == vout) {
                                spk_hex = out.script_pubkey.clone();
                            }
                        }
                        if !super::tx_verify::is_coinbase_utxo_mature(
                            txid,
                            block_height,
                            current_height,
                            &tx_cache,
                            &cb_heights,
                        ) {
                            continue;
                        }

                        if spk_hex.is_empty() {
                            if let Some(spk) = crate::crypto::tru_address_to_spk(addr) {
                                spk_hex = spk;
                            }
                        }

                        let clean_spk = spk_hex.trim().to_lowercase();
                        let is_p2pkh = clean_spk.starts_with("76a914") && clean_spk.ends_with("88ac") && clean_spk.len() == 50;
                        if is_p2pkh && !super::tx_verify::is_wots_spk(&clean_spk) && !spk_hex.is_empty() {
                            utxos.push(UtxoEntry {
                                txid: txid.to_string(),
                                vout,
                                amount_atoms: *atoms,
                                amount_tru: crate::core::units::atoms_to_tru(*atoms),
                                block_height,
                                script_pubkey: spk_hex,
                            });
                        }
                    }
                }
            }
        }

        // Sort descending by amount_atoms (largest-first strategy)
        utxos.sort_by_key(|a| std::cmp::Reverse(a.amount_atoms));
        utxos
    }

    /// Returns total confirmed (including immature coinbase, excluding mempool-spent)
    /// plus verified incoming unconfirmed mempool TRU atoms for `target_addr`.
    pub async fn get_total_and_unconfirmed_atoms_for_address(&self, target_addr: &str) -> u64 {
        let q = target_addr.trim();
        if q.is_empty() {
            return 0;
        }
        let target_spk = crate::crypto::tru_address_to_spk(q);
        // Read and release `mempool` BEFORE acquiring `address_utxos` (prevents AB-BA deadlock with rollback_to_height).
        let mut mempool_spent: std::collections::HashSet<String> = {
            let spends = self.vault_mempool_spends.read().await;
            spends.keys().map(|s| s.to_lowercase()).collect()
        };
        let mempool_incoming = {
            let mempool = self.mempool.read().await;
            mempool_spent.extend(
                mempool
                    .values()
                    .filter(|e| e.inputs_verified)
                    .flat_map(|e| e.spent_inputs.iter().map(|s| s.to_lowercase())),
            );
            let mut incoming = 0u64;
            for entry in mempool.values() {
                if !entry.inputs_verified {
                    continue;
                }
                for out in &entry.outputs {
                    if out.amount_atoms > 0 {
                        let addr_match = out.address.as_deref() == Some(q);
                        let spk_match = target_spk
                            .as_ref()
                            .map(|s| out.script_pubkey.eq_ignore_ascii_case(s))
                            .unwrap_or(false);
                        if addr_match || spk_match {
                            incoming = incoming.saturating_add(out.amount_atoms);
                        }
                    }
                }
            }
            incoming
        };
        let mut total_atoms = mempool_incoming;
        {
            let u_lock = self.address_utxos.read().await;
            for (utxo_id, (addr, atoms)) in u_lock.iter() {
                if addr == q && *atoms > 0 && !mempool_spent.contains(&utxo_id.to_lowercase()) {
                    total_atoms = total_atoms.saturating_add(*atoms);
                }
            }
        }
        total_atoms
    }

    /// Returns JSON-formatted address UTXOs for explorer API
    pub async fn get_address_utxos(&self, target_addr: &str) -> Vec<serde_json::Value> {
        self.get_spendable_utxos_for_address(target_addr).await.into_iter().map(|u| {
            serde_json::json!({
                "txid": u.txid,
                "vout": u.vout,
                "amount_atoms": u.amount_atoms,
                "amount_tru": u.amount_tru,
                "script_pubkey": u.script_pubkey,
            })
        }).collect()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use crate::swap::orderbook::Orderbook;
    use crate::tru_p2p::client::TruP2PNode;
    use crate::tru_p2p::scanner::types::{MempoolEntry, MempoolOutput};
    use crate::tru_p2p::scanner::BlockScanner;

    #[tokio::test]
    async fn test_set_vault_address_and_queries_ignore_unverified_mempool_txs() {
        let p2p = Arc::new(TruP2PNode::new(vec![]));
        let ob = Arc::new(Orderbook::new());
        let scanner = BlockScanner::new(p2p, ob);

        let kp = crate::core::keys::generate_keypair();
        let addr = kp.address.clone();
        let spk = crate::crypto::tru_address_to_spk(&addr).expect("valid p2pkh spk");

        let conf_op = format!("{}:0", "aa".repeat(32));
        scanner
            .address_utxos
            .write()
            .await
            .insert(conf_op.clone(), (addr.clone(), 500_000_000));
        scanner.verified_height.store(100, std::sync::atomic::Ordering::Relaxed);

        let mk_entry = |txid: &str, atoms: u64, spent: Vec<String>, verified: bool| MempoolEntry {
            txid: txid.to_string(),
            first_seen_sec: 1_700_000_000,
            size_bytes: 200,
            inputs_count: 1,
            outputs_count: 1,
            total_out_atoms: atoms,
            total_out_tru: crate::core::units::atoms_to_tru(atoms),
            target_amount_atoms: atoms,
            target_amount_tru: crate::core::units::atoms_to_tru(atoms),
            change_amount_atoms: 0,
            change_amount_tru: 0.0,
            is_vault_related: true,
            is_htlc: false,
            is_evolve: false,
            fee_atoms: 1_000,
            fee_tru: 0.00001,
            htlc_hash160: None,
            htlc_timelock: None,
            outputs: vec![MempoolOutput {
                vout: 0,
                amount_atoms: atoms,
                amount_tru: crate::core::units::atoms_to_tru(atoms),
                script_pubkey: spk.clone(),
                address: Some(addr.clone()),
                is_vault: true,
                is_htlc: false,
                is_quantum: false,
            }],
            spent_inputs: spent,
            inputs_verified: verified,
        };

        // Inject an unverified orphan mempool tx attempting to inflate balance AND mark conf_op spent
        let orphan_txid = "bb".repeat(32);
        scanner.mempool.write().await.insert(
            orphan_txid.clone(),
            mk_entry(&orphan_txid, 9_999_000_000, vec![conf_op.clone()], false),
        );

        scanner.set_vault_address(&addr).await;

        assert_eq!(scanner.vault_balance_atoms(), 500_000_000, "Unverified spend must not zero confirmed balance");
        assert_eq!(scanner.vault_unconfirmed_balance_atoms().await, 0, "Unverified output must not inflate unconfirmed balance");
        let spendable = scanner.get_spendable_utxos_for_address(&addr).await;
        assert_eq!(spendable.len(), 1);
        assert_eq!(spendable[0].amount_atoms, 500_000_000);
        assert_eq!(scanner.get_total_and_unconfirmed_atoms_for_address(&addr).await, 500_000_000);

        // Now add a verified mempool tx spending conf_op and creating 123_000_000 change
        let verified_txid = "cc".repeat(32);
        scanner.mempool.write().await.insert(
            verified_txid.clone(),
            mk_entry(&verified_txid, 123_000_000, vec![conf_op.clone()], true),
        );

        scanner.set_vault_address(&addr).await;
        assert_eq!(scanner.vault_balance_atoms(), 0, "Verified mempool spend must deduct confirmed balance");
        assert_eq!(scanner.vault_unconfirmed_balance_atoms().await, 123_000_000, "Verified mempool output must appear in unconfirmed balance");
        assert!(scanner.get_spendable_utxos_for_address(&addr).await.is_empty());
        assert_eq!(scanner.get_total_and_unconfirmed_atoms_for_address(&addr).await, 123_000_000);
    }
}


