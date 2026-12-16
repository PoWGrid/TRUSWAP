use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tracing::{info, warn};

use crate::tru_p2p::scanner::BlockScanner;
use crate::tru_p2p::wire::BlockProto;

/// Resolves default or custom filesystem path for tru.dat chain cache.
pub(crate) async fn resolve_cache_path(scanner: &BlockScanner) -> PathBuf {
    let lock = scanner.data_dir.read().await;
    match &*lock {
        Some(d) => d.join("tru.dat"),
        None => {
            #[cfg(target_os = "android")]
            {
                PathBuf::from("/data/user/0/com.powgrid.truswap/files/tru.dat")
            }
            #[cfg(not(target_os = "android"))]
            {
                PathBuf::from(crate::tru_p2p::chain_cache::DEFAULT_CACHE_PATH)
            }
        }
    }
}

/// Loads and verifies cached chain from tru.dat or prepares for genesis sync.
pub(crate) async fn bootstrap_cache(
    scanner: &Arc<BlockScanner>,
    cache_path: &Path,
) -> Vec<BlockProto> {
    let mut all_verified_blocks: Vec<BlockProto> = Vec::new();

    let skip_cache = scanner.resync_from_genesis.load(Ordering::Relaxed);
    crate::api::routes::set_startup_status(
        "decomp_cache",
        45,
        "Decompressing Verified Chain Cache (tru.dat)...",
        false,
    );

    if skip_cache {
        info!(
            "[TRU-SCANNER] Full P2P Resync enabled (--resync). Skipping local cache tru.dat and syncing all blocks directly from Genesis (#1) via P2P network..."
        );
    } else {
        #[cfg(target_os = "android")]
        crate::android::android_log(&format!(
            "[TRU-PERSISTENCE] Checking cache at {}",
            cache_path.display()
        ));

        match crate::tru_p2p::chain_cache::load_cached_chain(
            cache_path,
            crate::tru_p2p::chain_cache::DEFAULT_VERIFY_TAIL_BLOCKS,
        ) {
            Ok(Some((cached_blocks, cached_tip, cached_hash))) => {
                let count = cached_blocks.len();
                #[cfg(target_os = "android")]
                crate::android::android_log(&format!(
                    "[TRU-PERSISTENCE] Restoring {} cached blocks from {} up to #{}",
                    count,
                    cache_path.display(),
                    cached_tip
                ));
                info!(
                    "[TRU-PERSISTENCE] Restoring {} cached blocks from {} up to #{}...",
                    count,
                    cache_path.display(),
                    cached_tip
                );

                scanner.target_height.fetch_max(cached_tip, Ordering::SeqCst);
                scanner.verified_height.store(cached_tip, Ordering::SeqCst);
                scanner.scanned_height.store(cached_tip, Ordering::SeqCst);
                {
                    let mut tip_lock = scanner.last_verified_hash.write().await;
                    *tip_lock = cached_hash.clone();
                    let mut r = scanner.recent_block_hashes.write().await;
                    for blk in cached_blocks.iter().rev().take(512) {
                        r.insert(blk.height as u64, blk.hash.clone());
                    }
                }

                crate::api::routes::set_startup_status(
                    "indexing_blocks",
                    65,
                    "Building UTXO Ledger & Block Index...",
                    false,
                );
                scanner.bulk_index_cached_blocks(&cached_blocks).await;
                all_verified_blocks = cached_blocks;
                crate::api::routes::set_startup_status(
                    "consensus",
                    98,
                    "Synchronizing Consensus & Mempool...",
                    false,
                );
                crate::api::routes::set_startup_status(
                    "ready",
                    100,
                    "TRUSWAP Console Ready! Launching...",
                    true,
                );
            }
            Ok(None) => {
                #[cfg(target_os = "android")]
                crate::android::android_log(&format!(
                    "[TRU-PERSISTENCE] Cache file not found or empty at {}",
                    cache_path.display()
                ));
                warn!(
                    "[TRU-PERSISTENCE] Local cache {} not found or empty. Syncing from genesis via P2P...",
                    cache_path.display()
                );
            }
            Err(e) => {
                #[cfg(target_os = "android")]
                crate::android::android_log(&format!(
                    "[TRU-PERSISTENCE] Error loading cache {}: {:?}",
                    cache_path.display(),
                    e
                ));
                warn!(
                    "[TRU-PERSISTENCE] Failed to load cache {}: {:?}. Syncing from genesis via P2P...",
                    cache_path.display(),
                    e
                );
            }
        }
    }

    // Wait briefly for P2P connection to establish initial target tip height
    for _ in 0..25 {
        let cur = scanner.p2p_node.current_height();
        if cur > 0 {
            scanner.target_height.store(cur, Ordering::SeqCst);
            break;
        }
        tokio::time::sleep(tokio::time::Duration::from_millis(150)).await;
    }
    crate::api::routes::set_startup_status(
        "ready",
        100,
        "TRUSWAP Console Ready! Launching...",
        true,
    );

    if !all_verified_blocks.is_empty() {
        scanner.sync_verified_blocks_snapshot(&all_verified_blocks).await;
    }

    all_verified_blocks
}

