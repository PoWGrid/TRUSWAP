use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;
use tracing::{info, warn};

use crate::tru_p2p::scanner::header::parse_tru_block_header;
use crate::tru_p2p::scanner::types::{TruBlockHeader, MAX_REORG_DEPTH};
use crate::tru_p2p::scanner::BlockScanner;
use crate::tru_p2p::wire::BlockProto;

pub(crate) async fn accept_verified_block(
    scanner: &Arc<BlockScanner>,
    all_verified_blocks: &mut Vec<BlockProto>,
    blk: &BlockProto,
) -> u64 {
    let h = blk.height as u64;
    {
        let mut hash_lock = scanner.last_verified_hash.write().await;
        *hash_lock = blk.hash.clone();
        let mut r = scanner.recent_block_hashes.write().await;
        r.insert(h, blk.hash.clone());
        if r.len() > 512 {
            if let Some(oldest) = r.keys().next().copied() {
                r.remove(&oldest);
            }
        }
    }
    scanner.process_block(blk).await;
    all_verified_blocks.push(blk.clone());
    scanner.push_verified_block_snapshot(blk).await;
    scanner.scanned_height.store(h, Ordering::Relaxed);
    scanner.verified_height.store(h, Ordering::Relaxed);
    scanner.target_height.fetch_max(h, Ordering::Relaxed);
    h
}

/// Drains sequentially contiguous verified blocks from the realtime buffer.
pub(crate) async fn drain_contiguous_blocks(
    scanner: &Arc<BlockScanner>,
    realtime_reorder: &mut BTreeMap<u64, BlockProto>,
    all_verified_blocks: &mut Vec<BlockProto>,
    mut current_verified: u64,
) -> (u64, Instant) {
    let mut last_advance = Instant::now();
    while let Some(next_blk) = realtime_reorder.remove(&(current_verified + 1)) {
        let next_h = next_blk.height as u64;
        if let Some(next_hdr) = parse_tru_block_header(&next_blk.header) {
            let cur_tip = scanner.last_verified_hash.read().await.clone();
            if next_hdr.prev_hash == cur_tip || cur_tip.is_empty() {
                if let Err(reason) = super::fork_work::verify_chain_block_bits(
                    scanner, all_verified_blocks, current_verified as u32, &[], next_blk.height, next_hdr.bits,
                ).await {
                    warn!("[TRU-CHAIN-INTEGRITY] Buffered block #{} rejected: {}", next_h, reason);
                    scanner.integrity_violations.fetch_add(1, Ordering::Relaxed);
                    break;
                }
                current_verified = accept_verified_block(scanner, all_verified_blocks, &next_blk).await;
                last_advance = Instant::now();
                info!(
                    "[TRU-CHAIN-INTEGRITY] Buffered contiguous block #{} accepted & verified.",
                    next_h
                );
            } else {
                realtime_reorder.insert(next_h, next_blk);
                break;
            }
        } else {
            break;
        }
    }
    (current_verified, last_advance)
}

fn insert_fork_candidate(
    fork_blocks: &mut HashMap<String, (BlockProto, TruBlockHeader)>,
    blk: &BlockProto,
    hdr: &TruBlockHeader,
    current_verified: u64,
) {
    let h = blk.height as u64;
    if h < current_verified.saturating_sub(MAX_REORG_DEPTH) || h > current_verified + 1024 {
        return;
    }
    fork_blocks.retain(|_, (b, _)| {
        let bh = b.height as u64;
        bh >= current_verified.saturating_sub(MAX_REORG_DEPTH) && bh <= current_verified + 1024
    });
    if fork_blocks.len() >= 256 && !fork_blocks.contains_key(&blk.hash) {
        if let Some(lowest_hash) = fork_blocks
            .iter()
            .min_by_key(|(_, (b, _))| b.height)
            .map(|(k, _)| k.clone())
        {
            fork_blocks.remove(&lowest_hash);
        }
    }
    fork_blocks.insert(blk.hash.clone(), (blk.clone(), hdr.clone()));
}

