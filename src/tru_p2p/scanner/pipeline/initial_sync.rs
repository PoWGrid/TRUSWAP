use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tracing::{info, warn};

use super::verify::{validate_batch_block, verify_and_prepare_batch_parallel};
use crate::tru_p2p::scanner::chain_batch::{
    build_relay_batch_http_client, fetch_relay_chain_batch, MAX_CHAIN_BATCH_LIMIT,
    RELAY_BATCH_MIN_GAP,
};
use crate::tru_p2p::scanner::consensus::validate_expected_bits;
use crate::tru_p2p::scanner::header::parse_tru_block_header;
use crate::tru_p2p::scanner::indexer_bulk::apply_verified_prepared_block;
use crate::tru_p2p::scanner::indexer_bulk::state::BulkIndexerState;
use crate::tru_p2p::scanner::types::SwapStatus;
use crate::tru_p2p::scanner::BlockScanner;
use crate::tru_p2p::wire::BlockProto;

const MAX_IN_FLIGHT_PER_PEER: usize = 64;
const MAX_AHEAD: u64 = 1024;
const CACHE_SAVE_INTERVAL_BLOCKS: u64 = 20_000;
const BATCH_PREFETCH_CONCURRENCY: usize = 4;

enum VerifyInitialBlockResult {
    Accepted,
    Rejected { prev_hash_broken: bool },
}

async fn verify_and_commit_initial_block(
    scanner: &Arc<BlockScanner>,
    all_verified_blocks: &mut Vec<BlockProto>,
    current_blk: &BlockProto,
    expected_height: u64,
    display_tip: u64,
) -> VerifyInitialBlockResult {
    let last_hash = scanner.last_verified_hash.read().await.clone();
    let (mut valid, mut prev_hash_broken, hdr) =
        validate_batch_block(current_blk, expected_height, &last_hash);
    // Always verify nBits difficulty retarget even on prev_hash mismatch so a malicious peer
    // cannot force initial-sync rollbacks using trivially mined 0x1e00ffff fake headers.
    // Exception: at a 60-block retarget boundary (height % 60 == 0) with prev_hash_broken,
    // our local stale parent at (60k - 1) may have a different timestamp than the canonical parent;
    // validate that candidate nBits stays within consensus PoW bounds (<= 4x previous epoch target)
    // rather than rejecting canonical block 60k against our orphaned parent timestamp.
    if valid || prev_hash_broken {
        let bits_res = super::fork_work::verify_chain_block_bits(
            scanner,
            all_verified_blocks,
            current_blk.height.saturating_sub(1),
            &[],
            current_blk.height,
            hdr.bits,
        )
        .await;
        if let Err(reason) = bits_res {
            let allow_retarget_fork = prev_hash_broken
                && current_blk.height > 60
                && current_blk.height.is_multiple_of(60)
                && crate::tru_p2p::scanner::consensus::compact_to_target256_strict(hdr.bits)
                    .zip(
                        all_verified_blocks
                            .last()
                            .and_then(|b| crate::tru_p2p::scanner::header::parse_tru_block_header(&b.header))
                            .and_then(|ph| crate::tru_p2p::scanner::consensus::compact_to_target256_strict(ph.bits)),
                    )
                    .is_some_and(|(cand_t, prev_t)| {
                        // TRU-Core retarget clamps timespan to [1800, 7200] (0.5x..2.0x target)
                        cand_t <= prev_t.saturating_add(prev_t)
                    });
            if !allow_retarget_fork {
                warn!(
                    "[TRU-CHAIN-INTEGRITY] Block #{} failed nBits retarget check: {}",
                    expected_height, reason
                );
                valid = false;
                prev_hash_broken = false;
            }
        }
    }

    if !valid {
        scanner.integrity_violations.fetch_add(1, Ordering::Relaxed);
        return VerifyInitialBlockResult::Rejected { prev_hash_broken };
    }

    {
        let mut hash_lock = scanner.last_verified_hash.write().await;
        *hash_lock = current_blk.hash.clone();
        let mut r = scanner.recent_block_hashes.write().await;
        r.insert(expected_height, current_blk.hash.clone());
        if r.len() > 512 {
            if let Some(oldest) = r.keys().next().copied() {
                r.remove(&oldest);
            }
        }
    }

    scanner.process_block(current_blk).await;
    all_verified_blocks.push(current_blk.clone());

    scanner.scanned_height.store(expected_height, Ordering::Relaxed);
    scanner.verified_height.store(expected_height, Ordering::Relaxed);

    if let Some(start) = *scanner.sync_start_time.read().await {
        let elapsed = start.elapsed().as_secs_f64();
        if elapsed > 0.05 {
            let bps = expected_height as f64 / elapsed;
            *scanner.sync_blocks_per_sec.write().await = bps;
        }
    }

    let effective_tip = display_tip
        .max(scanner.target_height.load(Ordering::Relaxed))
        .max(expected_height);
    if expected_height.is_multiple_of(2000) || expected_height == effective_tip {
        let swaps = scanner.all_swaps.read().await;
        let active = swaps
            .values()
            .filter(|s| {
                (s.status == SwapStatus::Active || s.status == SwapStatus::ExpiringSoon)
                    && !s.is_spent
            })
            .count();
        let bps = *scanner.sync_blocks_per_sec.read().await;
        info!(
            "[TRU-CHAIN-INTEGRITY] Verified: #{}/#{} ({:.1}%) | Speed: {:.0} blk/s | Swaps: {} (Active: {}) | Tip: {}...",
            expected_height,
            effective_tip,
            (expected_height as f64 / effective_tip.max(1) as f64) * 100.0,
            bps,
            swaps.len(),
            active,
            &current_blk.hash[..16.min(current_blk.hash.len())]
        );
    }

    VerifyInitialBlockResult::Accepted
}

