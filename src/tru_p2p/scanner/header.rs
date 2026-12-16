use sha2::{Digest, Sha256};
use super::types::TruBlockHeader;

pub fn parse_tru_block_header(raw: &str) -> Option<TruBlockHeader> {
    let parts: Vec<&str> = raw.split('|').collect();
    if parts.len() < 5 {
        return None;
    }
    let version = parts[0].parse::<i32>().ok()?;
    let prev_hash = parts[1].to_string();
    let merkle_root = parts[2].to_string();
    let timestamp = parts[3].parse::<u32>().ok()?;
    let bits = parts[4].parse::<u32>().ok()?;
    let nonce = if parts.len() >= 6 {
        parts[5].parse::<u64>().unwrap_or(0)
    } else {
        0
    };
    Some(TruBlockHeader {
        version,
        prev_hash,
        merkle_root,
        timestamp,
        bits,
        nonce,
    })
}

fn hex_to_le32(hex_str: &str) -> Option<[u8; 32]> {
    if hex_str.len() != 64 {
        return None;
    }
    let decoded = hex::decode(hex_str).ok()?;
    if decoded.len() != 32 {
        return None;
    }
    let mut out = [0u8; 32];
    for i in 0..32 {
        out[i] = decoded[31 - i];
    }
    Some(out)
}

pub fn build_block_header_80(hdr: &TruBlockHeader) -> Option<[u8; 80]> {
    let mut buf = [0u8; 80];
    buf[0..4].copy_from_slice(&hdr.version.to_le_bytes());
    let prev_bytes = hex_to_le32(&hdr.prev_hash)?;
    buf[4..36].copy_from_slice(&prev_bytes);
    let merkle_bytes = hex_to_le32(&hdr.merkle_root)?;
    buf[36..68].copy_from_slice(&merkle_bytes);
    buf[68..72].copy_from_slice(&hdr.timestamp.to_le_bytes());
    buf[72..76].copy_from_slice(&hdr.bits.to_le_bytes());
    buf[76..80].copy_from_slice(&(hdr.nonce as u32).to_le_bytes());
    Some(buf)
}

pub fn compute_tru_block_hash(hdr: &TruBlockHeader) -> Option<String> {
    let buf = build_block_header_80(hdr)?;
    let h1 = Sha256::digest(buf);
    let mut h2: [u8; 32] = Sha256::digest(h1).into();
    let last32 = ((h2[28] as u32) << 24)
        | ((h2[29] as u32) << 16)
        | ((h2[30] as u32) << 8)
        | (h2[31] as u32);
    let injected = last32.wrapping_add(0x21E8);
    h2[28] = ((injected >> 24) & 0xff) as u8;
    h2[29] = ((injected >> 16) & 0xff) as u8;
    h2[30] = ((injected >> 8) & 0xff) as u8;
    h2[31] = (injected & 0xff) as u8;

    Some(hex::encode(h2))
}

pub fn bits_to_target_array_le(bits: u32) -> [u8; 32] {
    let mut out = [0u8; 32];
    let exponent = (bits >> 24) as usize;
    let mantissa = bits & 0x007f_ffff;

    // Fail closed on invalid compact nBits: zero, negative sign bit, or out-of-range exponent
    if (bits & 0x0080_0000) != 0 || mantissa == 0 || exponent == 0 || exponent > 32 {
        return [0u8; 32];
    }
    if exponent < 3 {
        let shifted = mantissa >> (8 * (3 - exponent));
        out[0] = (shifted & 0xff) as u8;
        if exponent == 2 {
            out[1] = ((shifted >> 8) & 0xff) as u8;
        }
        return out;
    }
    let start = exponent - 3;
    out[start] = (mantissa & 0xff) as u8;
    if start + 1 < 32 {
        out[start + 1] = ((mantissa >> 8) & 0xff) as u8;
    }
    if start + 2 < 32 {
        out[start + 2] = ((mantissa >> 16) & 0xff) as u8;
    }
    out
}

