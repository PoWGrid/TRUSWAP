use std::time::{SystemTime, UNIX_EPOCH};
use tracing::{debug, warn};

use crate::tru_p2p::scanner::header::{
    check_tru_pow, compute_tru_block_hash, compute_tru_merkle_root_from_parsed_checked,
    parse_block_transactions_checked, parse_tru_block_header,
};
use crate::tru_p2p::scanner::tx_parser::{inspect_htlc_script, ParsedTx};
use crate::tru_p2p::scanner::types::TruBlockHeader;
use crate::tru_p2p::wire::BlockProto;

/// Pinned TRU Mainnet Genesis Block (#1) hash. Prevents forged min-difficulty chains from
/// compromised relays or eclipsed P2P peers during fresh sync or `--resync`.
pub const TRU_MAINNET_GENESIS_HASH: &str =
    "b62fba2600030d97a06916b17694bec8d97ca14c1db682b2e57b424bd6000000";

/// TRU Core v0.08.5+ consensus09 activation height for `TR09` full-block payload commitment
/// binding non-coinbase `script_sig` bytes into the coinbase transaction and PoW header.
pub const TRU_TR09_COMMITMENT_HEIGHT: u32 = 50_000;
const TR09_PREFIX: &str = "6a2454523039";

fn write_varint_bytes(out: &mut Vec<u8>, n: u64) {
    if n < 0xfd {
        out.push(n as u8);
    } else if n <= 0xffff {
        out.push(0xfd);
        out.extend_from_slice(&(n as u16).to_le_bytes());
    } else if n <= 0xffff_ffff {
        out.push(0xfe);
        out.extend_from_slice(&(n as u32).to_le_bytes());
    } else {
        out.push(0xff);
        out.extend_from_slice(&n.to_le_bytes());
    }
}

fn serialize_parsed_tx_binary_tr09(tx: &ParsedTx) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(256);
    out.extend_from_slice(&tx.version.to_le_bytes());
    write_varint_bytes(&mut out, tx.inputs.len() as u64);
    for inp in &tx.inputs {
        if tx.is_coinbase {
            out.extend_from_slice(&[0u8; 32]);
        } else {
            let prev_bytes = hex::decode(inp.prev_txid.trim()).ok()?;
            if prev_bytes.len() != 32 {
                return None;
            }
            out.extend_from_slice(&prev_bytes);
        }
        out.extend_from_slice(&inp.prev_vout.to_le_bytes());
        let sig_bytes = if inp.script_sig.trim().is_empty() {
            Vec::new()
        } else {
            hex::decode(inp.script_sig.trim()).ok()?
        };
        write_varint_bytes(&mut out, sig_bytes.len() as u64);
        out.extend_from_slice(&sig_bytes);
        out.extend_from_slice(&inp.sequence.to_le_bytes());
    }
    write_varint_bytes(&mut out, tx.outputs.len() as u64);
    for o in &tx.outputs {
        out.extend_from_slice(&o.amount_atoms.to_le_bytes());
        let spk_bytes = if o.script_pubkey.trim().is_empty() {
            Vec::new()
        } else {
            hex::decode(o.script_pubkey.trim()).ok()?
        };
        write_varint_bytes(&mut out, spk_bytes.len() as u64);
        out.extend_from_slice(&spk_bytes);
    }
    out.extend_from_slice(&tx.lock_time.to_le_bytes());
    if let Some(ref meta) = tx.token_metadata {
        out.push(1);
        write_varint_bytes(&mut out, meta.len() as u64);
        out.extend_from_slice(meta);
    } else {
        out.push(0);
    }
    Some(out)
}

fn canonicalize_json_value(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let mut out = String::from("{");
            for (idx, k) in keys.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                if let Ok(ks) = serde_json::to_string(k) {
                    out.push_str(&ks);
                }
                out.push(':');
                out.push_str(&canonicalize_json_value(&map[*k]));
            }
            out.push('}');
            out
        }
        serde_json::Value::Array(arr) => {
            let mut out = String::from("[");
            for (idx, item) in arr.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                out.push_str(&canonicalize_json_value(item));
            }
            out.push(']');
            out
        }
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