async fn seed_recent_headers_ring(
    scanner: &BlockScanner,
    all_verified_blocks: &[BlockProto],
) -> VecDeque<(u32, (u32, u32))> {
    let mut ring = VecDeque::with_capacity(65);
    let tail_start = all_verified_blocks.len().saturating_sub(64);
    for blk in &all_verified_blocks[tail_start..] {
        if let Some(hdr) = parse_tru_block_header(&blk.header) {
            ring.push_back((blk.height, (hdr.timestamp, hdr.bits)));
        }
    }
    if ring.is_empty() && !all_verified_blocks.is_empty() {
        let cache = scanner.block_cache.read().await;
        for (&h, c) in cache.iter().rev().take(64).collect::<Vec<_>>().into_iter().rev() {
            ring.push_back((h, (c.timestamp as u32, c.bits)));
        }
    }
    ring
}

async fn update_sync_progress_metrics(scanner: &BlockScanner, expected_height: u64) {
    scanner.scanned_height.store(expected_height, Ordering::Relaxed);
    scanner.verified_height.store(expected_height, Ordering::Relaxed);
    if let Some(start) = *scanner.sync_start_time.read().await {
        let elapsed = start.elapsed().as_secs_f64();
        if elapsed > 0.05 {
            let bps = expected_height as f64 / elapsed;
            *scanner.sync_blocks_per_sec.write().await = bps;
        }
    }
}

