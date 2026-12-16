pub mod chain_batch;
pub mod consensus;
pub mod explorer;
pub mod header;
pub mod indexer_block;
pub mod indexer_bulk;
pub mod mempool;
pub mod pipeline;
pub mod reorg;
pub mod swaps;
pub mod tx_parser;
mod tx_verify;
pub mod types;
pub mod utxo;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_v72;
#[cfg(test)]
mod tests_v77_spv;

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::RwLock;

pub use header::{
    bits_to_target_array_le, build_block_header_80, check_tru_pow, compute_tru_block_hash,
    compute_tru_merkle_root, compute_tru_merkle_root_checked, parse_tru_block_header,
};
pub use tx_parser::{
    inspect_htlc_script, parse_any_tx, parse_binary_tx, parse_serialized_tx, read_var_int,
    ParsedTx, ParsedTxIn, ParsedTxOut,
};
pub use consensus::*;
pub use types::*;

use crate::swap::Orderbook;
use crate::tru_p2p::TruP2PNode;

pub(crate) type BatchCacheEntry = (axum::body::Bytes, usize);
pub(crate) type BatchResponseCache = Arc<RwLock<HashMap<(u64, usize, bool), BatchCacheEntry>>>;

#[derive(Clone)]
pub struct BlockScanner {
    pub(crate) p2p_node: Arc<TruP2PNode>,
    pub(crate) orderbook: Arc<Orderbook>,
    pub(crate) all_swaps: Arc<RwLock<HashMap<String, DiscoveredTruSwap>>>,
    pub(crate) scanned_height: Arc<AtomicU64>,
    pub(crate) verified_height: Arc<AtomicU64>,
    pub(crate) coinbase_heights: Arc<RwLock<HashMap<String, u32>>>,
    pub(crate) target_height: Arc<AtomicU64>,
    pub(crate) is_scanning: Arc<AtomicBool>,
    pub(crate) min_margin_hours: f64,
    pub(crate) last_verified_hash: Arc<RwLock<String>>,
    pub(crate) recent_block_hashes: Arc<RwLock<BTreeMap<u64, String>>>,
    pub(crate) integrity_violations: Arc<AtomicU64>,
    pub(crate) sync_start_time: Arc<RwLock<Option<Instant>>>,
    pub(crate) sync_duration_secs: Arc<RwLock<f64>>,
    pub(crate) sync_blocks_per_sec: Arc<RwLock<f64>>,
    pub(crate) vault_address: Arc<RwLock<Option<String>>>,
    pub(crate) vault_spk: Arc<RwLock<Option<String>>>,
    pub(crate) vault_utxos: Arc<RwLock<HashMap<String, UtxoEntry>>>,
    pub(crate) vault_mempool_utxos: Arc<RwLock<HashMap<String, UtxoEntry>>>,
    pub(crate) vault_mempool_spends: Arc<RwLock<HashMap<String, String>>>,
    pub(crate) vault_balance_atoms: Arc<AtomicU64>,
    pub(crate) mempool: Arc<RwLock<HashMap<String, MempoolEntry>>>,
    pub(crate) mempool_count: Arc<AtomicU64>,
    pub(crate) tx_cache: Arc<RwLock<HashMap<String, CachedTruTx>>>,
    pub(crate) block_cache: Arc<RwLock<BTreeMap<u32, CachedTruBlock>>>,
    pub(crate) address_utxos: Arc<RwLock<HashMap<String, (String, u64)>>>,
    pub(crate) address_balances: Arc<RwLock<HashMap<String, u64>>>,
    pub(crate) address_total_received: Arc<RwLock<HashMap<String, u64>>>,
    pub(crate) address_total_sent: Arc<RwLock<HashMap<String, u64>>>,
    pub(crate) address_tx_map: Arc<RwLock<HashMap<String, Vec<String>>>>,
    pub(crate) block_undo_log: Arc<RwLock<BTreeMap<u32, BlockUndo>>>,
    pub(crate) resync_from_genesis: Arc<AtomicBool>,
    pub(crate) data_dir: Arc<RwLock<Option<PathBuf>>>,
    pub(crate) verified_blocks: Arc<RwLock<Vec<crate::tru_p2p::wire::BlockProto>>>,
    pub(crate) batch_export_enabled: Arc<AtomicBool>,
    pub(crate) relay_batch_url: Arc<RwLock<Option<String>>>,
    pub(crate) batch_response_cache: BatchResponseCache,
}

impl BlockScanner {
    pub fn new(p2p_node: Arc<TruP2PNode>, orderbook: Arc<Orderbook>) -> Self {
        Self::new_with_data_dir(p2p_node, orderbook, None)
    }

