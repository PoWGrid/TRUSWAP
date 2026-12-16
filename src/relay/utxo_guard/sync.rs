use std::path::Path;
use std::sync::Arc;
use tracing::{debug, info, warn};

use crate::relay::state::HotOrderbookState;
use crate::tru_p2p::chain_cache::load_cached_chain;
use crate::tru_p2p::client::TruP2PNode;
use super::types::UtxoGuard;

impl UtxoGuard {
    /// Initializes in-memory state from disk cache (tru.dat)
    pub async fn load_from_cache(&self, cache_path: &Path) {
        if !cache_path.exists() {
            info!(
                "[UTXO-GUARD] Cache file {:?} not found, starting fresh sync",
                cache_path
            );
            return;
        }

        info!(
            "[UTXO-GUARD] Loading cached chain from {:?} into RAM...",
            cache_path
        );
        match load_cached_chain(cache_path, 0) {
            Ok(Some((blocks, tip_height, tip_hash))) => {
                let count = blocks.len();
                info!(
                    "[UTXO-GUARD] Parsing {} blocks from cache (tip #{} {})...",
                    count, tip_height, tip_hash
                );
                for blk in &blocks {
                    self.apply_block(blk, None).await;
                }
                self.tip_height
                    .store(tip_height, std::sync::atomic::Ordering::SeqCst);
                *self.last_block_hash.write().await = tip_hash.clone();
                let total_addrs = self.balances.read().await.len();
                let total_utxos = self.utxos.read().await.len();
                info!(
                    "[UTXO-GUARD] RAM state hydrated: {} active addresses, {} UTXOs indexed",
                    total_addrs, total_utxos
                );
            }
            Ok(None) => {
                warn!("[UTXO-GUARD] Cache file empty or corrupt, starting fresh");
            }
            Err(e) => {
                warn!("[UTXO-GUARD] Failed to load cached chain: {}", e);
            }
        }
    }

    /// Background task that listens for real-time blocks and catches up missing history
    pub fn start_p2p_sync(
        self: Arc<Self>,
        p2p_node: Arc<TruP2PNode>,
        orderbook: Arc<HotOrderbookState>,
    ) -> tokio::task::JoinHandle<()> {
        let guard_sync = self.clone();
        let p2p_sync = p2p_node.clone();
        tokio::spawn(async move {
            info!("[UTXO-GUARD] Background P2P catch-up task active");
            let mut last_seen_tip = 0u64;
            let mut stalled_ticks = 0u32;
            loop {
                tokio::time::sleep(tokio::time::Duration::from_millis(1500)).await;
                if guard_sync.apply_needs_resync_if_flagged(None, Some(&p2p_sync)).await {
                    last_seen_tip = 0;
                    stalled_ticks = 0;
                    continue;
                }
                let net_height = p2p_sync.current_height();
                let my_tip = guard_sync.tip_height.load(std::sync::atomic::Ordering::Relaxed);
                let has_forks = !guard_sync.fork_blocks.read().await.is_empty();
                if my_tip != last_seen_tip {
                    last_seen_tip = my_tip;
                    stalled_ticks = 0;
                } else if net_height > my_tip || has_forks {
                    stalled_ticks = stalled_ticks.saturating_add(1);
                }
                if net_height > my_tip {
                    let start = if stalled_ticks >= 2 {
                        my_tip.saturating_sub(32).max(1)
                    } else {
                        my_tip + 1
                    };
                    let end = std::cmp::min(my_tip + 32, net_height);
                    let batch: Vec<u64> = (start..=end).collect();
                    if !batch.is_empty() {
                        debug!(
                            "[UTXO-GUARD] Catching up blocks {}..{} from P2P (net tip: #{})",
                            batch[0], end, net_height
                        );
                        p2p_sync.send_get_blocks_batch(&batch).await;
                    }
                }
            }
        });

        tokio::spawn(async move {
            info!("[UTXO-GUARD] Subscribing to live TRU P2P block stream...");
            let mut block_rx = p2p_node.subscribe_blocks();
            let mut pending_blocks: std::collections::BTreeMap<u64, (crate::tru_p2p::wire::BlockProto, String)> =
                std::collections::BTreeMap::new();

            loop {
                match block_rx.recv().await {
                    Ok(blk) => {
                        debug!(
                            "[UTXO-GUARD] Received live TRU block #{} ({})",
                            blk.height, blk.hash
                        );
                        // Suppress orderbook balance pruning while catching up from a resync/cold start
                        // so partial historical balances never wipe valid active makers' SellTru orders.
                        let net_h = p2p_node.current_height();
                        let my_tip = self.tip_height.load(std::sync::atomic::Ordering::Relaxed);
                        let is_catching_up = net_h > 0 && my_tip.saturating_add(2) < net_h;
                        let ob_opt = if is_catching_up { None } else { Some(&orderbook) };
                        self.try_enqueue_verified_block(&mut pending_blocks, blk, ob_opt)
                            .await;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                        debug!("[UTXO-GUARD] Block stream lagged by {} blocks, continuing...", skipped);
                        continue;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        warn!("[UTXO-GUARD] Live TRU block stream closed");
                        break;
                    }
                }
            }
        })
    }

