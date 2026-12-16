pub mod block_cache;
pub mod htlc_vault;
pub mod mempool_evict;
pub mod tx_cache;

use std::sync::atomic::Ordering;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::tru_p2p::scanner::header::{compute_tru_block_hash, parse_tru_block_header};
use crate::tru_p2p::scanner::tx_parser::parse_any_tx;
use crate::tru_p2p::scanner::types::{BlockUndo, CachedBlockTxSummary};
use crate::tru_p2p::scanner::BlockScanner;
use crate::tru_p2p::wire::BlockProto;

impl BlockScanner {
    /// Processes all transactions in a block to detect HTLC creations, spends, and index explorer data
    pub async fn process_block(&self, blk: &BlockProto) {
        let block_height = blk.height;
        let mut undo = BlockUndo {
            height: block_height,
            ..Default::default()
        };
        let now_sec = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as u32;

        let target_spk = self.vault_spk.read().await.clone();
        let header_opt = parse_tru_block_header(&blk.header);
        let block_time = header_opt
            .as_ref()
            .map(|h| h.timestamp as u64)
            .unwrap_or(now_sec as u64);
        let block_version = header_opt.as_ref().map(|h| h.version).unwrap_or(1);
        let block_hash = if !blk.hash.is_empty() {
            blk.hash.clone()
        } else if let Some(ref h) = header_opt {
            compute_tru_block_hash(h).unwrap_or_default()
        } else {
            String::new()
        };

        let mut block_txids: Vec<String> = Vec::new();
        let mut block_tx_summaries: Vec<CachedBlockTxSummary> = Vec::new();
        let mut block_total_atoms = 0u64;

        for raw_tx in &blk.transactions {
            if let Some(parsed) = parse_any_tx(raw_tx.as_bytes()) {
                block_txids.push(parsed.txid.clone());
                undo.txids.push(parsed.txid.clone());

                let is_cb = parsed.is_coinbase
                    || parsed
                        .inputs
                        .iter()
                        .any(|in_tx| in_tx.prev_txid.chars().all(|c| c == '0'));
                if is_cb {
                    let cutoff = block_height.saturating_sub(super::consensus::COINBASE_MATURITY + 200);
                    let mut cb = self.coinbase_heights.write().await;
                    cb.insert(parsed.txid.to_lowercase(), block_height);
                    if cb.len() > 2000 {
                        cb.retain(|_, &mut h| h >= cutoff);
                    }
                }
                let is_ev = parsed.outputs.iter().any(|o| {
                    let spk = o.script_pubkey.to_lowercase();
                    spk.starts_with("6a")
                        && (spk.contains("5452555f45564f4c5645")
                            || spk.contains("5452555f544f4b454e5f45564f4c5645"))
                });

                if !is_ev {
                    for out in &parsed.outputs {
                        block_total_atoms = block_total_atoms.saturating_add(out.amount_atoms);
                    }
                }

                let summary = tx_cache::index_tx_for_cache_and_addresses(
                    self,
                    &parsed,
                    block_height,
                    &block_hash,
                    block_time,
                    block_version,
                    target_spk.as_ref(),
                    is_cb,
                    is_ev,
                    &mut undo,
                )
                .await;
                block_tx_summaries.push(summary);

                htlc_vault::process_tx_outputs_for_vault_and_htlc(
                    self,
                    &parsed,
                    block_height,
                    target_spk.as_ref(),
                    now_sec,
                    &mut undo,
                )
                .await;

                htlc_vault::process_tx_inputs_for_vault_and_htlc(
                    self,
                    &parsed,
                    target_spk.as_ref(),
                    now_sec,
                    &mut undo,
                )
                .await;
            }
        }

        if target_spk.is_some() {
            let eff_h = self
                .verified_height
                .load(Ordering::Relaxed)
                .max(self.scanned_height.load(Ordering::Relaxed))
                .max(block_height as u64) as u32;
            let utxos = self.vault_utxos.read().await;
            let spends = self.vault_mempool_spends.read().await;
            let tx_cache = self.tx_cache.read().await;
            let cb_heights = self.coinbase_heights.read().await;
            let total_atoms = super::tx_verify::sum_mature_vault_atoms(
                &utxos, Some(&spends), eff_h, &tx_cache, &cb_heights,
            );
            self.vault_balance_atoms.store(total_atoms, Ordering::Relaxed);
        }

        mempool_evict::evict_confirmed_and_double_spends_from_mempool(
            self,
            blk,
            block_height,
        )
        .await;

        block_cache::cache_block_and_record_undo(
            self,
            blk,
            block_height,
            block_hash,
            block_time,
            block_version,
            block_total_atoms,
            block_txids,
            block_tx_summaries,
            header_opt.as_ref(),
            undo,
        )
        .await;

        self.prune_mempool().await;
    }
}