    pub fn new_with_data_dir(
        p2p_node: Arc<TruP2PNode>,
        orderbook: Arc<Orderbook>,
        data_dir: Option<PathBuf>,
    ) -> Self {
        let (vault_address, vault_spk): (Option<String>, Option<String>) = (None, None);

        Self {
            p2p_node,
            orderbook,
            all_swaps: Arc::new(RwLock::new(HashMap::new())),
            scanned_height: Arc::new(AtomicU64::new(0)),
            verified_height: Arc::new(AtomicU64::new(0)),
            target_height: Arc::new(AtomicU64::new(0)),
            is_scanning: Arc::new(AtomicBool::new(false)),
            min_margin_hours: 2.0,
            last_verified_hash: Arc::new(RwLock::new(String::new())),
            recent_block_hashes: Arc::new(RwLock::new(BTreeMap::new())),
            integrity_violations: Arc::new(AtomicU64::new(0)),
            sync_start_time: Arc::new(RwLock::new(None)),
            sync_duration_secs: Arc::new(RwLock::new(0.0)),
            sync_blocks_per_sec: Arc::new(RwLock::new(0.0)),
            vault_address: Arc::new(RwLock::new(vault_address)),
            vault_spk: Arc::new(RwLock::new(vault_spk)),
            vault_utxos: Arc::new(RwLock::new(HashMap::new())),
            vault_mempool_utxos: Arc::new(RwLock::new(HashMap::new())),
            vault_mempool_spends: Arc::new(RwLock::new(HashMap::new())),
            vault_balance_atoms: Arc::new(AtomicU64::new(0)),
            mempool: Arc::new(RwLock::new(HashMap::new())),
            mempool_count: Arc::new(AtomicU64::new(0)),
            tx_cache: Arc::new(RwLock::new(HashMap::new())),
            block_cache: Arc::new(RwLock::new(BTreeMap::new())),
            address_utxos: Arc::new(RwLock::new(HashMap::new())),
            address_balances: Arc::new(RwLock::new(HashMap::new())),
            address_total_received: Arc::new(RwLock::new(HashMap::new())),
            address_total_sent: Arc::new(RwLock::new(HashMap::new())),
            address_tx_map: Arc::new(RwLock::new(HashMap::new())),
            block_undo_log: Arc::new(RwLock::new(BTreeMap::new())),
            coinbase_heights: Arc::new(RwLock::new(HashMap::new())),
            resync_from_genesis: Arc::new(AtomicBool::new(false)),
            data_dir: Arc::new(RwLock::new(data_dir)),
            verified_blocks: Arc::new(RwLock::new(Vec::new())),
            batch_export_enabled: Arc::new(AtomicBool::new(false)),
            relay_batch_url: Arc::new(RwLock::new(None)),
            batch_response_cache: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub fn set_data_dir(&self, dir: PathBuf) {
        if let Ok(mut lock) = self.data_dir.try_write() {
            *lock = Some(dir);
        } else {
            let arc = self.data_dir.clone();
            tokio::spawn(async move {
                let mut lock = arc.write().await;
                *lock = Some(dir);
            });
        }
    }

    pub fn set_resync_from_genesis(&self, val: bool) {
        self.resync_from_genesis.store(val, Ordering::SeqCst);
    }

    pub fn scanned_height(&self) -> u64 {
        self.scanned_height.load(Ordering::Relaxed)
    }

    pub fn verified_height(&self) -> u64 {
        self.verified_height.load(Ordering::Relaxed)
    }

    pub fn target_height(&self) -> u64 {
        self.target_height.load(Ordering::Relaxed)
    }

    pub fn update_target_height(&self, height: u64) {
        self.target_height.fetch_max(height, Ordering::Relaxed);
    }

    pub fn is_scanning(&self) -> bool {
        self.is_scanning.load(Ordering::Relaxed)
    }

    pub fn integrity_violations(&self) -> u64 {
        self.integrity_violations.load(Ordering::Relaxed)
    }

    pub async fn last_verified_hash(&self) -> String {
        self.last_verified_hash.read().await.clone()
    }

    pub async fn sync_duration_secs(&self) -> f64 {
        *self.sync_duration_secs.read().await
    }

    pub async fn sync_blocks_per_sec(&self) -> f64 {
        *self.sync_blocks_per_sec.read().await
    }

    pub async fn elapsed_secs(&self) -> f64 {
        if let Some(start) = *self.sync_start_time.read().await {
            start.elapsed().as_secs_f64()
        } else {
            0.0
        }
    }
}