/// Attempts to connect any longer buffered fork tip back to a known canonical ancestor within MAX_REORG_DEPTH.
pub(crate) async fn try_resolve_realtime_fork(
    scanner: &Arc<BlockScanner>,
    cache_path: &Path,
    all_verified_blocks: &mut Vec<BlockProto>,
    realtime_reorder: &mut BTreeMap<u64, BlockProto>,
    fork_blocks: &mut HashMap<String, (BlockProto, TruBlockHeader)>,
    current_verified: u64,
) -> Option<(u64, Instant)> {
    let hash_to_height: HashMap<String, u64> = {
        let r = scanner.recent_block_hashes.read().await;
        r.iter().map(|(&ht, hash)| (hash.clone(), ht)).collect()
    };

    let mut by_hash: HashMap<String, (BlockProto, TruBlockHeader)> = fork_blocks.clone();
    for b in realtime_reorder.values() {
        if !by_hash.contains_key(&b.hash) {
            if let Some(hdr) = parse_tru_block_header(&b.header) {
                by_hash.insert(b.hash.clone(), (b.clone(), hdr));
            }
        }
    }

    let min_tip_h = current_verified.saturating_sub(MAX_REORG_DEPTH);
    let tips: Vec<(BlockProto, TruBlockHeader)> = by_hash
        .values()
        .filter(|(b, _)| (b.height as u64) >= min_tip_h && !hash_to_height.contains_key(&b.hash))
        .cloned()
        .collect();

    let mut best: Option<(
        crate::tru_p2p::scanner::consensus::U256,
        BlockProto,
        u64,
        Vec<BlockProto>,
    )> = None;

    for (tip_blk, tip_hdr) in tips {
        let mut chain = vec![tip_blk.clone()];
        let mut cur_prev = tip_hdr.prev_hash.clone();
        let mut cur_h = tip_blk.height as u64;
        let mut visited = HashSet::from([tip_blk.hash.clone()]);
        let mut matched_ancestor = None;

        for _ in 0..=(MAX_REORG_DEPTH + 1) {
            if let Some(&anc_h) = hash_to_height.get(&cur_prev) {
                let depth = current_verified.saturating_sub(anc_h);
                if cur_h == anc_h + 1 && depth <= MAX_REORG_DEPTH {
                    matched_ancestor = Some(anc_h);
                }
                break;
            }
            if let Some((parent_blk, parent_hdr)) = by_hash.get(&cur_prev) {
                let ph = parent_blk.height as u64;
                if ph + 1 != cur_h || !visited.insert(parent_blk.hash.clone()) {
                    break;
                }
                cur_prev = parent_hdr.prev_hash.clone();
                cur_h = ph;
                chain.push(parent_blk.clone());
            } else {
                break;
            }
        }

        if let Some(ancestor_height) = matched_ancestor {
            chain.reverse();
            if let Some(fork_work) = super::fork_work::evaluate_fork_work(
                scanner, all_verified_blocks, &chain, ancestor_height, current_verified,
            ).await {
                if best.as_ref().map(|(bw, bt, _, _)| (fork_work, tip_blk.height) > (*bw, bt.height)).unwrap_or(true) {
                    best = Some((fork_work, tip_blk, ancestor_height, chain));
                }
            }
        }
    }

    if let Some((_work, tip_blk, ancestor_height, chain_asc)) = best {
        let depth = current_verified.saturating_sub(ancestor_height);
        warn!(
            "[TRU-REORG-DEFENSE] Chain reorg resolved by heaviest 256-bit PoW! Ancestor #{} -> tip #{} (depth: {} block(s)). Switching branch...",
            ancestor_height, tip_blk.height, depth
        );
        if ancestor_height < current_verified {
            scanner.rollback_to_height(ancestor_height, all_verified_blocks, cache_path).await;
        }
        let mut new_verified = ancestor_height;
        for b in &chain_asc {
            new_verified = accept_verified_block(scanner, all_verified_blocks, b).await;
            fork_blocks.remove(&b.hash);
            let bh = b.height as u64;
            if realtime_reorder.get(&bh).map(|x| x.hash == b.hash).unwrap_or(false) {
                realtime_reorder.remove(&bh);
            }
        }
        let _ = crate::tru_p2p::chain_cache::save_cached_chain(cache_path, all_verified_blocks);
        let drained = drain_contiguous_blocks(
            scanner,
            realtime_reorder,
            all_verified_blocks,
            new_verified,
        ).await;
        return Some(drained);
    }
    None
}

