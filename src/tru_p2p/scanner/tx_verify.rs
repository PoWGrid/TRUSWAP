use std::collections::HashMap;
use super::consensus::COINBASE_MATURITY;
use super::types::{CachedTruTx, UtxoEntry};
use crate::core::transaction::{RawTransaction, TxInput, TxOutput};
use super::tx_parser::{ParsedTxIn, ParsedTxOut};

/// Verifies canonical `RawTransaction::compute_txid()` for pipe-serialized transactions
/// (both with and without `TXCORE:`), rejecting forged/malleated inputs or outputs.
pub(super) fn verify_pipe_canonical_txid(
    txid: &str,
    is_coinbase: bool,
    version: i32,
    lock_time: u32,
    inputs: &[ParsedTxIn],
    sequences: &[Option<u32>],
    outputs: &[ParsedTxOut],
) -> bool {
    if txid.len() != 64 || !txid.bytes().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    let eff_coinbase = is_coinbase
        || (inputs.len() == 1
            && inputs[0].prev_txid.len() == 64
            && inputs[0].prev_txid.bytes().all(|b| b == b'0')
            && (inputs[0].prev_vout == 0 || inputs[0].prev_vout == u32::MAX));
    let Some(raw_in) = inputs
        .iter()
        .enumerate()
        .map(|(i, inp)| {
            let norm_prev_txid = if eff_coinbase {
                // TRU-Core Transaction::serializeBinary() always writes 32 zero bytes for coinbase inputs
                // regardless of whether pipe format carries "COINBASE" or 64 zero hex chars.
                "00".repeat(32)
            } else {
                if inp.prev_txid.len() != 64 || !inp.prev_txid.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return None;
                }
                inp.prev_txid.clone()
            };
            // TRU-Core computeTxId() clears non-coinbase scriptSigs and preserves coinbase scriptSig.
            let script_sig = if eff_coinbase {
                hex::decode(inp.script_sig.trim()).ok()?
            } else {
                vec![]
            };
            Some(TxInput {
                txid: norm_prev_txid,
                vout: inp.prev_vout,
                script_sig,
                sequence: sequences[i]?,
                pub_key: vec![],
            })
        })
        .collect::<Option<Vec<_>>>()
    else {
        return false;
    };
    let Some(raw_out) = outputs
        .iter()
        .map(|out| {
            Some(TxOutput {
                amount_atoms: out.amount_atoms,
                script_pubkey: hex::decode(out.script_pubkey.trim()).ok()?,
            })
        })
        .collect::<Option<Vec<_>>>()
    else {
        return false;
    };
    let rtx = RawTransaction {
        version: version as u32,
        inputs: raw_in,
        outputs: raw_out,
        lock_time,
        token_metadata: None,
    };
    let bin = rtx.serialize_binary();
    let h1 = crate::core::keys::sha256(&bin);
    let h2 = crate::core::keys::sha256(&h1);
    hex::encode(h2) == txid.to_lowercase()
}

/// Returns `true` unless `txid` is a coinbase younger than `COINBASE_MATURITY` blocks
/// relative to next-block spend height (`current_height + 1`).
pub(crate) fn is_coinbase_utxo_mature(
    txid: &str,
    block_height: u32,
    current_height: u32,
    tx_cache: &HashMap<String, CachedTruTx>,
    coinbase_heights: &HashMap<String, u32>,
) -> bool {
    let key = txid.to_lowercase();
    let cb_height = if let Some(h) = coinbase_heights.get(&key) {
        Some(*h)
    } else if let Some(cached) = tx_cache.get(&key) {
        if cached.is_coinbase {
            Some(cached.block_height.unwrap_or(block_height))
        } else {
            None
        }
    } else {
        None
    };
    let Some(created_h) = cb_height else {
        return true;
    };
    let next_h = current_height as u64 + 1;
    let created = created_h as u64;
    next_h > created && (next_h - created) >= COINBASE_MATURITY as u64
}

pub(crate) fn is_wots_spk(spk: &str) -> bool {
    let clean = spk.trim().to_lowercase();
    clean.starts_with("5120")
        && ((clean.len() == 138 && clean.ends_with("bb51"))
            || (clean.len() == 208 && clean.ends_with("ad51")))
}

pub(crate) fn filter_mature_vault_utxos(
    utxos: &HashMap<String, UtxoEntry>,
    spends: &HashMap<String, String>,
    eff_h: u32,
    tx_cache: &HashMap<String, CachedTruTx>,
    cb_heights: &HashMap<String, u32>,
) -> Vec<UtxoEntry> {
    utxos
        .iter()
        .filter(|(op, u)| {
            !spends.contains_key(*op)
                && !is_wots_spk(&u.script_pubkey)
                && is_coinbase_utxo_mature(&u.txid, u.block_height, eff_h, tx_cache, cb_heights)
        })
        .map(|(_, u)| u.clone())
        .collect()
}

pub(crate) fn sum_mature_vault_atoms(
    utxos: &HashMap<String, UtxoEntry>,
    spends: Option<&HashMap<String, String>>,
    eff_h: u32,
    tx_cache: &HashMap<String, CachedTruTx>,
    cb_heights: &HashMap<String, u32>,
) -> u64 {
    utxos
        .iter()
        .filter(|(op, u)| {
            spends.map(|s| !s.contains_key(*op)).unwrap_or(true)
                && !is_wots_spk(&u.script_pubkey)
                && is_coinbase_utxo_mature(&u.txid, u.block_height, eff_h, tx_cache, cb_heights)
        })
        .map(|(_, u)| u.amount_atoms)
        .sum()
}
