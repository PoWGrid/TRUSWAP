use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tracing::warn;

use crate::relay::state::HotOrderbookState;
use crate::tru_p2p::client::TruP2PNode;
use crate::tru_p2p::scanner::consensus::{
    compute_block_work_256, compute_chain_work_256, validate_expected_bits, U256,
};
use crate::tru_p2p::scanner::header::parse_tru_block_header;
use crate::tru_p2p::wire::BlockProto;

use super::types::{BlockUndoRecord, UtxoGuard};

pub(crate) fn validate_guard_block_bits(
    h: u32,
    bits: u32,
    chain_before: &[BlockProto],
    undo: &[BlockUndoRecord],
) -> Result<(), String> {
    validate_expected_bits(h, bits, |qh| {
        chain_before
            .iter()
            .rev()
            .find(|b| b.height == qh)
            .and_then(|b| parse_tru_block_header(&b.header))
            .map(|hdr| (hdr.timestamp, hdr.bits))
            .or_else(|| {
                undo.iter()
                    .rev()
                    .find(|r| r.height == qh as u64 && r.bits != 0)
                    .map(|r| (r.timestamp, r.bits))
            })
    })
}

impl UtxoGuard {
    /// Resets UTXO/balance state to genesis height 0 when `needs_resync` was flagged,
    /// clears stale pending blocks if provided, and triggers initial block catch-up from `#1`.
    pub async fn apply_needs_resync_if_flagged(
        &self,
        pending_blocks: Option<&mut BTreeMap<u64, (BlockProto, String)>>,
        p2p_node: Option<&TruP2PNode>,
    ) -> bool {
        if !self.needs_resync.swap(false, Ordering::SeqCst) {
            return false;
        }
        self.balances.write().await.clear();
        self.utxos.write().await.clear();
        self.coinbase_outputs.write().await.clear();
        self.undo_history.write().await.clear();
        self.fork_blocks.write().await.clear();
        *self.last_block_hash.write().await = String::new();
        self.tip_height.store(0, Ordering::SeqCst);
        if let Some(pending) = pending_blocks {
            self.pending_blocks_clear.store(false, Ordering::SeqCst);
            pending.clear();
        } else {
            self.pending_blocks_clear.store(true, Ordering::SeqCst);
        }
        if let Some(p2p) = p2p_node {
            let end = p2p.current_height().clamp(1, 32);
            let batch: Vec<u64> = (1..=end).collect();
            p2p.send_get_blocks_batch(&batch).await;
        }
        warn!("[UTXO-GUARD] needs_resync executed: cleared UTXO state and restarted from height #1");
        true
    }

