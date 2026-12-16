use std::sync::Arc;
use tracing::{info, warn};

use crate::relay::state::HotOrderbookState;
use crate::tru_p2p::scanner::parse_serialized_tx;
use crate::tru_p2p::wire::BlockProto;
use super::script::{script_pubkey_to_tru_address, HTLC_TOTAL_FEE_BUFFER_ATOMS};
use super::types::{BlockUndoRecord, UtxoGuard};

impl UtxoGuard {
    /// Applies a block atomically to the in-memory UTXO set and balance indices
    pub async fn apply_block(
        &self,
        blk: &BlockProto,
        orderbook: Option<&Arc<HotOrderbookState>>,
    ) {
        let mut parsed_txs = Vec::with_capacity(blk.transactions.len());
        for raw_tx in &blk.transactions {
            if let Some(parsed) = parse_serialized_tx(raw_tx) {
                parsed_txs.push(parsed);
            }
        }

        let mut affected_addrs = Vec::new();
        let mut confirmed_htlc_outputs = Vec::new();
        let mut spent_utxos = Vec::new();
        let mut created_utxos = Vec::new();
        let mut spent_coinbases = Vec::new();
        let blk_h = blk.height as u64;

        {
            let mut utxos_lock = self.utxos.write().await;
            let mut balances_lock = self.balances.write().await;
            let mut cb_lock = self.coinbase_outputs.write().await;
            for parsed in parsed_txs {
                if !parsed.is_coinbase {
                    for input in parsed.inputs {
                        let utxo_key = format!("{}:{}", input.prev_txid, input.prev_vout);
                        if let Some((cb_addr, cb_atoms, cb_h)) = cb_lock.remove(&utxo_key) {
                            spent_coinbases.push((utxo_key.clone(), cb_addr, cb_atoms, cb_h));
                        }
                        if let Some((addr, spent_atoms)) = utxos_lock.remove(&utxo_key) {
                            if let Some(bal) = balances_lock.get_mut(&addr) {
                                *bal = bal.saturating_sub(spent_atoms);
                            }
                            spent_utxos.push((utxo_key, addr.clone(), spent_atoms));
                            affected_addrs.push(addr);
                        }
                    }
                }

                for out in parsed.outputs {
                    if out.amount_atoms == 0 {
                        continue;
                    }
                    if let Ok(script_bytes) = hex::decode(&out.script_pubkey) {
                        if let Some(htlc) = crate::core::script::inspect_canonical_htlc_script(&script_bytes) {
                            let claim_addr = crate::core::keys::pkh_to_tru_address(&crate::core::keys::hash160(&htlc.claim_pubkey));
                            let refund_addr = crate::core::keys::pkh_to_tru_address(&crate::core::keys::hash160(&htlc.refund_pubkey));
                            confirmed_htlc_outputs.push((
                                hex::encode(htlc.hash160),
                                out.amount_atoms,
                                claim_addr,
                                refund_addr,
                            ));
                            continue;
                        }
                    }
                    if let Some(addr) = script_pubkey_to_tru_address(&out.script_pubkey) {
                        let utxo_key = format!("{}:{}", parsed.txid, out.vout);
                        utxos_lock.insert(utxo_key.clone(), (addr.clone(), out.amount_atoms));
                        if parsed.is_coinbase {
                            cb_lock.insert(utxo_key.clone(), (addr.clone(), out.amount_atoms, blk_h));
                        }
                        let entry = balances_lock.entry(addr).or_insert(0);
                        *entry = entry.saturating_add(out.amount_atoms);
                        created_utxos.push(utxo_key);
                    }
                }
            }
            // Bound coinbase_outputs map by pruning outputs far older than maturity + undo buffer (2200 blocks)
            if blk_h > 2200 && blk_h.is_multiple_of(64) {
                let cutoff = blk_h.saturating_sub(2200);
                cb_lock.retain(|_, (_, _, created_h)| *created_h > cutoff);
            }
            self.tip_height
                .store(blk_h, std::sync::atomic::Ordering::Relaxed);
            if !blk.hash.is_empty() {
                *self.last_block_hash.write().await = blk.hash.clone();
            }
        }

        // Save block undo record for reorg rollbacks (expanded to 2048 blocks buffer)
        let hdr_meta = crate::tru_p2p::scanner::parse_tru_block_header(&blk.header);
        {
            let mut undo_lock = self.undo_history.write().await;
            undo_lock.push_back(BlockUndoRecord {
                height: blk_h,
                block_hash: blk.hash.clone(),
                timestamp: hdr_meta.as_ref().map(|h| h.timestamp).unwrap_or(0),
                bits: hdr_meta
                    .as_ref()
                    .map(|h| h.bits)
                    .unwrap_or(crate::tru_p2p::scanner::consensus::TRU_POW_LIMIT_BITS),
                spent_utxos,
                created_utxos,
                spent_coinbases,
            });
            if undo_lock.len() > 2048 {
                undo_lock.pop_front();
            }
        }

        // Mark confirmed canonical TRU HTLC locks BEFORE pruning ONLY when the HTLC matches an
        // active MATCHED order's expected hash160, TRU amount, and participant TRU addresses.
        // Prevents 1-atom foreign decoys from causing zombie orders, cancel lockout, or penalty bypass.
        if let Some(ob) = orderbook {
            let mut verified_hashes = Vec::new();
            if !confirmed_htlc_outputs.is_empty() {
                let res_lock = ob.matched_reservations.read().await;
                let orders_lock = ob.orders.read().await;
                for (h160_hex, amount_atoms, claim_addr, refund_addr) in &confirmed_htlc_outputs {
                    let matched_order = orders_lock.values().find(|o| {
                        o.is_matched
                            && crate::core::strip_0x_prefix(&o.hash160_hex).eq_ignore_ascii_case(h160_hex)
                    });
                    if let Some(o) = matched_order {
                        let exp_atoms = crate::core::units::tru_to_atoms(o.amount_tru).unwrap_or(u64::MAX);
                        if exp_atoms == 0 || *amount_atoms < exp_atoms {
                            continue;
                        }
                        let maker_tru = crate::relay::crypto::normalize_to_tru_address(&o.maker_tru_address);
                        let taker_tru = res_lock
                            .get(&o.order_id)
                            .map(|(_, _, _, t)| crate::relay::crypto::normalize_to_tru_address(t))
                            .unwrap_or_default();
                        let parties_match = match o.side {
                            crate::relay::protocol::RelayOrderSide::SellTru => {
                                refund_addr == &maker_tru
                                    && (taker_tru.is_empty() || claim_addr == &taker_tru)
                            }
                            crate::relay::protocol::RelayOrderSide::BuyTru => {
                                claim_addr == &maker_tru
                                    && (taker_tru.is_empty() || refund_addr == &taker_tru)
                            }
                        };
                        if parties_match {
                            verified_hashes.push(h160_hex.clone());
                        }
                    }
                }
            }
            for h160_hex in verified_hashes {
                ob.mark_onchain_confirmed(&h160_hex).await;
            }
            self.prune_overallocated_sell_orders(ob, affected_addrs).await;
        }
    }

