use std::sync::atomic::Ordering;
use std::time::UNIX_EPOCH;

use crate::tru_p2p::scanner::types::{
    BlockUndo, CachedBlockTxSummary, CachedTruBlock, TruBlockHeader,
};
use crate::tru_p2p::scanner::BlockScanner;
use crate::tru_p2p::wire::BlockProto;

#[allow(clippy::too_many_arguments)]
pub(crate) async fn cache_block_and_record_undo(
    scanner: &BlockScanner,
    blk: &BlockProto,
    block_height: u32,
    block_hash: String,
    block_time: u64,
    block_version: i32,
    block_total_atoms: u64,
    block_txids: Vec<String>,
    block_tx_summaries: Vec<CachedBlockTxSummary>,
    header_opt: Option<&TruBlockHeader>,
    undo: BlockUndo,
) {
    let (prev_hash, merkle_root, bits, nonce) = if let Some(h) = header_opt {
        (h.prev_hash.clone(), h.merkle_root.clone(), h.bits, h.nonce)
    } else {
        (String::new(), String::new(), 0, 0)
    };

    let formatted_time = chrono::DateTime::<chrono::Utc>::from(
        UNIX_EPOCH + std::time::Duration::from_secs(block_time),
    )
    .format("%m/%d/%Y, %I:%M:%S %p UTC")
    .to_string();

    let cached_blk = CachedTruBlock {
        height: block_height,
        hash: block_hash,
        prev_hash,
        merkle_root,
        timestamp: block_time,
        formatted_time,
        version: block_version,
        bits,
        nonce,
        tx_count: if !block_txids.is_empty() {
            block_txids.len()
        } else {
            blk.transactions.len()
        },
        size_bytes: blk.transactions.iter().map(|t| t.len()).sum::<usize>() + blk.header.len(),
        total_amount_tru: crate::core::units::atoms_to_tru(block_total_atoms),
        txids: block_txids,
        tx_summaries: block_tx_summaries,
    };

    let cur_tip = scanner.verified_height.load(Ordering::Relaxed);
    let min_cache_height = cur_tip.saturating_sub(1000) as u32;
    let evicted_txids = if block_height >= min_cache_height || cur_tip == 0 {
        let mut b_lock = scanner.block_cache.write().await;
        b_lock.insert(block_height, cached_blk);
        if b_lock.len() > 1000 {
            if let Some(oldest) = b_lock.keys().next().copied() {
                b_lock.remove(&oldest).map(|b| b.txids).unwrap_or_default()
            } else {
                Vec::new()
            }
        } else {
            Vec::new()
        }
    } else {
        Vec::new()
    };

    if !evicted_txids.is_empty() {
        let mut cache = scanner.tx_cache.write().await;
        for txid in evicted_txids {
            cache.remove(&txid.to_lowercase());
        }
    }

    {
        let mut undo_lock = scanner.block_undo_log.write().await;
        undo_lock.insert(block_height, undo);
        if undo_lock.len() > 384 {
            if let Some(oldest) = undo_lock.keys().next().copied() {
                undo_lock.remove(&oldest);
            }
        }
    }
}

