pub mod state;
pub mod tx_processor;

use std::time::{SystemTime, UNIX_EPOCH};

use super::header::parse_tru_block_header;
use super::pipeline::verify::{precompute_tx_metadata, PreparedBlock, PreparedTx};
use super::tx_parser::parse_any_tx;
use super::types::{
    BlockUndo, CachedBlockTxSummary, CachedTruBlock, CachedTruTx, CachedTruTxIn, CachedTruTxOut,
    TruBlockHeader,
};
use super::BlockScanner;
use crate::tru_p2p::wire::BlockProto;
use state::BulkIndexerState;
use tx_processor::{process_bulk_inputs, process_bulk_outputs_with_meta};

fn prepare_cached_block(blk: &BlockProto) -> (Option<TruBlockHeader>, Vec<PreparedTx>) {
    let hdr = parse_tru_block_header(&blk.header);
    let txs = blk
        .transactions
        .iter()
        .filter_map(|raw_tx| parse_any_tx(raw_tx.as_bytes()).map(precompute_tx_metadata))
        .collect();
    (hdr, txs)
}

fn prepare_cached_blocks_parallel(
    blocks: &[BlockProto],
) -> Vec<(Option<TruBlockHeader>, Vec<PreparedTx>)> {
    if blocks.len() < 16 {
        return blocks.iter().map(prepare_cached_block).collect();
    }
    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(2, 8)
        .min(blocks.len());
    let chunk_size = blocks.len().div_ceil(workers);
    let mut chunk_results: Vec<Vec<(Option<TruBlockHeader>, Vec<PreparedTx>)>> = Vec::new();
    std::thread::scope(|s| {
        let handles: Vec<_> = blocks
            .chunks(chunk_size)
            .map(|chunk| s.spawn(move || chunk.iter().map(prepare_cached_block).collect::<Vec<_>>()))
            .collect();
        chunk_results = handles
            .into_iter()
            .map(|h| h.join().unwrap_or_default())
            .collect();
    });
    let mut flat = Vec::with_capacity(blocks.len());
    for chunk in chunk_results {
        flat.extend(chunk);
    }
    flat
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_prepared_block_to_bulk_state(
    state: &mut BulkIndexerState,
    blk: &BlockProto,
    header_opt: Option<&TruBlockHeader>,
    txs: &[PreparedTx],
    target_spk: Option<&String>,
    now_sec: u32,
    min_margin_hours: f64,
    keep_cache: bool,
    keep_undo: bool,
) -> bool {
    let block_height = blk.height;
    let mut vault_changed = false;
    let mut undo = keep_undo.then(|| BlockUndo {
        height: block_height,
        ..Default::default()
    });

    let block_time = header_opt
        .map(|h| h.timestamp as u64)
        .unwrap_or(now_sec as u64);
    let block_version = header_opt.map(|h| h.version).unwrap_or(1);
    let (prev_hash, merkle_root, bits, nonce) = if let Some(h) = header_opt {
        (h.prev_hash.clone(), h.merkle_root.clone(), h.bits, h.nonce)
    } else {
        (String::new(), String::new(), 0, 0)
    };

    let mut block_txids: Vec<String> = Vec::new();
    let mut block_tx_summaries: Vec<CachedBlockTxSummary> = Vec::new();
    let mut block_total_atoms = 0u64;
    let cutoff =
        block_height.saturating_sub(crate::tru_p2p::scanner::consensus::COINBASE_MATURITY + 200);

    for ptx in txs {
        let parsed = &ptx.parsed;
        if keep_cache {
            block_txids.push(parsed.txid.clone());
        }
        if let Some(ref mut u) = undo {
            u.txids.push(parsed.txid.clone());
        }
        if ptx.is_cb {
            state
                .local_coinbase_heights
                .insert(parsed.txid.to_lowercase(), block_height);
            if state.local_coinbase_heights.len() > 2000 {
                state.local_coinbase_heights.retain(|_, &mut h| h >= cutoff);
            }
        }
        if !ptx.is_ev {
            block_total_atoms = block_total_atoms.saturating_add(ptx.total_out_atoms);
        }

        if keep_cache {
            let mut tx_has_quantum_out = false;
            let cached_inputs: Vec<CachedTruTxIn> = parsed
                .inputs
                .iter()
                .map(|in_tx| {
                    let is_in_cb = ptx.is_cb || in_tx.prev_txid.chars().all(|c| c == '0');
                    let is_quantum = in_tx.script_sig.len() >= 2000;
                    CachedTruTxIn {
                        prev_txid: in_tx.prev_txid.clone(),
                        prev_vout: in_tx.prev_vout,
                        script_sig: in_tx.script_sig.clone(),
                        is_coinbase: is_in_cb,
                        is_quantum,
                    }
                })
                .collect();

            let mut is_htlc_tx = false;
            let cached_outputs: Vec<CachedTruTxOut> = parsed
                .outputs
                .iter()
                .enumerate()
                .map(|(idx, out)| {
                    let meta = ptx.out_meta.get(idx);
                    let is_htlc = meta.is_some_and(|m| m.htlc.is_some());
                    if is_htlc {
                        is_htlc_tx = true;
                    }
                    let is_vault = target_spk
                        .map(|s| s == &out.script_pubkey)
                        .unwrap_or(false);
                    let address = meta.and_then(|m| m.address.clone());
                    let is_quantum = address
                        .as_ref()
                        .map(|a| a.starts_with("truq1:"))
                        .unwrap_or(false);
                    if is_quantum {
                        tx_has_quantum_out = true;
                    }
                    let display_target = address
                        .clone()
                        .unwrap_or_else(|| format!("{}:{}", parsed.txid, out.vout));
                    CachedTruTxOut {
                        vout: out.vout,
                        amount_atoms: out.amount_atoms,
                        amount_tru: crate::core::units::atoms_to_tru(out.amount_atoms),
                        script_pubkey: out.script_pubkey.clone(),
                        address,
                        display_target,
                        is_htlc,
                        is_vault,
                        is_quantum,
                    }
                })
                .collect();

            let is_quantum_tx = tx_has_quantum_out || cached_inputs.iter().any(|i| i.is_quantum);
            let tx_vol_atoms = if ptx.is_ev {
                0u64
            } else if ptx.is_cb {
                50_0000_0000u64
            } else {
                ptx.total_out_atoms
            };

            block_tx_summaries.push(CachedBlockTxSummary {
                txid: parsed.txid.clone(),
                amount_tru: crate::core::units::atoms_to_tru(tx_vol_atoms),
                fee_tru: 0.0001,
                is_evolve: ptx.is_ev,
                is_coinbase: ptx.is_cb,
                is_quantum: is_quantum_tx,
                is_htlc: is_htlc_tx,
            });

            let cached_tx = CachedTruTx {
                txid: parsed.txid.clone(),
                version: if parsed.version != 1 {
                    parsed.version
                } else {
                    block_version
                },
                lock_time: parsed.lock_time,
                is_coinbase: ptx.is_cb,
                is_quantum: is_quantum_tx,
                is_evolve: ptx.is_ev,
                block_height: Some(block_height),
                block_hash: Some(blk.hash.clone()),
                confirmations: 1,
                timestamp: block_time,
                inputs: cached_inputs,
                outputs: cached_outputs,
            };
            state
                .local_tx_cache
                .insert(parsed.txid.to_lowercase(), cached_tx);
        }

        if process_bulk_outputs_with_meta(
            state,
            parsed,
            Some(&ptx.out_meta),
            target_spk,
            block_height,
            now_sec,
            min_margin_hours,
            &mut undo,
        ) {
            vault_changed = true;
        }

        if process_bulk_inputs(state, parsed, target_spk, block_time as u32, &mut undo) {
            vault_changed = true;
        }
    }

    if keep_cache {
        let formatted_time = chrono::DateTime::<chrono::Utc>::from(
            std::time::UNIX_EPOCH + std::time::Duration::from_secs(block_time),
        )
        .format("%m/%d/%Y, %I:%M:%S %p UTC")
        .to_string();

        let cached_blk = CachedTruBlock {
            height: blk.height,
            hash: blk.hash.clone(),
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
        state.local_block_cache.insert(blk.height, cached_blk);
        while state.local_block_cache.len() > 1000 {
            if let Some((_, oldest)) = state.local_block_cache.pop_first() {
                for txid in oldest.txids {
                    state.local_tx_cache.remove(&txid.to_lowercase());
                }
            }
        }
    }

    if let Some(u) = undo {
        state.local_undo_log.insert(block_height, u);
        while state.local_undo_log.len() > 384 {
            state.local_undo_log.pop_first();
        }
    }

    vault_changed
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_verified_prepared_block(
    state: &mut BulkIndexerState,
    blk: &BlockProto,
    prepared: &PreparedBlock,
    target_spk: Option<&String>,
    now_sec: u32,
    min_margin_hours: f64,
    keep_cache: bool,
    keep_undo: bool,
) -> bool {
    apply_prepared_block_to_bulk_state(
        state,
        blk,
        Some(&prepared.hdr),
        &prepared.txs,
        target_spk,
        now_sec,
        min_margin_hours,
        keep_cache,
        keep_undo,
    )
}

impl BlockScanner {
    /// Fast batch indexing of verified cached chain snapshot directly in CPU memory
    pub async fn bulk_index_cached_blocks(&self, cached_blocks: &[BlockProto]) {
        let count = cached_blocks.len();
        if count == 0 {
            return;
        }

        let now_sec = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as u32;

        let target_spk = self.vault_spk.read().await.clone();
        let mut state = BulkIndexerState::new();
        let prepared = prepare_cached_blocks_parallel(cached_blocks);

        let tail_cache_start = count.saturating_sub(1000);
        let undo_start = count.saturating_sub(384);

        for (idx, (blk, (header_opt, txs))) in
            cached_blocks.iter().zip(prepared.iter()).enumerate()
        {
            apply_prepared_block_to_bulk_state(
                &mut state,
                blk,
                header_opt.as_ref(),
                txs,
                target_spk.as_ref(),
                now_sec,
                self.min_margin_hours,
                idx >= tail_cache_start,
                idx >= undo_start,
            );
        }

        state.commit(self).await;
    }
}