    async fn prune_overallocated_sell_orders(
        &self,
        ob: &HotOrderbookState,
        mut affected_addrs: Vec<String>,
    ) {
        affected_addrs.sort();
        affected_addrs.dedup();
        let confirmed_hashes: std::collections::HashSet<String> = ob
            .confirmed_onchain_hashes
            .read()
            .await
            .clone();
        let active_res_ids: std::collections::HashSet<String> = ob
            .matched_reservations
            .read()
            .await
            .keys()
            .cloned()
            .collect();

        for addr in affected_addrs {
            let current_bal = self.get_spendable_balance(&addr).await;
            let active_order_ids = {
                let tru_idx = ob.tru_maker_index.read().await;
                tru_idx.get(&addr).cloned().unwrap_or_default()
            };

            let mut sell_orders = Vec::new();
            {
                let orders_lock = ob.orders.read().await;
                for order_id in active_order_ids {
                    if let Some(order) = orders_lock.get(&order_id) {
                        let clean_h = crate::core::strip_0x_prefix(&order.hash160_hex).to_lowercase();
                        if order.side == crate::relay::protocol::RelayOrderSide::SellTru
                            && !confirmed_hashes.contains(&clean_h)
                            && (!order.is_matched || active_res_ids.contains(&order_id))
                        {
                            let req_atoms = crate::core::units::tru_to_atoms(order.amount_tru)
                                .unwrap_or(0)
                                .saturating_add(HTLC_TOTAL_FEE_BUFFER_ATOMS);
                            sell_orders.push((
                                order.created_at,
                                order.order_id.clone(),
                                req_atoms,
                                !order.is_matched,
                            ));
                        }
                    }
                }
            }
            // Account for matched (!removable) reservations FIRST so newer matched exposure
            // properly reduces available balance for older unmatched resting SellTru orders.
            sell_orders.sort_by(|a, b| a.3.cmp(&b.3).then_with(|| a.0.cmp(&b.0)).then_with(|| a.1.cmp(&b.1)));

            // Include in-flight taker BuyTru TRU reservations for this same wallet address
            let mut committed_atoms: u64 = ob
                .get_taker_allocated_tru(&addr, crate::relay::state::ORDER_RESERVATION_TTL_SECS)
                .await;
            for (_, order_id, req_atoms, removable) in sell_orders {
                let new_committed = committed_atoms.saturating_add(req_atoms);
                if !removable || new_committed <= current_bal {
                    committed_atoms = new_committed;
                } else {
                    info!(
                        "[UTXO-GUARD] Maker {} mature TRU balance {} atoms insufficient for cumulative exposure {} atoms, pruning order {}",
                        addr, current_bal, new_committed, order_id
                    );
                    ob.remove_order_if_unmatched(&order_id, "TRU UTXO spent or insufficient balance")
                        .await;
                }
            }
        }
    }

