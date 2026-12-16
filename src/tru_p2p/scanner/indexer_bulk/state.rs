use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::Ordering;

use super::super::types::{
    BlockUndo, CachedTruBlock, CachedTruTx, DiscoveredTruSwap, SwapStatus, UtxoEntry,
};
use super::super::BlockScanner;

pub struct BulkIndexerState {
    pub local_vault_utxos: HashMap<String, UtxoEntry>,
    pub local_address_utxos: HashMap<String, (String, u64)>,
    pub local_address_balances: HashMap<String, u64>,
    pub local_address_received: HashMap<String, u64>,
    pub local_address_sent: HashMap<String, u64>,
    pub local_address_tx_map: HashMap<String, Vec<String>>,
    pub local_swaps: HashMap<String, DiscoveredTruSwap>,
    pub local_block_cache: BTreeMap<u32, CachedTruBlock>,
    pub local_tx_cache: HashMap<String, CachedTruTx>,
    pub local_undo_log: BTreeMap<u32, BlockUndo>,
    pub local_coinbase_heights: HashMap<String, u32>,
}

impl Default for BulkIndexerState {
    fn default() -> Self {
        Self::new()
    }
}

impl BulkIndexerState {
    pub fn new() -> Self {
        Self {
            local_vault_utxos: HashMap::with_capacity(32),
            local_address_utxos: HashMap::with_capacity(1024),
            local_address_balances: HashMap::with_capacity(512),
            local_address_received: HashMap::with_capacity(512),
            local_address_sent: HashMap::with_capacity(512),
            local_address_tx_map: HashMap::with_capacity(512),
            local_swaps: HashMap::with_capacity(64),
            local_block_cache: BTreeMap::new(),
            local_tx_cache: HashMap::with_capacity(2048),
            local_undo_log: BTreeMap::new(),
            local_coinbase_heights: HashMap::with_capacity(512),
        }
    }

    /// Moves the scanner's in-memory index maps out without cloning so batch sync can mutate
    /// them lock-free and put them back via `commit`.
    pub async fn take_from(scanner: &BlockScanner) -> Self {
        let local_vault_utxos = std::mem::take(&mut *scanner.vault_utxos.write().await);
        let local_address_utxos = std::mem::take(&mut *scanner.address_utxos.write().await);
        let local_address_balances = std::mem::take(&mut *scanner.address_balances.write().await);
        let local_address_received =
            std::mem::take(&mut *scanner.address_total_received.write().await);
        let local_address_sent = std::mem::take(&mut *scanner.address_total_sent.write().await);
        let local_address_tx_map = std::mem::take(&mut *scanner.address_tx_map.write().await);
        let local_swaps = std::mem::take(&mut *scanner.all_swaps.write().await);
        let local_block_cache = std::mem::take(&mut *scanner.block_cache.write().await);
        let local_tx_cache = std::mem::take(&mut *scanner.tx_cache.write().await);
        let local_undo_log = std::mem::take(&mut *scanner.block_undo_log.write().await);
        let local_coinbase_heights = std::mem::take(&mut *scanner.coinbase_heights.write().await);
        Self {
            local_vault_utxos,
            local_address_utxos,
            local_address_balances,
            local_address_received,
            local_address_sent,
            local_address_tx_map,
            local_swaps,
            local_block_cache,
            local_tx_cache,
            local_undo_log,
            local_coinbase_heights,
        }
    }

    pub fn compute_mature_vault_atoms(&self, eff_h: u32) -> u64 {
        self.local_vault_utxos
            .values()
            .filter(|u| {
                !super::super::tx_verify::is_wots_spk(&u.script_pubkey)
                    && super::super::tx_verify::is_coinbase_utxo_mature(
                        &u.txid,
                        u.block_height,
                        eff_h,
                        &self.local_tx_cache,
                        &self.local_coinbase_heights,
                    )
            })
            .map(|u| u.amount_atoms)
            .sum()
    }

    pub async fn sync_vault_preview(&self, scanner: &BlockScanner, eff_h: u32, sync_utxos: bool) {
        let total = self.compute_mature_vault_atoms(eff_h);
        scanner.vault_balance_atoms.store(total, Ordering::Relaxed);
        if sync_utxos {
            *scanner.vault_utxos.write().await = self.local_vault_utxos.clone();
        }
    }

    pub async fn commit(self, scanner: &BlockScanner) {
        // Register matched swaps and extracted secrets with orderbook
        for swap in self.local_swaps.values() {
            if let Some(ref sec) = swap.secret_hex {
                scanner.orderbook.register_secret(&swap.hash160_hex, sec).await;
            }
            if swap.status == SwapStatus::Active {
                scanner.orderbook.mark_matched(&swap.hash160_hex).await;
                scanner
                    .orderbook
                    .record_tru_lock_tx(&swap.hash160_hex, &swap.txid)
                    .await;
            }
        }

        // Commit all in-memory structures to shared state in a single synchronous lock acquisition
        let eff_h = scanner
            .verified_height
            .load(Ordering::Relaxed)
            .max(scanner.scanned_height.load(Ordering::Relaxed))
            .max(
                self.local_block_cache
                    .keys()
                    .next_back()
                    .copied()
                    .unwrap_or(0) as u64,
            ) as u32;
        let total_vault = self.compute_mature_vault_atoms(eff_h);
        scanner.vault_balance_atoms.store(total_vault, Ordering::SeqCst);

        *scanner.vault_utxos.write().await = self.local_vault_utxos;
        *scanner.address_utxos.write().await = self.local_address_utxos;
        *scanner.address_balances.write().await = self.local_address_balances;
        *scanner.address_total_received.write().await = self.local_address_received;
        *scanner.address_total_sent.write().await = self.local_address_sent;
        *scanner.address_tx_map.write().await = self.local_address_tx_map;
        *scanner.all_swaps.write().await = self.local_swaps;
        *scanner.block_cache.write().await = self.local_block_cache;
        {
            let mut live_tx_cache = scanner.tx_cache.write().await;
            let mut merged = self.local_tx_cache;
            for (k, v) in live_tx_cache.drain() {
                if v.block_height.is_none() {
                    merged.entry(k).or_insert(v);
                }
            }
            *live_tx_cache = merged;
        }
        *scanner.block_undo_log.write().await = self.local_undo_log;
        *scanner.coinbase_heights.write().await = self.local_coinbase_heights;
    }
}
