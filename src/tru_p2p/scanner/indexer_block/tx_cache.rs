use crate::tru_p2p::scanner::tx_parser::{inspect_htlc_script, ParsedTx};
use crate::tru_p2p::scanner::types::{
    BlockUndo, CachedBlockTxSummary, CachedTruTx, CachedTruTxIn, CachedTruTxOut,
};
use crate::tru_p2p::scanner::BlockScanner;

/// Maximum number of recent transaction IDs retained per explorer address.
pub(crate) const MAX_ADDRESS_TXIDS: usize = 500;

/// Appends `txid` to `list` unless it appeared in the most recent 64 entries,
/// optionally capping the retained tail to `max_len`.
pub(crate) fn push_recent_unique_txid(
    list: &mut Vec<String>,
    txid: &str,
    max_len: Option<usize>,
) {
    if !list.iter().rev().take(64).any(|existing| existing == txid) {
        list.push(txid.to_string());
        if let Some(cap) = max_len {
            if list.len() > cap {
                let excess = list.len() - cap;
                list.drain(..excess);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn index_tx_for_cache_and_addresses(
    scanner: &BlockScanner,
    parsed: &ParsedTx,
    block_height: u32,
    block_hash: &str,
    block_time: u64,
    block_version: i32,
    target_spk: Option<&String>,
    is_cb: bool,
    is_ev: bool,
    undo: &mut BlockUndo,
) -> CachedBlockTxSummary {
    let cached_inputs: Vec<CachedTruTxIn> = parsed
        .inputs
        .iter()
        .map(|in_tx| {
            let is_in_cb = is_cb || in_tx.prev_txid.chars().all(|c| c == '0');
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

    let mut tx_has_quantum_out = false;
    let cached_outputs: Vec<CachedTruTxOut> = parsed
        .outputs
        .iter()
        .map(|out| {
            let is_htlc = inspect_htlc_script(&out.script_pubkey).is_some();
            let is_vault = target_spk.map(|s| s == &out.script_pubkey).unwrap_or(false);
            let address =
                crate::relay::utxo_guard::script_pubkey_to_tru_address(&out.script_pubkey);
            let is_quantum = address.as_ref().map(|a| a.starts_with("truq1:")).unwrap_or(false);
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
    let is_htlc_tx = cached_outputs.iter().any(|o| o.is_htlc);

    let tx_vol_atoms = if is_ev {
        0u64
    } else if is_cb {
        50_0000_0000u64
    } else {
        parsed.outputs.iter().map(|o| o.amount_atoms).sum::<u64>()
    };

    let summary = CachedBlockTxSummary {
        txid: parsed.txid.clone(),
        amount_tru: crate::core::units::atoms_to_tru(tx_vol_atoms),
        fee_tru: 0.0001,
        is_evolve: is_ev,
        is_coinbase: is_cb,
        is_quantum: is_quantum_tx,
        is_htlc: is_htlc_tx,
    };

    let tx_ver = if parsed.version != 1 { parsed.version } else { block_version };
    let cached_tx = CachedTruTx {
        txid: parsed.txid.clone(),
        version: tx_ver,
        lock_time: parsed.lock_time,
        is_coinbase: is_cb,
        is_quantum: is_quantum_tx,
        is_evolve: is_ev,
        block_height: Some(block_height),
        block_hash: Some(block_hash.to_string()),
        confirmations: 1,
        timestamp: block_time,
        inputs: cached_inputs,
        outputs: cached_outputs.clone(),
    };

    {
        let mut cache = scanner.tx_cache.write().await;
        cache.insert(parsed.txid.to_lowercase(), cached_tx);
        if cache.len() > 50_000 {
            let mut victims: Vec<(String, bool, u64)> = cache
                .iter()
                .map(|(k, v)| (k.clone(), v.block_height.is_none(), v.timestamp))
                .collect();
            // Evict oldest confirmed transactions first, preserving live unconfirmed entries
            victims.sort_by_key(|&(_, is_unconf, ts)| (is_unconf, ts));
            for (k, _, _) in victims.into_iter().take(1_000) {
                cache.remove(&k);
            }
        }
    }

    // Global Address UTXO & Balance Indexing
    for out in &cached_outputs {
        if let Some(ref addr) = out.address {
            let utxo_id = format!("{}:{}", parsed.txid, out.vout);
            let addr_str: String = addr.clone();
            {
                let mut u_lock = scanner.address_utxos.write().await;
                u_lock.insert(utxo_id.clone(), (addr_str.clone(), out.amount_atoms));
            }
            undo.address_utxos_added.push(utxo_id);
            undo.address_received_deltas
                .push((addr_str.clone(), out.amount_atoms));
            {
                let mut bal_lock = scanner.address_balances.write().await;
                let bal = bal_lock.entry(addr_str.clone()).or_insert(0);
                *bal = bal.saturating_add(out.amount_atoms);
            }
            {
                let mut rec_lock = scanner.address_total_received.write().await;
                let rec = rec_lock.entry(addr_str.clone()).or_insert(0);
                *rec = rec.saturating_add(out.amount_atoms);
            }
            {
                let mut tx_map = scanner.address_tx_map.write().await;
                let list = tx_map.entry(addr_str).or_insert_with(Vec::new);
                push_recent_unique_txid(list, &parsed.txid, Some(MAX_ADDRESS_TXIDS));
            }
        }
    }

    summary
}

#[cfg(test)]
mod tests {
    use super::{push_recent_unique_txid, MAX_ADDRESS_TXIDS};

    #[test]
    fn push_recent_unique_txid_caps_and_dedups() {
        let mut list = Vec::new();
        for i in 0..(MAX_ADDRESS_TXIDS + 50) {
            push_recent_unique_txid(&mut list, &format!("tx_{}", i), Some(MAX_ADDRESS_TXIDS));
            push_recent_unique_txid(&mut list, &format!("tx_{}", i), Some(MAX_ADDRESS_TXIDS));
        }
        assert_eq!(list.len(), MAX_ADDRESS_TXIDS);
        assert_eq!(list.first().unwrap(), "tx_50");
        assert_eq!(list.last().unwrap(), &format!("tx_{}", MAX_ADDRESS_TXIDS + 49));
    }
}
