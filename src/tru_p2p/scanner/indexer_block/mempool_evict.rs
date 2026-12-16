use std::collections::HashSet;
use std::sync::atomic::Ordering;
use tracing::{debug, info};

use crate::tru_p2p::scanner::tx_parser::parse_any_tx;
use crate::tru_p2p::scanner::BlockScanner;
use crate::tru_p2p::wire::BlockProto;

pub(crate) async fn evict_confirmed_and_double_spends_from_mempool(
    scanner: &BlockScanner,
    blk: &BlockProto,
    block_height: u32,
) {
    let mut mempool = scanner.mempool.write().await;
    if mempool.is_empty() {
        scanner.mempool_count.store(0, Ordering::Relaxed);
        return;
    }
    let mut confirmed_txids = HashSet::new();
    let mut block_spent_inputs = HashSet::new();

    for raw_tx in &blk.transactions {
        let trimmed = raw_tx.trim();
        if let Some(pos) = trimmed.find('|') {
            let txid = trimmed[..pos].trim();
            confirmed_txids.insert(txid.to_lowercase());
        }
        if let Some(parsed) = parse_any_tx(trimmed.as_bytes()) {
            confirmed_txids.insert(parsed.txid.to_lowercase());
            for inp in parsed.inputs {
                let outpoint = format!("{}:{}", inp.prev_txid.to_lowercase(), inp.prev_vout);
                block_spent_inputs.insert(outpoint);
            }
        }
        if trimmed.len() == 64 {
            confirmed_txids.insert(trimmed.to_lowercase());
        }
    }

    let before_len = mempool.len();
    let mut confirmed_evicted = Vec::new();
    let mut conflict_evicted = Vec::new();
    mempool.retain(|txid, entry| {
        let tx_lower = txid.to_lowercase();
        let is_confirmed = confirmed_txids.contains(&tx_lower);
        let mut is_conflict = false;
        if !is_confirmed {
            for spent in &entry.spent_inputs {
                if block_spent_inputs.contains(spent) {
                    is_conflict = true;
                    break;
                }
            }
        }
        if is_confirmed {
            debug!(
                "[TRU-MEMPOOL] Evicted confirmed tx {} (included in block #{})",
                txid, block_height
            );
            confirmed_evicted.push(txid.clone());
            false
        } else if is_conflict {
            info!(
                "[TRU-MEMPOOL] Evicted conflicting tx {} (double-spend spent in block #{})",
                txid, block_height
            );
            conflict_evicted.push(txid.clone());
            false
        } else {
            true
        }
    });

    // Cascade-evict descendants of double-spend conflicted txs (never confirmed txs)
    if !conflict_evicted.is_empty() {
        let cascaded =
            crate::tru_p2p::scanner::mempool::prune::evict_mempool_descendants(&mut mempool, &conflict_evicted);
        conflict_evicted.extend(cascaded);
    }

    let mut evicted_txids = confirmed_evicted;
    evicted_txids.extend(conflict_evicted.iter().cloned());

    let after_len = mempool.len();
    drop(mempool);

    if !evicted_txids.is_empty() {
        {
            let mut v_spends = scanner.vault_mempool_spends.write().await;
            v_spends.retain(|_, spending_txid| {
                !evicted_txids.iter().any(|txid| txid.eq_ignore_ascii_case(spending_txid))
            });
            let mut m_utxos = scanner.vault_mempool_utxos.write().await;
            m_utxos.retain(|k, _| {
                let txid = k.split(':').next().unwrap_or("");
                !evicted_txids.iter().any(|e| e.eq_ignore_ascii_case(txid))
            });
        }
        if !conflict_evicted.is_empty() {
            let mut tx_cache = scanner.tx_cache.write().await;
            for txid in &conflict_evicted {
                let k = txid.to_lowercase();
                if tx_cache.get(&k).is_some_and(|e| e.block_height.is_none()) {
                    tx_cache.remove(&k);
                }
            }
        }
        scanner.refresh_mature_vault_balance(block_height).await;
    }
    if before_len != after_len {
        info!(
            "[TRU-MEMPOOL] Block #{} processed: {} txs evicted (confirmed or double-spent). Active mempool: {}",
            block_height,
            before_len - after_len,
            after_len
        );
    }
    scanner.mempool_count.store(after_len as u64, Ordering::Relaxed);
}

