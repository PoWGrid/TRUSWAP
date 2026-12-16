use std::sync::atomic::Ordering;

use crate::tru_p2p::scanner::types::{CachedTruBlock, ExplorerFeedTx};
use crate::tru_p2p::scanner::BlockScanner;

impl BlockScanner {
    /// Returns the most recent cached blocks up to `limit`
    pub async fn get_recent_blocks(&self, limit: usize) -> Vec<CachedTruBlock> {
        let cache = self.block_cache.read().await;
        cache.values().rev().take(limit).cloned().collect()
    }

    /// Returns the most recent transactions across recent cached blocks up to `limit`
    pub async fn get_recent_transactions(&self, limit: usize) -> Vec<ExplorerFeedTx> {
        let mut txs = Vec::new();
        let b_cache = self.block_cache.read().await;

        for blk in b_cache.values().rev() {
            for summary in blk.tx_summaries.iter().rev() {
                // Filter out block mint / coinbase transactions from Latest Transactions
                if summary.is_coinbase || blk.txids.first().map(|id| id == &summary.txid).unwrap_or(false) {
                    continue;
                }
                txs.push(ExplorerFeedTx {
                    txid: summary.txid.clone(),
                    height: blk.height,
                    timestamp: blk.timestamp,
                    amount_tru: summary.amount_tru,
                    fee_tru: summary.fee_tru,
                    is_evolve: summary.is_evolve,
                    is_htlc: summary.is_htlc,
                    is_quantum: summary.is_quantum,
                    is_coinbase: false,
                });
                if txs.len() >= limit {
                    return txs;
                }
            }
        }

        // If block cache lacks individual non-coinbase transactions, fall back to mempool entries
        if txs.is_empty() {
            let mempool = self.mempool.read().await;
            for entry in mempool.values() {
                txs.push(ExplorerFeedTx {
                    txid: entry.txid.clone(),
                    height: 0,
                    timestamp: entry.first_seen_sec,
                    amount_tru: entry.outputs.iter().map(|o| o.amount_tru).sum(),
                    fee_tru: 0.0001,
                    is_evolve: entry.is_evolve,
                    is_htlc: entry.outputs.iter().any(|o| o.is_htlc),
                    is_quantum: entry.outputs.iter().any(|o| o.is_quantum),
                    is_coinbase: false,
                });
                if txs.len() >= limit {
                    return txs;
                }
            }
        }

        txs
    }

    /// Looks up a cached block by height or block hash
    pub async fn get_block_by_query(&self, query: &str) -> Option<CachedTruBlock> {
        let clean = query.trim();
        let cache = self.block_cache.read().await;
        if let Ok(height) = clean.parse::<u32>() {
            if let Some(blk) = cache.get(&height) {
                return Some(blk.clone());
            }
        }
        cache
            .values()
            .find(|b| b.hash.eq_ignore_ascii_case(clean))
            .cloned()
    }

    /// Computes network statistics and throughput metrics for the Explorer
    pub async fn get_explorer_stats(&self) -> serde_json::Value {
        let (cached_tip, cached_hash, total_cached_txs, latest_block_time) = {
            let b_cache = self.block_cache.read().await;
            let tip = b_cache.keys().last().copied().unwrap_or(0) as u64;
            let hash = b_cache.values().last().map(|b| b.hash.clone()).unwrap_or_default();
            let count: usize = b_cache.values().map(|b| b.tx_count).sum();
            let last_time = b_cache.values().last().map(|b| b.timestamp).unwrap_or(0);
            (tip, hash, count, last_time)
        };

        let cur_tip = self
            .verified_height
            .load(Ordering::Relaxed)
            .max(self.scanned_height.load(Ordering::Relaxed))
            .max(cached_tip);
        let p2p_height = self.p2p_node.current_height().max(cur_tip);
        let peer_count = self.p2p_node.peer_count();
        let active_swaps = self.get_active_swaps().await.len();
        let total_swaps = self.all_swaps.read().await.len();
        let mempool_count = self.mempool.read().await.len();

        let tip_hash = {
            let last_hash = self.last_verified_hash.read().await.clone();
            if !last_hash.is_empty() {
                last_hash
            } else {
                cached_hash
            }
        };
        let bps = *self.sync_blocks_per_sec.read().await;

        let raw_mempool_tru: f64 = {
            let mempool = self.mempool.read().await;
            mempool
                .values()
                .flat_map(|tx| tx.outputs.iter().map(|o| o.amount_tru))
                .sum()
        };
        let mempool_tru = if raw_mempool_tru <= 0.0 { 0.0 } else { raw_mempool_tru };

        let mtp = self.get_median_time_past().await;

        // TRU always operates on Mainnet even when --testnet switches Base (Sepolia) and Solana (Devnet).
        serde_json::json!({
            "chain": "TRU Mainnet",
            "current_height": cur_tip,
            "tip_height": cur_tip,
            "p2p_height": p2p_height,
            "tip_hash": tip_hash,
            "peer_count": peer_count,
            "peers": peer_count,
            "active_swaps": active_swaps,
            "total_swaps": total_swaps,
            "mempool_count": mempool_count,
            "mempool_tru": mempool_tru,
            "blocks_per_sec": bps,
            "cached_transactions_count": total_cached_txs,
            "latest_block_timestamp": latest_block_time,
            "last_block_time": latest_block_time,
            "median_time_past": mtp,
        })
    }

    /// Computes the Median Time Past (MTP) over the last 11 blocks according to consensus rules
    pub async fn get_median_time_past(&self) -> u64 {
        let b_cache = self.block_cache.read().await;
        if b_cache.is_empty() {
            return 0;
        }

        let mut timestamps: Vec<u64> = b_cache
            .values()
            .rev()
            .take(11)
            .map(|b| b.timestamp)
            .collect();

        if timestamps.is_empty() {
            return 0;
        }

        timestamps.sort_unstable();
        let mid = timestamps.len() / 2;
        timestamps[mid]
    }
}
