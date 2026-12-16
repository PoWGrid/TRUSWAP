use std::sync::atomic::Ordering;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::tru_p2p::scanner::types::{
    CachedTruTx, CachedTruTxIn, CachedTruTxOut, DiscoveredTruSwap, UtxoEntry,
};
use crate::tru_p2p::scanner::BlockScanner;

impl BlockScanner {
    /// Retrieves full transaction details with multi-stage fallback (tx_cache, block_cache repair, mempool, all_swaps, vault_utxos)
    pub async fn get_tx_details(&self, txid: &str) -> Option<CachedTruTx> {
        let clean = txid.trim().to_lowercase();
        let tip = self
            .verified_height
            .load(Ordering::Relaxed)
            .max(self.scanned_height.load(Ordering::Relaxed));

        // 1. Check tx_cache for confirmed entry
        {
            let cache = self.tx_cache.read().await;
            if let Some(entry) = cache.get(&clean) {
                if let Some(h) = entry.block_height {
                    let mut res = entry.clone();
                    if tip >= h as u64 {
                        res.confirmations = (tip - h as u64 + 1) as u32;
                    } else {
                        res.confirmations = 1;
                    }
                    return Some(res);
                }
            }
        }

        // 2. Check block_cache (recovers and repairs tx if tx_cache was corrupted or missing).
        // Copy block metadata and DROP block_cache before acquiring tx_cache (prevents AB-BA deadlock).
        let matched_blk = {
            let b_cache = self.block_cache.read().await;
            b_cache
                .values()
                .find(|blk| blk.txids.iter().any(|t| t.eq_ignore_ascii_case(&clean)))
                .map(|blk| (blk.height, blk.hash.clone(), blk.timestamp))
        };
        if let Some((blk_height, blk_hash, blk_timestamp)) = matched_blk {
            let confs = if tip >= blk_height as u64 {
                (tip - blk_height as u64 + 1) as u32
            } else {
                1
            };

            let (inputs, outputs, lock_time, is_evolve, is_quantum) = {
                let cache = self.tx_cache.read().await;
                if let Some(e) = cache.get(&clean) {
                    (
                        e.inputs.clone(),
                        e.outputs.clone(),
                        e.lock_time,
                        e.is_evolve,
                        e.is_quantum,
                    )
                } else {
                    (vec![], vec![], 0, false, false)
                }
            };

            let repaired_tx = CachedTruTx {
                txid: clean.clone(),
                version: 1,
                lock_time,
                is_coinbase: false,
                is_quantum,
                is_evolve,
                block_height: Some(blk_height),
                block_hash: Some(blk_hash),
                confirmations: confs,
                timestamp: blk_timestamp,
                inputs,
                outputs,
            };

            {
                let mut cache = self.tx_cache.write().await;
                cache.insert(clean.clone(), repaired_tx.clone());
            }
            {
                let mut mem = self.mempool.write().await;
                mem.remove(&clean);
                self.mempool_count.store(mem.len() as u64, Ordering::Relaxed);
            }

            return Some(repaired_tx);
        }

        // 3. Check mempool
        {
            let mem = self.mempool.read().await;
            if let Some(entry) = mem.get(&clean) {
                let inputs = entry
                    .spent_inputs
                    .iter()
                    .map(|s| {
                        let parts: Vec<&str> = s.split(':').collect();
                        let prev_txid = parts.first().unwrap_or(&"").to_string();
                        let prev_vout = parts.get(1).and_then(|v| v.parse().ok()).unwrap_or(0);
                        CachedTruTxIn {
                            prev_txid,
                            prev_vout,
                            script_sig: String::new(),
                            is_coinbase: false,
                            is_quantum: false,
                        }
                    })
                    .collect();
                let is_quantum_tx = entry.outputs.iter().any(|o| o.is_quantum);
                let outputs = entry
                    .outputs
                    .iter()
                    .map(|o| {
                        let display_target = o
                            .address
                            .clone()
                            .unwrap_or_else(|| format!("{}:{}", entry.txid, o.vout));
                        CachedTruTxOut {
                            vout: o.vout,
                            amount_atoms: o.amount_atoms,
                            amount_tru: o.amount_tru,
                            script_pubkey: o.script_pubkey.clone(),
                            address: o.address.clone(),
                            display_target,
                            is_htlc: o.is_htlc,
                            is_vault: o.is_vault,
                            is_quantum: o.is_quantum,
                        }
                    })
                    .collect();
                return Some(CachedTruTx {
                    txid: entry.txid.clone(),
                    version: 1,
                    lock_time: entry.htlc_timelock.unwrap_or(0),
                    is_coinbase: false,
                    is_quantum: is_quantum_tx,
                    is_evolve: entry.is_evolve,
                    block_height: None,
                    block_hash: None,
                    confirmations: 0,
                    timestamp: entry.first_seen_sec,
                    inputs,
                    outputs,
                });
            }
        }

        // 4. Fallback to unconfirmed tx_cache entry if still present
        {
            let cache = self.tx_cache.read().await;
            if let Some(entry) = cache.get(&clean) {
                let mut res = entry.clone();
                res.confirmations = 0;
                return Some(res);
            }
        }

        // 5. Check all_swaps
        {
            let swaps = self.all_swaps.read().await;
            let matching_swaps: Vec<DiscoveredTruSwap> = swaps
                .values()
                .filter(|s| s.txid.eq_ignore_ascii_case(&clean))
                .cloned()
                .collect();
            if !matching_swaps.is_empty() {
                let first = &matching_swaps[0];
                let block_h = first.block_height;
                let confs = if block_h > 0 && tip >= block_h as u64 {
                    (tip - block_h as u64 + 1) as u32
                } else {
                    first.confirmations.max(1)
                };
                let block_hash = self
                    .recent_block_hashes
                    .read()
                    .await
                    .get(&(block_h as u64))
                    .cloned();
                let outputs = matching_swaps
                    .iter()
                    .map(|s| CachedTruTxOut {
                        vout: s.vout,
                        amount_atoms: s.amount_atoms,
                        amount_tru: s.amount_tru,
                        script_pubkey: s.raw_script.clone(),
                        address: None,
                        display_target: format!("{}:{}", s.txid, s.vout),
                        is_htlc: true,
                        is_vault: false,
                        is_quantum: false,
                    })
                    .collect();
                return Some(CachedTruTx {
                    txid: first.txid.clone(),
                    version: 1,
                    lock_time: first.timelock,
                    is_coinbase: false,
                    is_quantum: false,
                    is_evolve: false,
                    block_height: Some(block_h),
                    block_hash,
                    confirmations: confs,
                    timestamp: SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs(),
                    inputs: vec![],
                    outputs,
                });
            }
        }

        // 6. Check vault_utxos
        {
            let utxos = self.vault_utxos.read().await;
            let matching_utxos: Vec<UtxoEntry> = utxos
                .values()
                .filter(|u| u.txid.eq_ignore_ascii_case(&clean))
                .cloned()
                .collect();
            if !matching_utxos.is_empty() {
                let first = &matching_utxos[0];
                let block_h = first.block_height;
                let confs = if block_h > 0 && tip >= block_h as u64 {
                    (tip - block_h as u64 + 1) as u32
                } else {
                    1
                };
                let block_hash = self
                    .recent_block_hashes
                    .read()
                    .await
                    .get(&(block_h as u64))
                    .cloned();
                let outputs = matching_utxos
                    .iter()
                    .map(|u| CachedTruTxOut {
                        vout: u.vout,
                        amount_atoms: u.amount_atoms,
                        amount_tru: u.amount_tru,
                        script_pubkey: u.script_pubkey.clone(),
                        address: None,
                        display_target: format!("{}:{}", u.txid, u.vout),
                        is_htlc: false,
                        is_vault: true,
                        is_quantum: false,
                    })
                    .collect();
                return Some(CachedTruTx {
                    txid: first.txid.clone(),
                    version: 1,
                    lock_time: 0,
                    is_coinbase: false,
                    is_quantum: false,
                    is_evolve: false,
                    block_height: Some(block_h),
                    block_hash,
                    confirmations: confs,
                    timestamp: SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs(),
                    inputs: vec![],
                    outputs,
                });
            }
        }

        None
    }
}