pub fn check_tru_pow(hash_hex: &str, bits: u32) -> bool {
    let Some(target_u256) = super::consensus::compact_to_target256_strict(bits) else {
        return false;
    };
    let mut raw_hash = [0u8; 32];
    if hex::decode_to_slice(hash_hex, &mut raw_hash).is_err() {
        return false;
    }
    let target = target_u256.to_le_bytes();
    for i in (0..32).rev() {
        if raw_hash[i] < target[i] {
            return true;
        }
        if raw_hash[i] > target[i] {
            return false;
        }
    }
    true
}

fn extract_merkle_leaf(raw: &str) -> String {
    if let Some(pos) = raw.find('|') {
        raw[..pos].to_string()
    } else if let Some(parsed) = super::tx_parser::parse_any_tx(raw.as_bytes()) {
        parsed.txid
    } else {
        raw.to_string()
    }
}

fn hash_merkle_pair(left: &str, right: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(left.as_bytes());
    hasher.update(right.as_bytes());
    let h1 = hasher.finalize();
    let h2 = Sha256::digest(h1);
    hex::encode(h2)
}

fn reduce_merkle_layer(mut layer: Vec<String>, reject_dup_siblings: bool) -> Option<String> {
    if layer.is_empty() {
        return None;
    }
    while layer.len() > 1 {
        if reject_dup_siblings {
            // CVE-2012-2459: reject duplicate adjacent siblings existing prior to odd duplication
            for chunk in layer.as_chunks::<2>().0 {
                if chunk[0].eq_ignore_ascii_case(&chunk[1]) {
                    return None;
                }
            }
        }
        if !layer.len().is_multiple_of(2) {
            let last = layer.last()?.clone();
            layer.push(last);
        }
        let mut new_layer = Vec::with_capacity(layer.len() / 2);
        for chunk in layer.chunks(2) {
            new_layer.push(hash_merkle_pair(&chunk[0], &chunk[1]));
        }
        layer = new_layer;
    }
    layer.into_iter().next()
}

/// Parses all raw transactions in a block and rejects empty lists, malformed
/// transactions, or duplicate TXIDs (returning the parsed vector for reuse).
pub fn parse_block_transactions_checked(
    tx_raws: &[String],
) -> Option<Vec<super::tx_parser::ParsedTx>> {
    if tx_raws.is_empty() {
        return None;
    }
    let mut parsed_txs = Vec::with_capacity(tx_raws.len());
    let mut seen = std::collections::HashSet::with_capacity(tx_raws.len());
    for raw in tx_raws {
        let parsed = super::tx_parser::parse_any_tx(raw.as_bytes())?;
        if !seen.insert(parsed.txid.to_lowercase()) {
            return None;
        }
        parsed_txs.push(parsed);
    }
    Some(parsed_txs)
}

/// Computes TRU Merkle root from already-parsed transactions while rejecting
/// empty lists and CVE-2012-2459 sibling collisions.
pub fn compute_tru_merkle_root_from_parsed_checked(
    parsed_txs: &[super::tx_parser::ParsedTx],
) -> Option<String> {
    if parsed_txs.is_empty() {
        return None;
    }
    let layer: Vec<String> = parsed_txs.iter().map(|t| t.txid.clone()).collect();
    reduce_merkle_layer(layer, true)
}

/// Computes TRU Merkle root while rejecting duplicate TXIDs and CVE-2012-2459 sibling collisions.
pub fn compute_tru_merkle_root_checked(tx_raws: &[String]) -> Option<String> {
    let parsed_txs = parse_block_transactions_checked(tx_raws)?;
    compute_tru_merkle_root_from_parsed_checked(&parsed_txs)
}

pub fn compute_tru_merkle_root(tx_raws: &[String]) -> String {
    if tx_raws.is_empty() {
        let h1 = Sha256::digest(b"");
        let h2 = Sha256::digest(h1);
        return hex::encode(h2);
    }
    let layer: Vec<String> = tx_raws.iter().map(|r| extract_merkle_leaf(r)).collect();
    reduce_merkle_layer(layer, false).unwrap_or_default()
}

