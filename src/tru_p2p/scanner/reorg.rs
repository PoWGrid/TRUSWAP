use std::sync::atomic::Ordering;
use tracing::warn;

use super::types::MAX_REORG_DEPTH;
use super::BlockScanner;
use crate::tru_p2p::wire::BlockProto;

impl BlockScanner {
    /// Rolls back verified blockchain state and local indexes to target_height.
    /// Safely reverts mutations up to MAX_REORG_DEPTH (100 blocks) using block undo records.
    pub async fn rollback_to_height(
        &self,
        target_height: u64,
        all_verified_blocks: &mut Vec<BlockProto>,
        cache_path: &std::path::Path,
    ) {
        let current = self.verified_height.load(Ordering::Relaxed);
        if target_height >= current {
            return;
        }

        let depth = current - target_height;
        warn!(
            "[TRU-REORG-DEFENSE] Rolling back state by {} block(s) from #{} down to #{} (max permitted: {})...",
            depth, current, target_height, MAX_REORG_DEPTH
        );

        let mut undo_lock = self.block_undo_log.write().await;
        let mut vault_utxos = self.vault_utxos.write().await;
        let mut vault_mempool_spends = self.vault_mempool_spends.write().await;
        let mut vault_mempool_utxos = self.vault_mempool_utxos.write().await;
        let mut address_utxos = self.address_utxos.write().await;
        let mut address_balances = self.address_balances.write().await;
        let mut address_received = self.address_total_received.write().await;
        let mut address_sent = self.address_total_sent.write().await;
        let mut address_tx_map = self.address_tx_map.write().await;
        let mut all_swaps = self.all_swaps.write().await;
        let mut tx_cache = self.tx_cache.write().await;
        let mut coinbase_heights = self.coinbase_heights.write().await;
        let mut block_cache = self.block_cache.write().await;
        let mut mempool = self.mempool.write().await;
        let mut used_fallback = false;

        for h in ((target_height + 1)..=current).rev() {
            let h_u32 = h as u32;
            if let Some(undo) = undo_lock.remove(&h_u32) {
                // 1. Vault UTXOs (skip restoring any outpoint that was also created in this reverted block)
                let vault_added_set: std::collections::HashSet<&str> =
                    undo.vault_utxos_added.iter().map(|s| s.as_str()).collect();
                for id in &undo.vault_utxos_added {
                    vault_utxos.remove(id);
                }
                for entry in undo.vault_utxos_spent {
                    let id = format!("{}:{}", entry.txid, entry.vout);
                    if !vault_added_set.contains(id.as_str()) {
                        vault_utxos.insert(id, entry);
                    }
                }

                // 2. Address UTXOs & Balances (skip restoring intra-block created outputs)
                let addr_added_set: std::collections::HashSet<&str> =
                    undo.address_utxos_added.iter().map(|s| s.as_str()).collect();
                for id in &undo.address_utxos_added {
                    if let Some((addr, atoms)) = address_utxos.remove(id) {
                        if let Some(b) = address_balances.get_mut(&addr) {
                            *b = b.saturating_sub(atoms);
                        }
                    }
                }
                for (id, addr, atoms) in undo.address_utxos_spent {
                    if !addr_added_set.contains(id.as_str()) {
                        address_utxos.insert(id, (addr.clone(), atoms));
                        let b = address_balances.entry(addr).or_insert(0);
                        *b = b.saturating_add(atoms);
                    }
                }
                for (addr, atoms) in undo.address_received_deltas {
                    if let Some(r) = address_received.get_mut(&addr) {
                        *r = r.saturating_sub(atoms);
                    }
                }
                for (addr, atoms) in undo.address_sent_deltas {
                    if let Some(s) = address_sent.get_mut(&addr) {
                        *s = s.saturating_sub(atoms);
                    }
                }

                // 3. Swaps: remove disconnected-fork swaps from confirmed index (unconfirmed txs return via mempool)
                for id in &undo.swaps_added {
                    all_swaps.remove(id);
                }
                for (id, prev_status, prev_spent, prev_txid, prev_secret) in undo.swaps_modified {
                    if let Some(s) = all_swaps.get_mut(&id) {
                        s.status = prev_status;
                        s.is_spent = prev_spent;
                        s.spent_by_txid = prev_txid;
                        s.secret_hex = prev_secret;
                    }
                }

                // 4. Caches, Tx Map & Restore to Mempool
                for txid in &undo.txids {
                    coinbase_heights.remove(&txid.to_lowercase());
                    if let Some(mut cached) = tx_cache.remove(&txid.to_lowercase()) {
                        if !cached.is_coinbase {
                            let txid_lower_key = cached.txid.to_lowercase();
                            cached.block_height = None;
                            cached.block_hash = None;
                            cached.confirmations = 0;
                            let total_out_atoms: u64 = cached.outputs.iter().map(|o| o.amount_atoms).sum();
                            let total_out_tru: f64 = cached.outputs.iter().map(|o| o.amount_tru).sum();
                            let target_out = cached.outputs.first();
                            let change_out = cached.outputs.get(1);
                            let is_vault_related = cached.outputs.iter().any(|o| o.is_vault);
                            let is_htlc = cached.outputs.iter().any(|o| o.is_htlc);
                            let mut htlc_hash160: Option<String> = None;
                            let mut htlc_timelock: Option<u32> = if cached.lock_time > 0 {
                                Some(cached.lock_time)
                            } else {
                                None
                            };
                            let mut target_atoms = target_out.map(|o| o.amount_atoms).unwrap_or(0);
                            let mut change_atoms = change_out.map(|o| o.amount_atoms).unwrap_or(0);
                            for o in &cached.outputs {
                                if let Some((h160, tl)) = super::tx_parser::inspect_htlc_script(&o.script_pubkey) {
                                    htlc_hash160 = Some(hex::encode(h160));
                                    htlc_timelock = Some(tl);
                                    target_atoms = o.amount_atoms;
                                    change_atoms = total_out_atoms.saturating_sub(o.amount_atoms);
                                    break;
                                }
                            }
                            let target_tru = crate::core::units::atoms_to_tru(target_atoms);
                            let change_tru = crate::core::units::atoms_to_tru(change_atoms);
                            let mut sum_in = 0u64;
                            let mut all_in_found = !cached.inputs.is_empty();
                            for inp in &cached.inputs {
                                if inp.is_coinbase {
                                    all_in_found = false;
                                    break;
                                }
                                let prev_lower = inp.prev_txid.to_lowercase();
                                let op_key = format!("{}:{}", prev_lower, inp.prev_vout);
                                if let Some((_, a)) = address_utxos.get(&op_key) {
                                    sum_in = sum_in.saturating_add(*a);
                                } else if let Some(prev) = tx_cache.get(&prev_lower) {
                                    if let Some(o) = prev.outputs.get(inp.prev_vout as usize) {
                                        sum_in = sum_in.saturating_add(o.amount_atoms);
                                    } else {
                                        all_in_found = false;
                                        break;
                                    }
                                } else {
                                    all_in_found = false;
                                    break;
                                }
                            }
                            let fee_atoms = if all_in_found && sum_in >= total_out_atoms {
                                sum_in - total_out_atoms
                            } else {
                                0
                            };
                            let fee_tru = crate::core::units::atoms_to_tru(fee_atoms);
                            let spent_inputs: Vec<String> = cached
                                .inputs
                                .iter()
                                .filter(|i| !i.is_coinbase && !i.prev_txid.is_empty())
                                .map(|i| format!("{}:{}", i.prev_txid.to_lowercase(), i.prev_vout))
                                .collect();

                            let mempool_outputs: Vec<super::types::MempoolOutput> = cached
                                .outputs
                                .iter()
                                .map(|o| super::types::MempoolOutput {
                                    vout: o.vout,
                                    amount_atoms: o.amount_atoms,
                                    amount_tru: o.amount_tru,
                                    address: o.address.clone(),
                                    script_pubkey: o.script_pubkey.clone(),
                                    is_vault: o.is_vault,
                                    is_htlc: o.is_htlc,
                                    is_quantum: o.is_quantum,
                                })
                                .collect();

                            if mempool.len() < 5_000 {
                                let txid_lower = cached.txid.to_lowercase();
                                for op in &spent_inputs {
                                    if vault_utxos.contains_key(op) {
                                        vault_mempool_spends.insert(op.clone(), txid_lower.clone());
                                    }
                                }
                                for o in &mempool_outputs {
                                    if o.is_vault {
                                        vault_mempool_utxos.insert(
                                            format!("{}:{}", txid_lower, o.vout),
                                            super::types::UtxoEntry {
                                                txid: txid_lower.clone(),
                                                vout: o.vout,
                                                amount_atoms: o.amount_atoms,
                                                amount_tru: o.amount_tru,
                                                block_height: 0,
                                                script_pubkey: o.script_pubkey.clone(),
                                            },
                                        );
                                    }
                                }
                                let mem_entry = super::types::MempoolEntry {
                                    txid: cached.txid.clone(),
                                    first_seen_sec: cached.timestamp,
                                    size_bytes: 250,
                                    inputs_count: cached.inputs.len(),
                                    outputs_count: cached.outputs.len(),
                                    total_out_atoms,
                                    total_out_tru,
                                    target_amount_atoms: target_atoms,
                                    target_amount_tru: target_tru,
                                    change_amount_atoms: change_atoms,
                                    change_amount_tru: change_tru,
                                    is_vault_related,
                                    is_htlc,
                                    is_evolve: cached.is_evolve,
                                    fee_atoms,
                                    fee_tru,
                                    htlc_hash160,
                                    htlc_timelock,
                                    outputs: mempool_outputs,
                                    spent_inputs,
                                    inputs_verified: true,
                                };
                                mempool.insert(txid_lower, mem_entry);
                                // Re-insert reverted non-coinbase tx into tx_cache as unconfirmed so child
                                // mempool verification and `get_swap_secret` keep working across reorgs.
                                tx_cache.insert(txid_lower_key, cached);
                            }
                        }
                    }
                    for list in address_tx_map.values_mut() {
                        list.retain(|t| t != txid);
                    }
                }
                block_cache.remove(&h_u32);
            } else {
                // Fallback retain if undo record was evicted
                used_fallback = true;
                vault_utxos.retain(|_, u| (u.block_height as u64) <= target_height);
                all_swaps.retain(|_, s| (s.block_height as u64) <= target_height);
                coinbase_heights.retain(|_, &mut bh| (bh as u64) <= target_height);
                let mut reverted_txids = std::collections::HashSet::new();
                if let Some(b) = block_cache.remove(&h_u32) {
                    for tid in b.txids {
                        reverted_txids.insert(tid.to_lowercase());
                    }
                }
                for blk in all_verified_blocks.iter().filter(|b| b.height == h_u32) {
                    for raw in &blk.transactions {
                        if let Some(p) = super::tx_parser::parse_any_tx(raw.as_bytes()) {
                            reverted_txids.insert(p.txid.to_lowercase());
                            for out in &p.outputs {
                                address_utxos.remove(&format!("{}:{}", p.txid, out.vout));
                                address_utxos.remove(&format!("{}:{}", p.txid.to_lowercase(), out.vout));
                            }
                        }
                    }
                }
                let stale_keys: Vec<String> = tx_cache
                    .iter()
                    .filter(|(k, tx)| tx.block_height == Some(h_u32) || reverted_txids.contains(*k))
                    .map(|(k, _)| k.clone())
                    .collect();
                for k in stale_keys {
                    reverted_txids.insert(k.clone());
                    if let Some(cached) = tx_cache.remove(&k) {
                        for out in &cached.outputs {
                            address_utxos.remove(&format!("{}:{}", cached.txid, out.vout));
                        }
                    }
                }
                if !reverted_txids.is_empty() {
                    for list in address_tx_map.values_mut() {
                        list.retain(|t| !reverted_txids.contains(&t.to_lowercase()));
                    }
                }
            }
        }
        if used_fallback {
            address_balances.clear();
            for (addr, atoms) in address_utxos.values() {
                let b = address_balances.entry(addr.clone()).or_insert(0);
                *b = b.saturating_add(*atoms);
            }
            vault_mempool_utxos.clear();
            vault_mempool_spends.clear();
            for (txid_lower, entry) in mempool.iter() {
                if !entry.inputs_verified {
                    continue;
                }
                for o in &entry.outputs {
                    if o.is_vault {
                        vault_mempool_utxos.insert(
                            format!("{}:{}", txid_lower, o.vout),
                            super::types::UtxoEntry {
                                txid: txid_lower.clone(),
                                vout: o.vout,
                                amount_atoms: o.amount_atoms,
                                amount_tru: o.amount_tru,
                                block_height: 0,
                                script_pubkey: o.script_pubkey.clone(),
                            },
                        );
                    }
                }
            }
        }
        for (txid_lower, entry) in mempool.iter() {
            if !entry.inputs_verified {
                continue;
            }
            for op in &entry.spent_inputs {
                vault_mempool_utxos.remove(op);
                if vault_utxos.contains_key(op) {
                    vault_mempool_spends.insert(op.clone(), txid_lower.clone());
                }
            }
        }

        let total_vault = super::tx_verify::sum_mature_vault_atoms(
            &vault_utxos,
            Some(&vault_mempool_spends),
            target_height as u32,
            &tx_cache,
            &coinbase_heights,
        );
        self.vault_balance_atoms.store(total_vault, Ordering::Relaxed);
        self.mempool_count.store(mempool.len() as u64, Ordering::Relaxed);

        all_verified_blocks.retain(|b| (b.height as u64) <= target_height);
        self.truncate_verified_blocks_snapshot(target_height).await;
        let ancestor_hash = all_verified_blocks.last().map(|b| b.hash.clone()).unwrap_or_default();
        {
            let mut hash_lock = self.last_verified_hash.write().await;
            *hash_lock = ancestor_hash;
            let mut r = self.recent_block_hashes.write().await;
            r.retain(|&ht, _| ht <= target_height);
        }
        self.verified_height.store(target_height, Ordering::Relaxed);
        self.scanned_height.store(target_height, Ordering::Relaxed);

        // Explicitly drop all 14 write guards before synchronous gzip compression & disk I/O
        drop(mempool);
        drop(block_cache);
        drop(coinbase_heights);
        drop(tx_cache);
        drop(all_swaps);
        drop(address_tx_map);
        drop(address_sent);
        drop(address_received);
        drop(address_balances);
        drop(address_utxos);
        drop(vault_mempool_utxos);
        drop(vault_mempool_spends);
        drop(vault_utxos);
        drop(undo_lock);

        let _ = crate::tru_p2p::chain_cache::save_cached_chain(cache_path, all_verified_blocks);
    }
}