/// Fetches compressed block batches concurrently from the relay over HTTP(S),
/// verifies all stateless cryptography across CPU cores in parallel, checks strict
/// sequential continuity/retargeting locally, and commits via `BulkIndexerState`.
pub(crate) async fn sync_from_relay_batches(
    scanner: &Arc<BlockScanner>,
    _cache_path: &Path,
    all_verified_blocks: &mut Vec<BlockProto>,
    initial_verified: u64,
    _last_saved_verified: &mut u64,
) -> u64 {
    if scanner.resync_from_genesis.load(Ordering::Relaxed) {
        return initial_verified;
    }

    let Some(base_url) = scanner.relay_batch_url.read().await.clone() else {
        return initial_verified;
    };

    let initial_target = scanner.target_height.load(Ordering::Relaxed);
    if initial_target > 0 && initial_target.saturating_sub(initial_verified) <= RELAY_BATCH_MIN_GAP {
        return initial_verified;
    }

    let Ok(client) = build_relay_batch_http_client() else {
        return initial_verified;
    };

    let mut next_height = initial_verified + 1;
    info!(
        "[TRU-SCANNER] Attempting trustless batch sync from {} starting at #{}...",
        base_url, next_height
    );
    #[cfg(target_os = "android")]
    crate::android::android_log(&format!(
        "[TRU-SCANNER] Attempting trustless batch sync from {} starting at #{}...",
        base_url, next_height
    ));

    let mut current_res =
        fetch_relay_chain_batch(&client, &base_url, next_height, MAX_CHAIN_BATCH_LIMIT).await;
    type PrefetchEntry = (
        u64,
        usize,
        tokio::task::JoinHandle<Result<(Vec<BlockProto>, Option<u64>), String>>,
    );
    let mut prefetch_queue: VecDeque<PrefetchEntry> = VecDeque::new();
    let mut batch_stride = MAX_CHAIN_BATCH_LIMIT;
    let mut known_tip = initial_target;
    let mut scheduled_from = next_height;
    let mut scheduled_first = false;

    let target_spk = scanner.vault_spk.read().await.clone();
    let mut last_hash = scanner.last_verified_hash.read().await.clone();
    let mut recent_headers = seed_recent_headers_ring(scanner, all_verified_blocks).await;
    let mut recent_hashes = scanner.recent_block_hashes.read().await.clone();
    let mut bulk_state = BulkIndexerState::take_from(scanner).await;
    let now_sec = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as u32;

    loop {
        let (blocks, tip_hint) = match current_res {
            Ok(res) => res,
            Err(e) => {
                warn!(
                    "[TRU-SCANNER] Relay batch download stopped at #{}: {}. Continuing via P2P...",
                    next_height, e
                );
                #[cfg(target_os = "android")]
                crate::android::android_log(&format!(
                    "[TRU-SCANNER] Relay batch download stopped at #{}: {}. Continuing via P2P...",
                    next_height, e
                ));
                break;
            }
        };

        let p2p_cap = scanner.p2p_node.current_height();
        let max_sane_tip = if p2p_cap > 0 {
            p2p_cap.saturating_add(5_000)
        } else {
            5_000_000
        };
        let safe_tip_hint = tip_hint.filter(|&h| h > 0 && h <= max_sane_tip);
        if let Some(tip_h) = safe_tip_hint {
            known_tip = known_tip.max(tip_h);
        }
        if blocks.is_empty() {
            break;
        }

        scanner.is_scanning.store(true, Ordering::SeqCst);
        let batch_len = blocks.len();
        if !scheduled_first {
            scheduled_first = true;
            if batch_len > 0 && safe_tip_hint.is_some_and(|t| next_height + (batch_len as u64) <= t) {
                batch_stride = batch_len.max(100);
            }
            scheduled_from = next_height + batch_len as u64;
        }

        // Handle short non-terminal page by resetting any speculative prefetches beyond this batch
        if batch_len < batch_stride && next_height + (batch_len as u64) <= known_tip {
            for (_, _, h) in prefetch_queue.drain(..) {
                h.abort();
            }
            scheduled_from = next_height + batch_len as u64;
        }

        while prefetch_queue.len() < BATCH_PREFETCH_CONCURRENCY
            && (known_tip == 0 || scheduled_from <= known_tip)
        {
            if known_tip == 0 && batch_len < batch_stride {
                break;
            }
            let req_from = scheduled_from;
            let req_limit = batch_stride;
            let client_c = client.clone();
            let url_c = base_url.clone();
            let handle = tokio::spawn(async move {
                fetch_relay_chain_batch(&client_c, &url_c, req_from, req_limit).await
            });
            prefetch_queue.push_back((req_from, req_limit, handle));
            scheduled_from += req_limit as u64;
        }

        let display_tip = safe_tip_hint
            .unwrap_or(0)
            .max(known_tip)
            .max(scanner.target_height.load(Ordering::Relaxed));

        let prepared_blocks = match tokio::task::spawn_blocking(move || {
            let prepared = verify_and_prepare_batch_parallel(&blocks);
            (blocks, prepared)
        })
        .await
        {
            Ok(pair) => pair,
            Err(e) => {
                warn!("[TRU-SCANNER] Parallel verification task failed: {}", e);
                break;
            }
        };

        let (blocks_vec, prepared_vec) = prepared_blocks;
        let mut aborted = false;
        let mut batch_vault_changed = false;

        for (blk, prepared_opt) in blocks_vec.into_iter().zip(prepared_vec) {
            let mut valid = true;
            let mut prev_hash_broken = false;
            let prepared = match prepared_opt {
                Some(p) => p,
                None => {
                    scanner.integrity_violations.fetch_add(1, Ordering::Relaxed);
                    warn!(
                        "[TRU-CHAIN-INTEGRITY] Rejecting relay batch block #{} (failed stateless crypto check). Falling back to P2P...",
                        next_height
                    );
                    aborted = true;
                    break;
                }
            };

            if blk.height as u64 != next_height {
                warn!(
                    "[TRU-CHAIN-INTEGRITY] Block #{} height mismatch (wire height={})",
                    next_height, blk.height
                );
                valid = false;
            } else if next_height == 1
                && (!blk
                    .hash
                    .eq_ignore_ascii_case(super::verify::TRU_MAINNET_GENESIS_HASH)
                    || prepared.hdr.prev_hash != "00".repeat(32))
            {
                warn!(
                    "[TRU-CHAIN-INTEGRITY] Block #1 genesis mismatch! Hash: {}, prevHash: {}",
                    blk.hash, prepared.hdr.prev_hash
                );
                valid = false;
            } else if next_height > 1 && !last_hash.is_empty() && prepared.hdr.prev_hash != last_hash
            {
                warn!(
                    "[TRU-CHAIN-INTEGRITY] Block #{} prevHash link broken! Block prevHash: {}, Chain tip: {}",
                    next_height, prepared.hdr.prev_hash, last_hash
                );
                valid = false;
                prev_hash_broken = true;
            }

            if valid {
                if let Err(reason) = validate_expected_bits(blk.height, prepared.hdr.bits, |qh| {
                    recent_headers
                        .iter()
                        .rev()
                        .find(|(rh, _)| *rh == qh)
                        .map(|(_, tb)| *tb)
                }) {
                    warn!(
                        "[TRU-CHAIN-INTEGRITY] Block #{} failed nBits retarget check: {}",
                        next_height, reason
                    );
                    valid = false;
                }
            }

            if !valid {
                scanner.integrity_violations.fetch_add(1, Ordering::Relaxed);
                warn!(
                    "[TRU-CHAIN-INTEGRITY] Rejecting relay batch block #{} (prev_hash_broken={}). Falling back to P2P...",
                    next_height, prev_hash_broken
                );
                aborted = true;
                break;
            }

            last_hash = blk.hash.clone();
            recent_headers.push_back((blk.height, (prepared.hdr.timestamp, prepared.hdr.bits)));
            if recent_headers.len() > 64 {
                recent_headers.pop_front();
            }
            recent_hashes.insert(next_height, blk.hash.clone());
            if recent_hashes.len() > 512 {
                if let Some(oldest) = recent_hashes.keys().next().copied() {
                    recent_hashes.remove(&oldest);
                }
            }

            // Always keep rolling block_cache (capped at 1,000) and undo_log (capped at 384)
            // regardless of untrusted relay `tip_hint` so MTP/Explorer/Reorg never end up empty.
            let effective_tip = display_tip.max(next_height);
            let keep_cache = true;
            let keep_undo = true;

            if apply_verified_prepared_block(
                &mut bulk_state,
                &blk,
                &prepared,
                target_spk.as_ref(),
                now_sec,
                scanner.min_margin_hours,
                keep_cache,
                keep_undo,
            ) {
                batch_vault_changed = true;
            }

            all_verified_blocks.push(blk);

            if next_height.is_multiple_of(500) || next_height == effective_tip {
                update_sync_progress_metrics(scanner, next_height).await;
            }
            next_height += 1;
        }

        let current_verified = next_height.saturating_sub(1);
        update_sync_progress_metrics(scanner, current_verified).await;
        if current_verified > 0 {
            bulk_state
                .sync_vault_preview(scanner, current_verified as u32, batch_vault_changed)
                .await;
            let active = bulk_state
                .local_swaps
                .values()
                .filter(|s| {
                    (s.status == SwapStatus::Active || s.status == SwapStatus::ExpiringSoon)
                        && !s.is_spent
                })
                .count();
            let bps = *scanner.sync_blocks_per_sec.read().await;
            let eff_tip = display_tip.max(current_verified);
            info!(
                "[TRU-CHAIN-INTEGRITY] Verified: #{}/#{} ({:.1}%) | Speed: {:.0} blk/s | Swaps: {} (Active: {}) | Tip: {}...",
                current_verified,
                eff_tip,
                (current_verified as f64 / eff_tip.max(1) as f64) * 100.0,
                bps,
                bulk_state.local_swaps.len(),
                active,
                &last_hash[..16.min(last_hash.len())]
            );
        }

        let at_tail = batch_len < batch_stride && (known_tip == 0 || next_height > known_tip);
        if aborted || at_tail {
            for (_, _, h) in prefetch_queue.drain(..) {
                h.abort();
            }
            break;
        }

        current_res = match prefetch_queue.pop_front() {
            Some((_, _, h)) => match h.await {
                Ok(res) => res,
                Err(e) => Err(format!("relay prefetch task failed: {}", e)),
            },
            None => {
                if known_tip > 0 && next_height > known_tip {
                    break;
                }
                fetch_relay_chain_batch(&client, &base_url, next_height, batch_stride).await
            }
        };
    }

    for (_, _, h) in prefetch_queue.drain(..) {
        h.abort();
    }

    *scanner.last_verified_hash.write().await = last_hash;
    *scanner.recent_block_hashes.write().await = recent_hashes;
    bulk_state.commit(scanner).await;

    // If the active vault address was set or switched mid-batch-sync, rebuild vault_utxos
    // from the committed address_utxos index and refresh mature balance respecting mempool spends.
    let current_spk = scanner.vault_spk.read().await.clone();
    if current_spk != target_spk {
        if let Some(addr) = scanner.vault_address.read().await.clone() {
            scanner.set_vault_address(&addr).await;
        }
    } else {
        scanner.refresh_mature_vault_balance(0).await;
    }

    let verified_after = next_height.saturating_sub(1);
    let added = verified_after.saturating_sub(initial_verified);
    if added > 0 {
        info!(
            "[TRU-SCANNER] Trustless relay batch phase verified {} blocks (#{} -> #{}).",
            added,
            initial_verified + 1,
            verified_after
        );
        #[cfg(target_os = "android")]
        crate::android::android_log(&format!(
            "[TRU-SCANNER] Trustless relay batch phase verified {} blocks (#{} -> #{}).",
            added,
            initial_verified + 1,
            verified_after
        ));
    }
    verified_after
}