    pub(crate) async fn try_resolve_fork(
        &self,
        pending_blocks: &mut BTreeMap<u64, (BlockProto, String)>,
        orderbook: Option<&Arc<HotOrderbookState>>,
    ) {
        let cur_tip = self.tip_height.load(Ordering::Relaxed);
        let max_depth = crate::tru_p2p::scanner::types::MAX_REORG_DEPTH;
        let undo_snapshot: Vec<_> = self.undo_history.read().await.iter().cloned().collect();
        let last_hash = self.last_block_hash.read().await.clone();
        let fb_snapshot = self.fork_blocks.read().await.clone();
        let min_tip_h = cur_tip.saturating_sub(max_depth);

        let candidates: Vec<_> = fb_snapshot
            .values()
            .filter(|(b, _)| {
                (b.height as u64) >= min_tip_h
                    && b.hash != last_hash
                    && !undo_snapshot.iter().any(|r| r.block_hash == b.hash)
            })
            .cloned()
            .collect();
        if candidates.is_empty() {
            return;
        }

        let mut best: Option<(U256, BlockProto, u64, Vec<BlockProto>)> = None;
        for (tip_blk, tip_prev) in candidates {
            let mut chain = vec![tip_blk.clone()];
            let mut curr_h = tip_blk.height as u64;
            let mut curr_prev = tip_prev;
            let mut ancestor_h = None;
            for _ in 0..=max_depth {
                let parent_h = curr_h.saturating_sub(1);
                if parent_h > 0
                    && undo_snapshot
                        .iter()
                        .any(|r| r.height == parent_h && !r.block_hash.is_empty() && r.block_hash == curr_prev)
                {
                    ancestor_h = Some(parent_h);
                    break;
                }
                if let Some((parent_blk, parent_prev)) = fb_snapshot.get(&curr_prev) {
                    if parent_blk.height as u64 != parent_h {
                        break;
                    }
                    chain.push(parent_blk.clone());
                    curr_h = parent_h;
                    curr_prev = parent_prev.clone();
                } else {
                    break;
                }
            }
            let Some(anc_h) = ancestor_h else { continue };
            if cur_tip.saturating_sub(anc_h) > max_depth
                || !((anc_h + 1)..=cur_tip).all(|h| undo_snapshot.iter().any(|r| r.height == h))
            {
                continue;
            }
            chain.reverse();
            let anc_undo: Vec<_> = undo_snapshot.iter().filter(|r| r.height <= anc_h).cloned().collect();
            let mut bits_ok = true;
            for (idx, b) in chain.iter().enumerate() {
                let Some(hdr) = parse_tru_block_header(&b.header) else {
                    bits_ok = false;
                    break;
                };
                if validate_guard_block_bits(b.height, hdr.bits, &chain[..idx], &anc_undo).is_err() {
                    bits_ok = false;
                    break;
                }
            }
            if !bits_ok {
                continue;
            }
            let Some(fork_work) = compute_chain_work_256(&chain) else { continue };
            let mut replaced_work = U256::ZERO;
            let mut missing = false;
            for rh in (anc_h + 1)..=cur_tip {
                let Some(w) = undo_snapshot
                    .iter()
                    .rev()
                    .find(|r| r.height == rh)
                    .and_then(|r| compute_block_work_256(r.bits))
                else {
                    missing = true;
                    break;
                };
                let Some(sum) = replaced_work.checked_add(w) else {
                    missing = true;
                    break;
                };
                replaced_work = sum;
            }
            let beats = !missing && fork_work > replaced_work;
            if beats
                && best
                    .as_ref()
                    .map(|(bw, bt, _, _)| (fork_work, tip_blk.height) > (*bw, bt.height))
                    .unwrap_or(true)
            {
                best = Some((fork_work, tip_blk, anc_h, chain));
            }
        }

        let Some((_work, tip_blk, anc_h, chain)) = best else { return };
        while self.tip_height.load(Ordering::Relaxed) > anc_h {
            if self.revert_top_block(orderbook).await.is_none() {
                self.needs_resync.store(true, Ordering::Relaxed);
                return;
            }
        }
        for fork_blk in &chain {
            self.apply_block(fork_blk, orderbook).await;
        }
        let new_tip = self.tip_height.load(Ordering::Relaxed);
        {
            let mut fb = self.fork_blocks.write().await;
            for fork_blk in &chain {
                fb.remove(&fork_blk.hash);
            }
            let min_h = new_tip.saturating_sub(max_depth);
            fb.retain(|_, (b, _)| (b.height as u64) > min_h);
        }
        pending_blocks.retain(|&h, _| h > new_tip);
        warn!(
            "[UTXO-GUARD] Chain reorg resolved by heaviest 256-bit PoW: #{} -> #{}, adopted #{} ({})",
            cur_tip, anc_h, new_tip, tip_blk.hash
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tru_p2p::scanner::consensus::{expected_next_bits_tru_core, TRU_POW_LIMIT_BITS};
    use crate::tru_p2p::scanner::header::{compute_tru_block_hash, compute_tru_merkle_root_checked, parse_tru_block_header};

    fn guard_blk(h: u32, prev: &str, ts: u32, bits: u32, tag_hex: &str) -> BlockProto {
        let tx = crate::core::transaction::RawTransaction {
            version: 1,
            inputs: vec![crate::core::transaction::TxInput {
                txid: "00".repeat(32), vout: 0, script_sig: hex::decode(tag_hex).unwrap(), sequence: u32::MAX, pub_key: vec![],
            }],
            outputs: vec![crate::core::transaction::TxOutput {
                amount_atoms: 100_000_000, script_pubkey: hex::decode("76a914000000000000000000000000000000000000000088ac").unwrap(),
            }],
            lock_time: 0,
            token_metadata: None,
        };
        let tx_raw = tx.to_pipe_string(&tx.compute_txid());
        let mr = compute_tru_merkle_root_checked(std::slice::from_ref(&tx_raw)).unwrap();
        let header = format!("1|{}|{}|{}|{}|{}", prev, mr, ts, bits, h);
        let hash = compute_tru_block_hash(&parse_tru_block_header(&header).unwrap()).unwrap();
        BlockProto { height: h, hash, header, transactions: vec![tx_raw], chain_work: h as u64, token_metadata: String::new() }
    }

    #[tokio::test]
    async fn test_v77_utxo_guard_chainwork_reorg_and_needs_resync_reset() {
        let guard = UtxoGuard::new();
        let mut prev = "00".repeat(32);
        let mut b118 = BlockProto::default();
        for h in 1u32..=118 {
            let b = guard_blk(h, &prev, if h == 60 { 1000 } else { 1000 + h * 10 }, TRU_POW_LIMIT_BITS, &format!("{h:04x}"));
            prev = b.hash.clone();
            guard.apply_block(&b, None).await;
            if h == 118 { b118 = b; }
        }
        let hard_bits = expected_next_bits_tru_core(120, TRU_POW_LIMIT_BITS, 2800, Some(1000)).unwrap();
        assert_ne!(hard_bits, TRU_POW_LIMIT_BITS);
        let b119_a = guard_blk(119, &b118.hash, 8200, TRU_POW_LIMIT_BITS, "aa59");
        let b120_a = guard_blk(120, &b119_a.hash, 8260, TRU_POW_LIMIT_BITS, "aa60");
        for b in [&b119_a, &b120_a] { guard.apply_block(b, None).await; }

        let b119_b = guard_blk(119, &b118.hash, 2800, TRU_POW_LIMIT_BITS, "bb59");
        let b120_b = guard_blk(120, &b119_b.hash, 2810, hard_bits, "bb60");
        {
            let mut fb = guard.fork_blocks.write().await;
            fb.insert(b119_b.hash.clone(), (b119_b.clone(), b118.hash.clone()));
            fb.insert(b120_b.hash.clone(), (b120_b.clone(), b119_b.hash.clone()));
        }
        let mut pending = BTreeMap::new();
        guard.try_resolve_fork(&mut pending, None).await;
        assert_eq!(*guard.last_block_hash.read().await, b120_b.hash);

        pending.insert(121, (b120_b, b119_b.hash));
        guard.needs_resync.store(true, Ordering::SeqCst);
        assert!(guard.apply_needs_resync_if_flagged(Some(&mut pending), None).await);
        assert_eq!(guard.tip_height.load(Ordering::SeqCst), 0);
        assert!(guard.undo_history.read().await.is_empty());
        assert!(pending.is_empty());
    }
}
