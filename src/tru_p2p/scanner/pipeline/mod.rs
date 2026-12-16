pub mod bootstrap;
pub mod fork_work;
pub mod initial_sync;
pub mod realtime;
pub mod realtime_reorg;
pub mod verify;

use std::sync::Arc;
use tracing::info;

use super::BlockScanner;

impl BlockScanner {
    /// Launches the decentralized scanner pipeline: mempool listener, historical sync, and real-time block validation.
    pub fn start(self: Arc<Self>) -> tokio::task::JoinHandle<()> {
        // Spawn real-time P2P 0-conf mempool transaction listener
        let mempool_scanner = self.clone();
        let mut tx_rx = self.p2p_node.subscribe_txs();
        tokio::spawn(async move {
            info!("[TRU-MEMPOOL] Real-time 0-conf P2P mempool watcher active");
            loop {
                match tx_rx.recv().await {
                    Ok(tx_proto) => {
                        mempool_scanner
                            .add_mempool_tx(&tx_proto.txid, &tx_proto.raw)
                            .await;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                        tracing::debug!("[TRU-MEMPOOL] Receiver lagged by {} txs, skipping...", n);
                        continue;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        tracing::warn!("[TRU-MEMPOOL] Tx broadcast channel closed, terminating watcher");
                        break;
                    }
                }
            }
        });

        // Spawn periodic mempool cleaner to purge confirmed and expired transactions (TTL > 1h)
        let cleaner_scanner = self.clone();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(30));
            loop {
                interval.tick().await;
                cleaner_scanner.prune_mempool().await;
            }
        });

        tokio::spawn(async move {
            info!("[TRU-SCANNER] Initializing block scanner and verifier...");

            let cache_path_buf = bootstrap::resolve_cache_path(&self).await;
            let cache_path = cache_path_buf.as_path();

            let mut all_verified_blocks = bootstrap::bootstrap_cache(&self, cache_path).await;
            let mut block_rx = self.p2p_node.subscribe_blocks();

            initial_sync::run_initial_sync(
                &self,
                cache_path,
                &mut all_verified_blocks,
                &mut block_rx,
            )
            .await;

            realtime::run_realtime_loop(self, cache_path, all_verified_blocks, block_rx).await;
        })
    }
}