pub(crate) async fn run_initial_sync(
    scanner: &Arc<BlockScanner>,
    cache_path: &Path,
    all_verified_blocks: &mut Vec<BlockProto>,
    block_rx: &mut tokio::sync::broadcast::Receiver<BlockProto>,
) {
    let initial_verified = scanner.verified_height.load(Ordering::Relaxed);
    let target = scanner.target_height.load(Ordering::Relaxed);

    if initial_verified < target {
        info!(
            "[TRU-SCANNER] Connected to P2P network. Syncing ledger with chain validation #{} -> #{}...",
            initial_verified + 1,
            target
        );
    } else {
        info!(
            "[TRU-SCANNER] Chain already up-to-date with P2P network tip #{}! Instant startup.",
            target
        );
    }

    scanner
        .is_scanning
        .store(initial_verified < target, Ordering::SeqCst);
    *scanner.sync_start_time.write().await = Some(Instant::now());

    let mut last_saved_verified = initial_verified;
    let verified_after_batch = sync_from_relay_batches(
        scanner,
        cache_path,
        all_verified_blocks,
        initial_verified,
        &mut last_saved_verified,
    )
    .await;

    let p2p_tip = scanner.p2p_node.current_height().min(5_000_000);
    scanner
        .target_height
        .store(verified_after_batch.max(p2p_tip), Ordering::SeqCst);

    let mut requested_height: u64 = verified_after_batch + 1;
    let mut next_verify_height: u64 = verified_after_batch + 1;
    let mut pending_requests: HashMap<u64, (Instant, usize)> = HashMap::new();
    let mut reorder_buffer: BTreeMap<u64, BlockProto> = BTreeMap::new();
    let min_allowed_rollback = verified_after_batch
        .saturating_sub(crate::tru_p2p::scanner::types::MAX_REORG_DEPTH);
    let mut initial_rollbacks: u32 = 0;
    let mut fork_peer_retries: HashMap<u64, usize> = HashMap::new();

    let mut retry_ticker = tokio::time::interval(Duration::from_millis(250));
    retry_ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    while next_verify_height <= scanner.target_height.load(Ordering::Relaxed) {
        scanner.is_scanning.store(true, Ordering::SeqCst);
        let current_tip = scanner.p2p_node.current_height();
        if current_tip > scanner.target_height.load(Ordering::Relaxed) {
            scanner.target_height.store(current_tip, Ordering::SeqCst);
        }
        let tip = scanner.target_height.load(Ordering::Relaxed);
        let active_peers = scanner.p2p_node.peer_count().max(1) as usize;
        let max_in_flight = (active_peers * MAX_IN_FLIGHT_PER_PEER).clamp(64, 256);

        let mut batch = Vec::new();
        while pending_requests.len() + batch.len() < max_in_flight
            && requested_height <= tip
            && requested_height < next_verify_height + MAX_AHEAD
        {
            batch.push(requested_height);
            requested_height += 1;
        }

        if !batch.is_empty() {
            let now = Instant::now();
            for &h in &batch {
                pending_requests.insert(h, (now, 0));
            }
            scanner.p2p_node.send_get_blocks_batch(&batch).await;
        }

        tokio::select! {
            recv_res = block_rx.recv() => {
                match recv_res {
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Ok(blk) => {
                        let h = blk.height as u64;
                        pending_requests.remove(&h);
                        let max_reorder_h = next_verify_height.saturating_add(MAX_AHEAD * 2);
                        if h >= next_verify_height && h <= max_reorder_h {
                            reorder_buffer.retain(|&rh, _| rh >= next_verify_height && rh <= max_reorder_h);
                            if reorder_buffer.len() >= 2048 && !reorder_buffer.contains_key(&h) {
                                if let Some(&highest) = reorder_buffer.keys().next_back() {
                                    if h < highest {
                                        reorder_buffer.remove(&highest);
                                        reorder_buffer.insert(h, blk);
                                    }
                                }
                            } else {
                                reorder_buffer.insert(h, blk);
                            }
                        }

                        while let Some(current_blk) = reorder_buffer.remove(&next_verify_height) {
                            match verify_and_commit_initial_block(
                                scanner,
                                all_verified_blocks,
                                &current_blk,
                                next_verify_height,
                                tip,
                            )
                            .await
                            {
                                VerifyInitialBlockResult::Accepted => {
                                    if (next_verify_height.is_multiple_of(CACHE_SAVE_INTERVAL_BLOCKS)
                                        || next_verify_height == tip)
                                        && next_verify_height > last_saved_verified
                                        && crate::tru_p2p::chain_cache::save_cached_chain(cache_path, all_verified_blocks).is_ok()
                                    {
                                        last_saved_verified = next_verify_height;
                                    }
                                    next_verify_height += 1;
                                }
                                VerifyInitialBlockResult::Rejected { prev_hash_broken } => {
                                    let rollback_to = next_verify_height.saturating_sub(2);
                                    let cand_hdr = crate::tru_p2p::scanner::header::parse_tru_block_header(&current_blk.header);
                                    let tip_hdr = all_verified_blocks
                                        .last()
                                        .and_then(|b| crate::tru_p2p::scanner::header::parse_tru_block_header(&b.header));
                                    let has_sufficient_work = match (cand_hdr, tip_hdr) {
                                        (Some(ch), Some(th)) => {
                                            if current_blk.height > 60 && current_blk.height.is_multiple_of(60) {
                                                true
                                            } else {
                                                crate::tru_p2p::scanner::consensus::compute_block_work_256(ch.bits)
                                                    >= crate::tru_p2p::scanner::consensus::compute_block_work_256(th.bits)
                                            }
                                        }
                                        _ => false,
                                    };
                                    let tries = fork_peer_retries.entry(next_verify_height).or_insert(0);
                                    let need_peer_confirm_first = prev_hash_broken
                                        && active_peers > 1
                                        && *tries == 0;
                                    if need_peer_confirm_first {
                                        *tries += 1;
                                        warn!(
                                            "[TRU-CHAIN-INTEGRITY] Block #{} prev_hash mismatch from first peer; querying alternate peer before rolling back...",
                                            next_verify_height
                                        );
                                        pending_requests.insert(next_verify_height, (Instant::now(), 1));
                                        let _ = scanner.p2p_node.send_get_block_with_offset(next_verify_height, 1).await;
                                        break;
                                    } else if prev_hash_broken
                                        && has_sufficient_work
                                        && next_verify_height > 1
                                        && !all_verified_blocks.is_empty()
                                        && rollback_to >= min_allowed_rollback
                                        && initial_rollbacks < 32
                                    {
                                        fork_peer_retries.remove(&next_verify_height);
                                        initial_rollbacks += 1;
                                        warn!(
                                            "[TRU-CHAIN-INTEGRITY] Chain fork encountered in batch sync at #{} (rollback {}/32). Rolling back tip to #{} to search for common ancestor...",
                                            next_verify_height - 1, initial_rollbacks, rollback_to
                                        );
                                        scanner.rollback_to_height(rollback_to, all_verified_blocks, cache_path).await;
                                        last_saved_verified = rollback_to;
                                        next_verify_height = rollback_to + 1;
                                        requested_height = next_verify_height;
                                        pending_requests.clear();
                                        reorder_buffer.clear();
                                        let _ = scanner.p2p_node.send_get_block(next_verify_height).await;
                                        break;
                                    } else {
                                        warn!(
                                            "[TRU-CHAIN-INTEGRITY] Rejecting invalid block #{}. Re-requesting with peer offset...",
                                            next_verify_height
                                        );
                                        pending_requests.insert(next_verify_height, (Instant::now(), 1));
                                        let _ = scanner.p2p_node.send_get_block_with_offset(next_verify_height, 1).await;
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
            }
            _ = retry_ticker.tick() => {
                let now = Instant::now();
                let mut to_retry = Vec::new();

                if !reorder_buffer.contains_key(&next_verify_height) && next_verify_height <= tip {
                    let should_retry = if let Some(&(sent_at, _retry_count)) = pending_requests.get(&next_verify_height) {
                        now.duration_since(sent_at) > Duration::from_millis(350)
                    } else {
                        true
                    };
                    if should_retry {
                        let offset = pending_requests.get(&next_verify_height).map(|x| x.1 + 1).unwrap_or(1);
                        to_retry.push((next_verify_height, offset));
                    }
                }

                for (&h, &(sent_at, retry_count)) in pending_requests.iter() {
                    if h != next_verify_height && now.duration_since(sent_at) > Duration::from_millis(1200) {
                        to_retry.push((h, retry_count + 1));
                    }
                }

                for (h, next_offset) in to_retry.into_iter().take(64) {
                    pending_requests.insert(h, (now, next_offset));
                    let _ = scanner.p2p_node.send_get_block_with_offset(h, next_offset).await;
                }
            }
        }
    }

    scanner.is_scanning.store(false, Ordering::SeqCst);
    let final_verified = scanner.verified_height.load(Ordering::Relaxed);
    if final_verified > last_saved_verified {
        let _ = crate::tru_p2p::chain_cache::save_cached_chain(cache_path, all_verified_blocks);
    }
    scanner.sync_verified_blocks_snapshot(all_verified_blocks).await;
    let total_swaps = scanner.all_swaps.read().await.len();
    let active_swaps = scanner.get_active_swaps().await.len();
    let tip_hash = scanner.last_verified_hash.read().await.clone();

    if let Some(start) = *scanner.sync_start_time.read().await {
        let total_dur = start.elapsed().as_secs_f64();
        *scanner.sync_duration_secs.write().await = total_dur;
        let final_bps = final_verified as f64 / total_dur.max(0.001);
        *scanner.sync_blocks_per_sec.write().await = final_bps;
        info!(
            "[TRU-SCANNER] Full historical scan & verification COMPLETE (#1 to #{}). Finished in {:.2}s ({:.0} blk/s). Found {} total swaps ({} active). Tip Hash: {}",
            scanner.scanned_height.load(Ordering::Relaxed),
            total_dur,
            final_bps,
            total_swaps,
            active_swaps,
            tip_hash
        );
    }

    while block_rx.try_recv().is_ok() {}
}