    fn insert_fork_block(
        fork_blocks: &mut std::collections::HashMap<String, (crate::tru_p2p::wire::BlockProto, String)>,
        blk: crate::tru_p2p::wire::BlockProto,
        prev_hash: String,
        cur_tip: u64,
    ) {
        let blk_h = blk.height as u64;
        if blk_h > cur_tip.saturating_add(64)
            || cur_tip.saturating_sub(blk_h) > crate::tru_p2p::scanner::types::MAX_REORG_DEPTH
        {
            return;
        }
        if fork_blocks.len() >= 256 && !fork_blocks.contains_key(&blk.hash) {
            // Evict the block farthest from cur_tip (not minimum height, preventing u32::MAX eviction DoS)
            if let Some(evict_k) = fork_blocks
                .iter()
                .max_by_key(|(_, (b, _))| (b.height as u64).abs_diff(cur_tip))
                .map(|(k, _)| k.clone())
            {
                fork_blocks.remove(&evict_k);
            }
        }
        fork_blocks.insert(blk.hash.clone(), (blk, prev_hash));
    }

    pub(crate) async fn try_enqueue_verified_block(
        &self,
        pending_blocks: &mut std::collections::BTreeMap<u64, (crate::tru_p2p::wire::BlockProto, String)>,
        blk: crate::tru_p2p::wire::BlockProto,
        orderbook: Option<&Arc<HotOrderbookState>>,
    ) -> bool {
        if self
            .pending_blocks_clear
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            pending_blocks.clear();
        }
        let _ = self.apply_needs_resync_if_flagged(Some(pending_blocks), None).await;
        let (valid, maybe_hdr) = crate::tru_p2p::scanner::pipeline::verify::validate_realtime_block(&blk);
        let Some(hdr) = maybe_hdr.filter(|_| valid) else {
            warn!(
                "[UTXO-GUARD] Rejecting unvalidated/invalid P2P block #{} ({})",
                blk.height, blk.hash
            );
            return false;
        };

        const MAX_FUTURE_WINDOW: u64 = 256;
        let cur_tip = self.tip_height.load(std::sync::atomic::Ordering::Relaxed);
        let blk_h = blk.height as u64;
        if blk_h == 0
            || cur_tip.saturating_sub(blk_h) > crate::tru_p2p::scanner::types::MAX_REORG_DEPTH
            || blk_h > cur_tip.saturating_add(MAX_FUTURE_WINDOW)
        {
            return false;
        }
        if blk_h <= cur_tip {
            let already_applied = self.last_block_hash.read().await.as_str() == blk.hash
                || self.undo_history.read().await.iter().any(|r| r.block_hash == blk.hash);
            if already_applied {
                return false;
            }
            Self::insert_fork_block(&mut *self.fork_blocks.write().await, blk, hdr.prev_hash, cur_tip);
            self.try_resolve_fork(pending_blocks, orderbook).await;
            return true;
        }

        // Refuse to overwrite an existing higher-work or tip-linked pending block with a cheap min-diff fake.
        let expected_tip_hash = self.last_block_hash.read().await.clone();
        let should_insert_pending = match pending_blocks.get(&blk_h) {
            None => true,
            Some((existing_blk, existing_prev)) => {
                if blk_h == cur_tip + 1 && !expected_tip_hash.is_empty() && *existing_prev == expected_tip_hash {
                    false
                } else {
                    let old_work = crate::tru_p2p::scanner::parse_tru_block_header(&existing_blk.header)
                        .and_then(|h| crate::tru_p2p::scanner::consensus::compute_block_work_256(h.bits));
                    let new_work = crate::tru_p2p::scanner::consensus::compute_block_work_256(hdr.bits);
                    new_work > old_work
                }
            }
        };
        if should_insert_pending {
            pending_blocks.insert(blk_h, (blk.clone(), hdr.prev_hash.clone()));
            if pending_blocks.len() > 1024 {
                if let Some(&highest) = pending_blocks.keys().next_back() {
                    pending_blocks.remove(&highest);
                }
            }
        }
        Self::insert_fork_block(&mut *self.fork_blocks.write().await, blk, hdr.prev_hash, cur_tip);

        let mut next_needed = cur_tip + 1;
        let mut hit_fork_mismatch = false;
        while let Some((next_blk, prev_hash)) = pending_blocks.get(&next_needed).cloned() {
            let expected_prev = self.last_block_hash.read().await.clone();
            if next_needed > 1 && !expected_prev.is_empty() && prev_hash != expected_prev {
                warn!(
                    "[UTXO-GUARD] Competing fork at #{} ({}): prev_hash {} != tip {}",
                    next_needed, next_blk.hash, prev_hash, expected_prev
                );
                hit_fork_mismatch = true;
                break;
            }
            pending_blocks.remove(&next_needed);
            self.fork_blocks.write().await.remove(&next_blk.hash);
            if let Some(nh) = crate::tru_p2p::scanner::parse_tru_block_header(&next_blk.header) {
                let undo_snap: Vec<_> = self.undo_history.read().await.iter().cloned().collect();
                if let Err(reason) = super::fork::validate_guard_block_bits(next_blk.height, nh.bits, &[], &undo_snap) {
                    warn!("[UTXO-GUARD] Rejecting block #{} failing nBits check: {}", next_needed, reason);
                    break;
                }
            }
            self.apply_block(&next_blk, orderbook).await;
            next_needed = self.tip_height.load(std::sync::atomic::Ordering::Relaxed) + 1;
        }
        if hit_fork_mismatch || !self.fork_blocks.read().await.is_empty() {
            self.try_resolve_fork(pending_blocks, orderbook).await;
        }
        true
    }
}