/// Verifies TRU-Core `consensus09_commitment.h` `TR09` coinbase payload commitment (`height >= 50_000`),
/// preventing malicious peers/relays from stripping `script_sig` on non-coinbase HTLC claim transactions.
pub(crate) fn verify_tr09_block_commitment(blk: &BlockProto, parsed_txs: &[ParsedTx]) -> bool {
    if blk.height < TRU_TR09_COMMITMENT_HEIGHT {
        return true;
    }
    let Some(cb) = parsed_txs.first() else {
        return false;
    };
    if !cb.is_coinbase || cb.token_metadata.is_some() {
        return false;
    }

    let mut data = Vec::with_capacity(1024);
    data.extend_from_slice(b"TRU-BLOCK-PAYLOAD-V1|21e8|");
    data.extend_from_slice(&blk.height.to_le_bytes());
    data.extend_from_slice(&((parsed_txs.len() - 1) as u64).to_le_bytes());

    let put_field = |buf: &mut Vec<u8>, bytes: &[u8]| {
        buf.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
        buf.extend_from_slice(bytes);
    };

    let mut expected_meta = std::collections::BTreeMap::<String, String>::new();
    for tx in &parsed_txs[1..] {
        let Some(raw_bin) = serialize_parsed_tx_binary_tr09(tx) else {
            return false;
        };
        put_field(&mut data, &raw_bin);
        data.push(u8::from(tx.is_coinbase));
        put_field(&mut data, tx.txid.as_bytes());
        put_field(&mut data, &[]); // non-wire sender cleared in consensus09
        for inp in &tx.inputs {
            let pub_bytes = if inp.pub_key.trim().is_empty() {
                Vec::new()
            } else {
                match hex::decode(inp.pub_key.trim()) {
                    Ok(b) => b,
                    Err(_) => return false,
                }
            };
            put_field(&mut data, &pub_bytes);
            put_field(&mut data, &[]); // non-wire scriptPubKey cleared in consensus09
        }
        if let Some(ref meta_bytes) = tx.token_metadata {
            let Ok(serde_json::Value::Object(map)) = serde_json::from_slice::<serde_json::Value>(meta_bytes) else {
                return false;
            };
            for (k, v) in map {
                if !k.eq_ignore_ascii_case(&tx.txid) || !v.is_object() {
                    return false;
                }
                expected_meta.insert(k, canonicalize_json_value(&v));
            }
        }
    }

    let mut block_meta = std::collections::BTreeMap::<String, String>::new();
    if !blk.token_metadata.trim().is_empty() {
        let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(blk.token_metadata.trim()) else {
            return false;
        };
        for (k, v) in map {
            block_meta.insert(k, canonicalize_json_value(&v));
        }
    }
    if block_meta != expected_meta {
        return false;
    }

    data.extend_from_slice(&(block_meta.len() as u64).to_le_bytes());
    for (k, v) in &block_meta {
        put_field(&mut data, k.as_bytes());
        put_field(&mut data, v.as_bytes());
    }

    let first = crate::core::keys::sha256(&data);
    let digest = hex::encode(crate::core::keys::sha256(&first));
    let wanted = format!("{}{}", TR09_PREFIX, digest);

    let mut found = 0usize;
    for o in &cb.outputs {
        let spk = o.script_pubkey.trim().to_ascii_lowercase();
        if spk.starts_with(TR09_PREFIX) {
            if o.amount_atoms != 0 || spk != wanted {
                return false;
            }
            found += 1;
        }
    }
    found == 1
}

pub(crate) struct PreparedOutputMeta {
    pub address: Option<String>,
    pub htlc: Option<([u8; 20], u32)>,
}

pub(crate) struct PreparedTx {
    pub parsed: ParsedTx,
    pub is_cb: bool,
    pub is_ev: bool,
    pub total_out_atoms: u64,
    pub out_meta: Vec<PreparedOutputMeta>,
}

pub(crate) struct PreparedBlock {
    pub hdr: TruBlockHeader,
    pub txs: Vec<PreparedTx>,
}