/// Resolves reorg detected by watchdog when buffered next block has unexpected prev_hash.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn handle_watchdog_reorg(
    scanner: &Arc<BlockScanner>,
    cache_path: &Path,
    all_verified_blocks: &mut Vec<BlockProto>,
    realtime_reorder: &mut BTreeMap<u64, BlockProto>,
    fork_blocks: &mut HashMap<String, (BlockProto, TruBlockHeader)>,
    cur_verified: u64,
    next_height: u64,
    _next_hdr: &TruBlockHeader,
    _net_tip: u64,
    last_advance: Instant,
) -> (u64, Instant) {
    if let Some(res) = try_resolve_realtime_fork(
        scanner,
        cache_path,
        all_verified_blocks,
        realtime_reorder,
        fork_blocks,
        cur_verified,
    ).await {
        return res;
    }

    let start = cur_verified.saturating_sub(MAX_REORG_DEPTH).max(1);
    let known_fork_heights: std::collections::HashSet<u64> = fork_blocks
        .values()
        .map(|(b, _)| b.height as u64)
        .collect();
    // Walk backwards from next_height - 1 down to start so depth 17..=100 reorgs are always fetched
    // without getting stuck re-requesting only the oldest 64 heights.
    let mut missing_fork: Vec<u64> = (start..next_height)
        .rev()
        .filter(|ht| {
            if *ht <= cur_verified {
                !known_fork_heights.contains(ht)
            } else {
                !realtime_reorder.contains_key(ht) && !known_fork_heights.contains(ht)
            }
        })
        .take(64)
        .collect();
    missing_fork.reverse();
    if !missing_fork.is_empty() {
        scanner.p2p_node.send_get_blocks_batch(&missing_fork).await;
    }
    (cur_verified, last_advance)
}

/// Handles chain fork or reorg when an incoming block does not advance the current canonical tip directly.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn handle_realtime_fork(
    scanner: &Arc<BlockScanner>,
    cache_path: &Path,
    all_verified_blocks: &mut Vec<BlockProto>,
    realtime_reorder: &mut BTreeMap<u64, BlockProto>,
    fork_blocks: &mut HashMap<String, (BlockProto, TruBlockHeader)>,
    current_verified: u64,
    blk: &BlockProto,
    hdr: &TruBlockHeader,
    last_advance: Instant,
) -> (u64, Instant) {
    const MAX_REALTIME_REORDER_AHEAD: u64 = 512;
    const MAX_REALTIME_REORDER_LEN: usize = 512;
    let h = blk.height as u64;
    insert_fork_candidate(fork_blocks, blk, hdr, current_verified);
    if h > current_verified && h <= current_verified + MAX_REALTIME_REORDER_AHEAD {
        realtime_reorder.retain(|&rh, _| {
            rh > current_verified && rh <= current_verified + MAX_REALTIME_REORDER_AHEAD
        });
        if realtime_reorder.len() >= MAX_REALTIME_REORDER_LEN && !realtime_reorder.contains_key(&h) {
            if let Some(&highest) = realtime_reorder.keys().next_back() {
                if h < highest {
                    realtime_reorder.remove(&highest);
                    realtime_reorder.insert(h, blk.clone());
                }
            }
        } else {
            realtime_reorder.insert(h, blk.clone());
        }
    }

    if let Some(res) = try_resolve_realtime_fork(
        scanner,
        cache_path,
        all_verified_blocks,
        realtime_reorder,
        fork_blocks,
        current_verified,
    ).await {
        return res;
    }

    if h > current_verified {
        let start = if h == current_verified + 1 {
            current_verified.saturating_sub(MAX_REORG_DEPTH).max(1)
        } else {
            current_verified + 1
        };
        let known_fork_heights: std::collections::HashSet<u64> = fork_blocks
            .values()
            .map(|(b, _)| b.height as u64)
            .collect();
        let mut missing_fork: Vec<u64> = (start..h)
            .rev()
            .filter(|ht| {
                if *ht <= current_verified {
                    !known_fork_heights.contains(ht)
                } else {
                    !realtime_reorder.contains_key(ht) && !known_fork_heights.contains(ht)
                }
            })
            .take(64)
            .collect();
        missing_fork.reverse();
        if !missing_fork.is_empty() {
            scanner.p2p_node.send_get_blocks_batch(&missing_fork).await;
        }
    }
    // Preserve last_advance when tip did not advance so watchdog reorg recovery is never starved.
    (current_verified, last_advance)
}
