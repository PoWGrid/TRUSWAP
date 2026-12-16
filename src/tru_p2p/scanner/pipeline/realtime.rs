use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tracing::{debug, info, warn};

use super::realtime_reorg::{
    accept_verified_block, drain_contiguous_blocks, handle_realtime_fork, handle_watchdog_reorg,
};
use super::verify::validate_realtime_block;
use crate::tru_p2p::scanner::header::parse_tru_block_header;
use crate::tru_p2p::scanner::types::{TruBlockHeader, MAX_REORG_DEPTH};
use crate::tru_p2p::scanner::BlockScanner;
use crate::tru_p2p::wire::BlockProto;

pub(crate) async fn run_realtime_loop(
    scanner: Arc<BlockScanner>,
    cache_path: &Path,
    mut all_verified_blocks: Vec<BlockProto>,
    mut block_rx: tokio::sync::broadcast::Receiver<BlockProto>,
) {
    let mut tip_poll_ticker = tokio::time::interval(Duration::from_millis(250));
    tip_poll_ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut watchdog_ticker = tokio::time::interval(Duration::from_millis(1000));
    watchdog_ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut last_advance_time = Instant::now();
    let mut last_seen_verified = scanner.verified_height.load(Ordering::Relaxed);
    let mut realtime_reorder: BTreeMap<u64, BlockProto> = BTreeMap::new();
    let mut fork_blocks: HashMap<String, (BlockProto, TruBlockHeader)> = HashMap::new();

    loop {
        tokio::select! {
            _ = scanner.p2p_node.tip_notify.notified() => {
                let net_tip = scanner.p2p_node.current_height();
                let cur_verified = scanner.verified_height.load(Ordering::Relaxed);
                if net_tip > cur_verified {
                    scanner.target_height.fetch_max(net_tip, Ordering::Relaxed);
                    let mut missing = Vec::new();
                    for missing_h in (cur_verified + 1)..=net_tip {
                        if !realtime_reorder.contains_key(&missing_h) {
                            missing.push(missing_h);
                            if missing.len() >= 64 {
                                break;
                            }
                        }
                    }
                    if !missing.is_empty() {
                        scanner.p2p_node.send_get_blocks_batch(&missing).await;
                    }
                }
            }
            _ = tip_poll_ticker.tick() => {
                let net_tip = scanner.p2p_node.current_height();
                let cur_verified = scanner.verified_height.load(Ordering::Relaxed);
                if net_tip > cur_verified {
                    scanner.target_height.fetch_max(net_tip, Ordering::Relaxed);
                    debug!(
                        "[TRU-SCANNER] Real-time network tip ahead: #{} > #{} (gap: {}). Fetching missing blocks...",
                        net_tip, cur_verified, net_tip - cur_verified
                    );
                    let mut missing = Vec::new();
                    for missing_h in (cur_verified + 1)..=net_tip {
                        if !realtime_reorder.contains_key(&missing_h) {
                            missing.push(missing_h);
                            if missing.len() >= 64 {
                                break;
                            }
                        }
                    }
                    if !missing.is_empty() {
                        scanner.p2p_node.send_get_blocks_batch(&missing).await;
                    }
                }
            }
            _ = watchdog_ticker.tick() => {
                let net_tip = scanner.p2p_node.current_height();
                let mut cur_verified = scanner.verified_height.load(Ordering::Relaxed);
                if cur_verified > last_seen_verified {
                    last_seen_verified = cur_verified;
                    last_advance_time = Instant::now();
                }

                let reorg_candidate = realtime_reorder
                    .get(&(cur_verified + 1))
                    .and_then(|blk| parse_tru_block_header(&blk.header).map(|hdr| (blk.height as u64, hdr)));

                if let Some((next_h, next_hdr)) = reorg_candidate {
                    let cur_tip = scanner.last_verified_hash.read().await.clone();
                    if !cur_tip.is_empty() && next_hdr.prev_hash != cur_tip {
                        let (new_verified, new_advance) = handle_watchdog_reorg(
                            &scanner,
                            cache_path,
                            &mut all_verified_blocks,
                            &mut realtime_reorder,
                            &mut fork_blocks,
                            cur_verified,
                            next_h,
                            &next_hdr,
                            net_tip,
                            last_advance_time,
                        ).await;
                        cur_verified = new_verified;
                        last_seen_verified = cur_verified;
                        last_advance_time = new_advance;
                    }
                }

                if net_tip > cur_verified && last_advance_time.elapsed() > Duration::from_millis(2000) {
                    debug!(
                        "[AUTONOMOUS-SYNC] Chain at #{} catching up to network #{}...",
                        cur_verified, net_tip
                    );

                    if last_advance_time.elapsed() > Duration::from_millis(5000) {
                        realtime_reorder.clear();
                        let heal_start = cur_verified.saturating_sub(32).max(1);
                        let end_h = net_tip.min(cur_verified + 32);
                        let missing: Vec<u64> = (heal_start..=end_h).collect();
                        if !missing.is_empty() {
                            scanner.p2p_node.broadcast_get_blocks(&missing).await;
                        }
                        last_advance_time = Instant::now();
                    } else {
                        let end_h = net_tip.min(cur_verified + 32);
                        let missing: Vec<u64> = ((cur_verified + 1)..=end_h).collect();
                        if !missing.is_empty() {
                            scanner.p2p_node.broadcast_get_blocks(&missing).await;
                        }
                    }
                }

                if last_advance_time.elapsed() > Duration::from_secs(3) {
                    scanner.p2p_node.query_height_from_peers().await;
                }
            }
            recv_res = block_rx.recv() => {
                let blk = match recv_res {
                    Ok(b) => b,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                        debug!("[TRU-SCANNER] Realtime broadcast lagged by {} blocks, continuing...", skipped);
                        continue;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        warn!("[TRU-SCANNER] Realtime block broadcast channel closed!");
                        break;
                    }
                };
                let h = blk.height as u64;
                let mut current_verified = scanner.verified_height.load(Ordering::Relaxed);

                {
                    let r = scanner.recent_block_hashes.read().await;
                    if let Some(existing_hash) = r.get(&h) {
                        if *existing_hash == blk.hash {
                            continue;
                        }
                    }
                }

                if h < current_verified.saturating_sub(MAX_REORG_DEPTH + 32) {
                    continue;
                }

                let tip_hash = scanner.last_verified_hash.read().await.clone();
                let (crypto_valid, maybe_hdr) = validate_realtime_block(&blk);
                if !crypto_valid {
                    scanner.integrity_violations.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
                let Some(hdr) = maybe_hdr else {
                    scanner.integrity_violations.fetch_add(1, Ordering::Relaxed);
                    continue;
                };

                if h == current_verified + 1 && (hdr.prev_hash == tip_hash || tip_hash.is_empty()) {
                    // Defense-in-depth (in addition to TR09 >= 50k): reject any block whose tx strips
                    // script_sig on a known HTLC spend before caching blk.hash in recent_block_hashes.
                    let has_stripped_htlc_spend = {
                        let swaps = scanner.all_swaps.read().await;
                        if swaps.is_empty() {
                            false
                        } else {
                            blk.transactions.iter().skip(1).any(|raw| {
                                crate::tru_p2p::scanner::tx_parser::parse_serialized_tx(raw)
                                    .map(|p| {
                                        p.inputs.iter().any(|inp| {
                                            let k = format!("{}:{}", inp.prev_txid, inp.prev_vout);
                                            let kl = format!("{}:{}", inp.prev_txid.to_lowercase(), inp.prev_vout);
                                            (swaps.contains_key(&k) || swaps.contains_key(&kl))
                                                && inp.script_sig.trim().len() < 20
                                        })
                                    })
                                    .unwrap_or(false)
                            })
                        }
                    };
                    if has_stripped_htlc_spend {
                        warn!("[TRU-CHAIN-INTEGRITY] Realtime block #{} rejected: stripped/empty script_sig on HTLC spend", h);
                        scanner.integrity_violations.fetch_add(1, Ordering::Relaxed);
                        continue;
                    }
                    if let Err(reason) = super::fork_work::verify_chain_block_bits(
                        &scanner,
                        &all_verified_blocks,
                        current_verified as u32,
                        &[],
                        blk.height,
                        hdr.bits,
                    )
                    .await
                    {
                        warn!("[TRU-CHAIN-INTEGRITY] Realtime block #{} rejected: {}", h, reason);
                        scanner.integrity_violations.fetch_add(1, Ordering::Relaxed);
                        continue;
                    }
                    accept_verified_block(&scanner, &mut all_verified_blocks, &blk).await;
                    if all_verified_blocks.len().is_multiple_of(5) {
                        let _ = crate::tru_p2p::chain_cache::save_cached_chain(cache_path, &all_verified_blocks);
                    }
                    info!(
                        "[TRU-CHAIN-INTEGRITY] Contiguous block #{} accepted & verified. New Tip: {}",
                        h,
                        &blk.hash[..16.min(blk.hash.len())]
                    );

                    current_verified = h;
                    let (drained_h, drained_adv) = drain_contiguous_blocks(
                        &scanner,
                        &mut realtime_reorder,
                        &mut all_verified_blocks,
                        current_verified,
                    ).await;
                    current_verified = drained_h;
                    last_seen_verified = current_verified;
                    last_advance_time = drained_adv;
                    fork_blocks.retain(|_, (b, _)| (b.height as u64) >= current_verified.saturating_sub(MAX_REORG_DEPTH));
                } else if h > current_verified + 1 {
                    const MAX_REALTIME_REORDER_AHEAD: u64 = 512;
                    const MAX_REALTIME_REORDER_LEN: usize = 512;
                    if h <= current_verified + MAX_REALTIME_REORDER_AHEAD {
                        realtime_reorder.retain(|&rh, _| {
                            rh > current_verified && rh <= current_verified + MAX_REALTIME_REORDER_AHEAD
                        });
                        if realtime_reorder.len() >= MAX_REALTIME_REORDER_LEN
                            && !realtime_reorder.contains_key(&h)
                        {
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
                    let missing_end = h.min(current_verified + 64);
                    let missing: Vec<u64> = ((current_verified + 1)..=missing_end)
                        .filter(|missing_h| !realtime_reorder.contains_key(missing_h))
                        .collect();
                    if !missing.is_empty() {
                        scanner.p2p_node.send_get_blocks_batch(&missing).await;
                    }
                } else if hdr.prev_hash != tip_hash {
                    let (fork_h, fork_adv) = handle_realtime_fork(
                        &scanner,
                        cache_path,
                        &mut all_verified_blocks,
                        &mut realtime_reorder,
                        &mut fork_blocks,
                        current_verified,
                        &blk,
                        &hdr,
                        last_advance_time,
                    ).await;
                    current_verified = fork_h;
                    last_seen_verified = current_verified;
                    last_advance_time = fork_adv;
                }
            }
        }
    }
}