fn empty_header() -> TruBlockHeader {
    TruBlockHeader {
        version: 1,
        prev_hash: String::new(),
        merkle_root: String::new(),
        timestamp: 0,
        bits: 0,
        nonce: 0,
    }
}

fn current_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub(crate) fn precompute_tx_metadata(parsed: ParsedTx) -> PreparedTx {
    let is_cb = parsed.is_coinbase
        || parsed
            .inputs
            .iter()
            .any(|in_tx| in_tx.prev_txid.chars().all(|c| c == '0'));
    let is_ev = parsed.outputs.iter().any(|o| {
        let spk = o.script_pubkey.to_lowercase();
        spk.starts_with("6a")
            && (spk.contains("5452555f45564f4c5645")
                || spk.contains("5452555f544f4b454e5f45564f4c5645"))
    });
    let mut total_out_atoms = 0u64;
    let mut out_meta = Vec::with_capacity(parsed.outputs.len());
    for out in &parsed.outputs {
        if !is_ev {
            total_out_atoms = total_out_atoms.saturating_add(out.amount_atoms);
        }
        let htlc = inspect_htlc_script(&out.script_pubkey);
        let address = if htlc.is_some()
            || out.script_pubkey.starts_with("6a")
            || out.script_pubkey.starts_with("6A")
        {
            None
        } else {
            crate::relay::utxo_guard::script_pubkey_to_tru_address(&out.script_pubkey)
        };
        out_meta.push(PreparedOutputMeta { address, htlc });
    }
    PreparedTx {
        parsed,
        is_cb,
        is_ev,
        total_out_atoms,
        out_meta,
    }
}

/// Validates block header, hash, PoW, timestamp, and Merkle root (parsing TXs once).
fn validate_block_stateless_core(
    blk: &BlockProto,
    expected_height_opt: Option<u64>,
    now_sec: u64,
) -> (bool, TruBlockHeader, Option<Vec<ParsedTx>>) {
    let hdr = match parse_tru_block_header(&blk.header) {
        Some(h) => h,
        None => {
            warn!(
                "[TRU-CHAIN-INTEGRITY] Block #{} header parsing failed! Data: {}",
                expected_height_opt.unwrap_or(blk.height as u64),
                blk.header
            );
            return (false, empty_header(), None);
        }
    };

    let height_label = expected_height_opt.unwrap_or(blk.height as u64);
    let height_ok = match expected_height_opt {
        Some(eh) => blk.height as u64 == eh,
        None => blk.height > 0,
    };
    if !height_ok || blk.transactions.is_empty() || blk.transactions.len() > 20_000 {
        warn!(
            "[TRU-CHAIN-INTEGRITY] Block #{} failed height/tx check (wire height={}, txs={})",
            height_label,
            blk.height,
            blk.transactions.len()
        );
        return (false, hdr, None);
    }

    match compute_tru_block_hash(&hdr) {
        Some(computed_hash) if computed_hash == blk.hash => {}
        computed_opt => {
            warn!(
                "[TRU-CHAIN-INTEGRITY] Block #{} hash mismatch! Computed: {:?}, Wire: {}",
                height_label, computed_opt, blk.hash
            );
            return (false, hdr, None);
        }
    }

    let parsed_txs = match parse_block_transactions_checked(&blk.transactions) {
        Some(txs) => txs,
        None => {
            warn!(
                "[TRU-CHAIN-INTEGRITY] Block #{} contains invalid or duplicate transactions!",
                height_label
            );
            return (false, hdr, None);
        }
    };

    for (tx_idx, tx) in parsed_txs.iter().enumerate() {
        let tx_is_cb = tx.is_coinbase || tx.inputs.iter().any(|i| i.prev_txid.chars().all(|c| c == '0'));
        if tx_idx > 0 && tx_is_cb {
            warn!(
                "[TRU-CHAIN-INTEGRITY] Block #{} contains non-zero-index coinbase tx {}",
                height_label, tx.txid
            );
            return (false, hdr, None);
        }
        let mut out_sum = 0u64;
        for out in &tx.outputs {
            let Some(next) = out_sum.checked_add(out.amount_atoms) else {
                warn!(
                    "[TRU-CHAIN-INTEGRITY] Block #{} tx {} overflows u64 outputs!",
                    height_label, tx.txid
                );
                return (false, hdr, None);
            };
            out_sum = next;
        }
    }

    match compute_tru_merkle_root_from_parsed_checked(&parsed_txs) {
        Some(computed_merkle) if computed_merkle == hdr.merkle_root => {}
        computed_opt => {
            warn!(
                "[TRU-CHAIN-INTEGRITY] Block #{} Merkle root invalid/mismatch! Computed: {:?}, Header: {}",
                height_label, computed_opt, hdr.merkle_root
            );
            return (false, hdr, None);
        }
    }

    if !check_tru_pow(&blk.hash, hdr.bits) {
        warn!(
            "[TRU-CHAIN-INTEGRITY] Block #{} failed Proof-of-Work threshold! Hash: {}, Bits: 0x{:08x}",
            height_label, blk.hash, hdr.bits
        );
        return (false, hdr, None);
    }

    if now_sec > 0 && u64::from(hdr.timestamp) > now_sec + 7200 {
        warn!(
            "[TRU-CHAIN-INTEGRITY] Block #{} timestamp {} exceeds future drift limit (now={})",
            height_label, hdr.timestamp, now_sec
        );
        return (false, hdr, None);
    } else if hdr.timestamp == 0 {
        warn!(
            "[TRU-CHAIN-INTEGRITY] Block #{} has invalid zero timestamp",
            height_label
        );
        return (false, hdr, None);
    }

    if blk.height == 1
        && (!blk.hash.eq_ignore_ascii_case(TRU_MAINNET_GENESIS_HASH)
            || hdr.prev_hash != "00".repeat(32))
    {
        warn!(
            "[TRU-CHAIN-INTEGRITY] Genesis block #1 rejected: hash={} (expected {}), prevHash={}",
            blk.hash, TRU_MAINNET_GENESIS_HASH, hdr.prev_hash
        );
        return (false, hdr, None);
    }

    if !verify_tr09_block_commitment(blk, &parsed_txs) {
        warn!(
            "[TRU-CHAIN-INTEGRITY] Block #{} failed TR09 coinbase payload commitment check (possible script_sig tampering)!",
            height_label
        );
        return (false, hdr, None);
    }

    (true, hdr, Some(parsed_txs))
}