    /// Applies an undo record atomically without resurrecting intra-block created+spent UTXOs.
    async fn apply_undo_record(
        &self,
        undo: super::types::BlockUndoRecord,
        orderbook: Option<&Arc<HotOrderbookState>>,
    ) {
        let blk_height = undo.height;
        let blk_hash = undo.block_hash.clone();
        let created_set: std::collections::HashSet<String> = undo.created_utxos.iter().cloned().collect();
        let mut reverted_addrs: Vec<String> = Vec::new();
        {
            let mut utxos_lock = self.utxos.write().await;
            let mut balances_lock = self.balances.write().await;
            let mut cb_lock = self.coinbase_outputs.write().await;
            for utxo_key in undo.created_utxos {
                cb_lock.remove(&utxo_key);
                if let Some((addr, atoms)) = utxos_lock.remove(&utxo_key) {
                    if let Some(bal) = balances_lock.get_mut(&addr) {
                        *bal = bal.saturating_sub(atoms);
                    }
                    reverted_addrs.push(addr);
                }
            }
            for (utxo_key, addr, atoms) in undo.spent_utxos {
                if created_set.contains(&utxo_key) {
                    continue;
                }
                utxos_lock.insert(utxo_key, (addr.clone(), atoms));
                let entry = balances_lock.entry(addr).or_insert(0);
                *entry = entry.saturating_add(atoms);
            }
            for (utxo_key, cb_addr, cb_atoms, cb_h) in undo.spent_coinbases {
                if created_set.contains(&utxo_key) {
                    continue;
                }
                cb_lock.insert(utxo_key, (cb_addr, cb_atoms, cb_h));
            }
        }
        if let Some(ob) = orderbook {
            if !reverted_addrs.is_empty() {
                self.prune_overallocated_sell_orders(ob, reverted_addrs).await;
            }
        }
        info!("[UTXO-GUARD] Successfully reverted block #{} ({}) on chain reorg", blk_height, blk_hash);
    }

    async fn rollback_tip_metadata(&self, blk_height: u64) {
        let current_tip = self.tip_height.load(std::sync::atomic::Ordering::Relaxed);
        if current_tip == blk_height && current_tip > 0 {
            self.tip_height.store(current_tip - 1, std::sync::atomic::Ordering::Relaxed);
            let prev_hash = self.undo_history.read().await.back().map(|r| r.block_hash.clone()).unwrap_or_default();
            *self.last_block_hash.write().await = prev_hash;
        }
    }

    /// Reverts the current tip block using undo_history, returning its reverted height if present.
    pub(crate) async fn revert_top_block(&self, orderbook: Option<&Arc<HotOrderbookState>>) -> Option<u64> {
        let current_tip = self.tip_height.load(std::sync::atomic::Ordering::Relaxed);
        if current_tip == 0 {
            return None;
        }
        let undo = {
            let mut undo_lock = self.undo_history.write().await;
            if undo_lock.back().map(|r| r.height) == Some(current_tip) {
                undo_lock.pop_back()?
            } else {
                return None;
            }
        };
        let reverted_h = undo.height;
        self.apply_undo_record(undo, orderbook).await;
        self.rollback_tip_metadata(reverted_h).await;
        Some(reverted_h)
    }

    /// Reverts a block from the in-memory UTXO set and balance indices during a chain reorg.
    /// Restores previously spent inputs and removes outputs created by the orphaned block.
    pub async fn revert_block(&self, blk: &BlockProto, orderbook: Option<&Arc<HotOrderbookState>>) {
        let blk_height = blk.height as u64;
        let undo_record = {
            let mut undo_lock = self.undo_history.write().await;
            undo_lock
                .iter()
                .rposition(|r| r.height == blk_height && (r.block_hash == blk.hash || r.block_hash.is_empty()))
                .and_then(|pos| undo_lock.remove(pos))
        };
        if let Some(undo) = undo_record {
            self.apply_undo_record(undo, orderbook).await;
        } else {
            let mut reverted_addrs: Vec<String> = Vec::new();
            {
                let mut utxos_lock = self.utxos.write().await;
                let mut balances_lock = self.balances.write().await;
                let mut cb_lock = self.coinbase_outputs.write().await;
                for raw_tx in &blk.transactions {
                    if let Some(parsed) = parse_serialized_tx(raw_tx) {
                        for out in parsed.outputs {
                            if out.amount_atoms > 0 {
                                let utxo_key = format!("{}:{}", parsed.txid, out.vout);
                                cb_lock.remove(&utxo_key);
                                if let Some((addr, atoms)) = utxos_lock.remove(&utxo_key) {
                                    if let Some(bal) = balances_lock.get_mut(&addr) {
                                        *bal = bal.saturating_sub(atoms);
                                    }
                                    reverted_addrs.push(addr);
                                }
                            }
                        }
                    }
                }
            }
            if let Some(ob) = orderbook {
                if !reverted_addrs.is_empty() {
                    self.prune_overallocated_sell_orders(ob, reverted_addrs).await;
                }
            }
            // Safe local unwind applied: don't destructively wipe the entire database if local state is preserved
            warn!("[UTXO-GUARD] Reverted block #{} without undo history (safe local unwind applied)", blk_height);
        }
        self.rollback_tip_metadata(blk_height).await;
    }
}