/// Validates and pre-decodes a slice of blocks in parallel across available CPU cores.
/// Sequentially dependent checks (`height`, `prev_hash`, `nBits`) still run in order afterward.
pub(crate) fn verify_and_prepare_batch_parallel(
    blocks: &[BlockProto],
) -> Vec<Option<PreparedBlock>> {
    let now_sec = current_unix_secs();
    let prepare_one = |blk: &BlockProto| -> Option<PreparedBlock> {
        let (ok, hdr, parsed_opt) = validate_block_stateless_core(blk, None, now_sec);
        if !ok {
            return None;
        }
        let parsed_txs = parsed_opt?;
        let txs = parsed_txs.into_iter().map(precompute_tx_metadata).collect();
        Some(PreparedBlock { hdr, txs })
    };

    if blocks.len() < 16 {
        return blocks.iter().map(prepare_one).collect();
    }

    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(2, 8)
        .min(blocks.len());
    let chunk_size = blocks.len().div_ceil(workers);
    let mut chunk_results: Vec<Vec<Option<PreparedBlock>>> = Vec::new();
    std::thread::scope(|s| {
        let handles: Vec<_> = blocks
            .chunks(chunk_size)
            .map(|chunk| {
                s.spawn(move || chunk.iter().map(prepare_one).collect::<Vec<_>>())
            })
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

/// Validates block cryptography and continuity during historical batch sync.
pub(crate) fn validate_batch_block(
    current_blk: &BlockProto,
    next_verify_height: u64,
    last_hash: &str,
) -> (bool, bool, TruBlockHeader) {
    let now_sec = current_unix_secs();
    let (mut valid, hdr, _) =
        validate_block_stateless_core(current_blk, Some(next_verify_height), now_sec);
    let mut prev_hash_broken = false;

    // Checked ONLY after block hash, Merkle root, and PoW verify so invalid/zero-PoW peer blocks cannot force rollbacks.
    if valid {
        if next_verify_height > 1 {
            if !last_hash.is_empty() && hdr.prev_hash != last_hash {
                warn!(
                    "[TRU-CHAIN-INTEGRITY] Block #{} prevHash link broken! Block prevHash: {}, Chain tip: {}",
                    next_verify_height, hdr.prev_hash, last_hash
                );
                valid = false;
                prev_hash_broken = true;
            }
        } else {
            debug!(
                "[TRU-CHAIN-INTEGRITY] Genesis block #1 accepted: {}",
                current_blk.hash
            );
        }
    }

    (valid, prev_hash_broken, hdr)
}

/// Validates real-time block wire payload: header, hash, PoW, and Merkle root.
pub fn validate_realtime_block(blk: &BlockProto) -> (bool, Option<TruBlockHeader>) {
    let (valid, hdr, parsed_opt) = validate_block_stateless_core(blk, None, current_unix_secs());
    let hdr_opt = parsed_opt.map(|_| hdr);
    (valid, hdr_opt)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_validate_batch_and_realtime_block_reject_bad_height_or_empty_txs() {
        let mut genesis = BlockProto {
            hash: "b62fba2600030d97a06916b17694bec8d97ca14c1db682b2e57b424bd6000000".to_string(),
            header: "1|0000000000000000000000000000000000000000000000000000000000000000|daca4ceae9b5f0ee1bd30eaa93522666bcf37560b6a7310657eb1f7cac7ec139|1745982427|503382015|46045855".to_string(),
            transactions: vec!["daca4ceae9b5f0ee1bd30eaa93522666bcf37560b6a7310657eb1f7cac7ec139|1|1|1|0000000000000000000000000000000000000000000000000000000000000000|0|47454e455349533a313734353938323432373a30||4294967295|5000000000|76a9142004155a5d7120f6d3c792a9c881544f86ae4a7c88ac".to_string()],
            chain_work: 1,
            height: 1,
            token_metadata: String::new(),
        };
        assert!(validate_batch_block(&genesis, 1, "").0);
        assert!(validate_realtime_block(&genesis).0);

        // Height mismatch in batch sync must fail closed
        assert!(!validate_batch_block(&genesis, 2, "").0);

        // Zero height in realtime block must fail closed
        genesis.height = 0;
        assert!(!validate_realtime_block(&genesis).0);

        // Empty transactions must fail closed
        genesis.height = 1;
        genesis.transactions.clear();
        assert!(!validate_batch_block(&genesis, 1, "").0);
        assert!(!validate_realtime_block(&genesis).0);
    }

    #[test]
    fn test_validate_batch_block_no_rollback_on_zero_pow_fork() {
        let fake_prev = "11".repeat(32);
        let merkle = "daca4ceae9b5f0ee1bd30eaa93522666bcf37560b6a7310657eb1f7cac7ec139";
        let header_str = format!("1|{}|{}|1745982428|503382015|1", fake_prev, merkle);
        let hdr = parse_tru_block_header(&header_str).expect("valid header");
        let computed_hash = compute_tru_block_hash(&hdr).expect("computed hash");
        assert!(!check_tru_pow(&computed_hash, hdr.bits));

        let blk = BlockProto {
            hash: computed_hash,
            header: header_str,
            transactions: vec!["daca4ceae9b5f0ee1bd30eaa93522666bcf37560b6a7310657eb1f7cac7ec139|1|1|1|0000000000000000000000000000000000000000000000000000000000000000|0|47454e455349533a313734353938323432373a30||4294967295|5000000000|76a9142004155a5d7120f6d3c792a9c881544f86ae4a7c88ac".to_string()],
            chain_work: 2,
            height: 2,
            token_metadata: String::new(),
        };
        let tip_hash = "b62fba2600030d97a06916b17694bec8d97ca14c1db682b2e57b424bd6000000";
        let (valid, prev_hash_broken, _) = validate_batch_block(&blk, 2, tip_hash);
        assert!(!valid);
        assert!(!prev_hash_broken, "Zero-PoW block with wrong prev_hash must never trigger chain rollback");
    }
}

