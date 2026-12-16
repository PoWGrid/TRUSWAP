const MAX_SCRIPT_BYTES: usize = 10_000;

pub struct ParsedTx {
    pub txid: String,
    pub is_coinbase: bool,
    pub version: i32,
    pub lock_time: u32,
    pub inputs: Vec<ParsedTxIn>,
    pub outputs: Vec<ParsedTxOut>,
    pub token_metadata: Option<Vec<u8>>,
}

pub struct ParsedTxIn {
    pub prev_txid: String,
    pub prev_vout: u32,
    pub script_sig: String,
    pub pub_key: String,
    pub sequence: u32,
}

pub struct ParsedTxOut {
    pub vout: u32,
    pub amount_atoms: u64,
    pub script_pubkey: String,
}

/// Parses TRU core pipe-delimited serialized transaction format:
/// `txid|isCoinbase|vin_count|vout_count|vin0_txid|vin0_vout|vin0_scriptsig|vin0_pubkey|vin0_seq|...|vout0_amt|vout0_spk|...|TXCORE:v:lt|METADATA:<len>:<json>`
pub fn parse_serialized_tx(raw: &str) -> Option<ParsedTx> {
    // Strip length-framed `|METADATA:<byte_len>:<json>` trailer BEFORE splitting on `|`,
    // matching TRU-Core `Transaction::deserialize(..., framedMetadata09=true)` (JSON strings may contain `|`).
    let (field_data, token_metadata) = if let Some(marker_pos) = raw.find("|METADATA:") {
        let after_marker = &raw[marker_pos + 10..];
        let colon_rel = after_marker.find(':')?;
        let len_str = &after_marker[..colon_rel];
        if len_str.is_empty() || !len_str.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let declared_len: usize = len_str.parse().ok()?;
        let json_payload = &after_marker[colon_rel + 1..];
        if declared_len != json_payload.len() {
            return None;
        }
        (&raw[..marker_pos], Some(json_payload.as_bytes().to_vec()))
    } else {
        (raw, None)
    };

    let parts: Vec<&str> = field_data.split('|').collect();
    if parts.len() < 4 {
        return None;
    }

    let txid = parts[0].trim().to_lowercase();
    if txid.is_empty() || txid.len() > 128 {
        return None;
    }
    let is_coinbase = parts[1] == "1";
    let vin_count: usize = parts[2].parse().ok()?;
    let vout_count: usize = parts[3].parse().ok()?;
    let max_in = crate::core::transaction::MAX_TX_INPUTS;
    let max_out = crate::core::transaction::MAX_TX_OUTPUTS;
    if (!is_coinbase && vin_count == 0) || vin_count > max_in || vout_count == 0 || vout_count > max_out {
        return None;
    }
    let min_in_fields = vin_count.checked_mul(5)?;
    let min_out_fields = vout_count.checked_mul(2)?;
    if min_in_fields.checked_add(min_out_fields)? > parts.len().saturating_sub(4) {
        return None;
    }

    let mut cursor = 4;
    let mut inputs = Vec::with_capacity(vin_count);
    let mut sequences: Vec<Option<u32>> = Vec::with_capacity(vin_count);
    for _ in 0..vin_count {
        if cursor + 5 > parts.len() {
            return None;
        }
        let prev_txid = parts[cursor].trim().to_lowercase();
        let prev_vout: u32 = if is_coinbase { parts[cursor + 1].trim().parse().unwrap_or(0) } else { parts[cursor + 1].trim().parse().ok()? };
        let script_sig = parts[cursor + 2].trim().to_string();
        if script_sig.len() > MAX_SCRIPT_BYTES * 2 {
            return None;
        }
        let pub_key = parts[cursor + 3].trim().to_string();
        if pub_key.len() > MAX_SCRIPT_BYTES * 2 {
            return None;
        }
        let seq_opt = parts[cursor + 4].trim().parse::<u32>().ok();
        sequences.push(seq_opt);
        inputs.push(ParsedTxIn {
            prev_txid,
            prev_vout,
            script_sig,
            pub_key,
            sequence: seq_opt.unwrap_or(u32::MAX),
        });
        cursor += 5;
    }

    let mut outputs = Vec::with_capacity(vout_count);
    for vout_idx in 0..vout_count {
        if cursor + 2 > parts.len() {
            return None;
        }
        let amount_atoms: u64 = parts[cursor].trim().parse().ok()?;
        let script_pubkey = parts[cursor + 1].trim().to_lowercase();
        if script_pubkey.len() > MAX_SCRIPT_BYTES * 2 {
            return None;
        }
        outputs.push(ParsedTxOut {
            vout: vout_idx as u32,
            amount_atoms,
            script_pubkey,
        });
        cursor += 2;
    }
    if outputs.len() != vout_count {
        return None;
    }

    let (mut version, mut lock_time) = (1i32, 0u32);
    for extra in &parts[cursor..] {
        if let Some(rest) = extra.strip_prefix("TXCORE:") {
            let mut it = rest.split(':');
            version = it.next()?.trim().parse::<i32>().ok()?;
            lock_time = it.next()?.trim().parse::<u32>().ok()?;
            if it.next().is_some() {
                return None;
            }
        }
    }
    // Always verify canonical double-SHA256 txid binding regardless of TXCORE presence
    // (standard version=1, lock_time=0 transactions omit TXCORE in TRU-Core).
    if !super::tx_verify::verify_pipe_canonical_txid(
        &txid,
        is_coinbase,
        version,
        lock_time,
        &inputs,
        &sequences,
        &outputs,
    ) {
        return None;
    }

    Some(ParsedTx {
        txid,
        is_coinbase,
        version,
        lock_time,
        inputs,
        outputs,
        token_metadata,
    })
}

/// Re-exports Bitcoin/TRU VarInt parser
pub use crate::core::fee::read_var_int;

/// Parses raw binary serialized TRU transaction
pub fn parse_binary_tx(raw: &[u8]) -> Option<ParsedTx> {
    if raw.len() < 10 {
        return None;
    }
    let mut cursor = 0;
    if cursor + 4 > raw.len() {
        return None;
    }
    let _tx_version_u32 = u32::from_le_bytes(raw[cursor..cursor + 4].try_into().ok()?);
    cursor += 4;

    let (vin_count_u64, read) = read_var_int(&raw[cursor..])?;
    cursor += read;
    let vin_count = usize::try_from(vin_count_u64).ok()?;
    if vin_count == 0
        || vin_count > crate::core::transaction::MAX_TX_INPUTS
        || vin_count > raw.len().saturating_sub(cursor) / 41
    {
        return None;
    }
    let mut inputs = Vec::with_capacity(vin_count);
    for _ in 0..vin_count {
        if 36 > raw.len().saturating_sub(cursor) {
            return None;
        }
        let prev_txid = hex::encode(&raw[cursor..cursor + 32]);
        cursor += 32;
        let prev_vout = u32::from_le_bytes(raw[cursor..cursor + 4].try_into().ok()?);
        cursor += 4;
        let (script_len_u64, read) = read_var_int(&raw[cursor..])?;
        cursor += read;
        let script_len = usize::try_from(script_len_u64).ok()?;
        if script_len > MAX_SCRIPT_BYTES || script_len > raw.len().saturating_sub(cursor) {
            return None;
        }
        let script_sig = hex::encode(&raw[cursor..cursor + script_len]);
        cursor += script_len;
        if 4 > raw.len().saturating_sub(cursor) {
            return None;
        }
        let seq = u32::from_le_bytes(raw[cursor..cursor + 4].try_into().ok()?);
        cursor += 4;
        inputs.push(ParsedTxIn {
            prev_txid,
            prev_vout,
            script_sig,
            pub_key: String::new(),
            sequence: seq,
        });
    }

    let (vout_count_u64, read) = read_var_int(&raw[cursor..])?;
    cursor += read;
    let vout_count = usize::try_from(vout_count_u64).ok()?;
    if vout_count == 0
        || vout_count > crate::core::transaction::MAX_TX_OUTPUTS
        || vout_count > raw.len().saturating_sub(cursor) / 9
    {
        return None;
    }
    let mut outputs = Vec::with_capacity(vout_count);
    for vout_idx in 0..vout_count {
        if 8 > raw.len().saturating_sub(cursor) {
            return None;
        }
        let amount_atoms = u64::from_le_bytes(raw[cursor..cursor + 8].try_into().ok()?);
        cursor += 8;
        let (spk_len_u64, read) = read_var_int(&raw[cursor..])?;
        cursor += read;
        let spk_len = usize::try_from(spk_len_u64).ok()?;
        if spk_len > MAX_SCRIPT_BYTES || spk_len > raw.len().saturating_sub(cursor) {
            return None;
        }
        let script_pubkey = hex::encode(&raw[cursor..cursor + spk_len]);
        cursor += spk_len;
        outputs.push(ParsedTxOut {
            vout: vout_idx as u32,
            amount_atoms,
            script_pubkey,
        });
    }

    let tx = crate::core::transaction::RawTransaction::deserialize_binary(raw).ok()?;
    let (version, lock_time, txid) = (tx.version as i32, tx.lock_time, tx.compute_txid().to_lowercase());
    let token_metadata = tx.token_metadata;

    // Match TRU-Core tx.cpp and RawTransaction::compute_txid: coinbase has all-zero prev_txid and vout == 0 or 0xffffffff.
    let is_coinbase = inputs.len() == 1
        && inputs[0].prev_txid.chars().all(|c| c == '0')
        && (inputs[0].prev_vout == 0 || inputs[0].prev_vout == 0xffffffff);

    Some(ParsedTx {
        txid,
        is_coinbase,
        version,
        lock_time,
        inputs,
        outputs,
        token_metadata,
    })
}

/// Unified parser supporting pipe-delimited format, hex strings, and canonical binary wire transactions
pub fn parse_any_tx(raw: &[u8]) -> Option<ParsedTx> {
    if let Ok(text) = std::str::from_utf8(raw) {
        if text.contains('|') {
            return parse_serialized_tx(text);
        }
        if let Ok(bin) = hex::decode(text.trim()) {
            if let Some(parsed) = parse_binary_tx(&bin) {
                return Some(parsed);
            }
        }
    }
    parse_binary_tx(raw)
}

/// Inspects a scriptPubKey to detect if it matches an HTLC pattern.
/// Returns `Some((hash160, timelock))` if detected.
pub fn inspect_htlc_script(script_hex_or_asm: &str) -> Option<([u8; 20], u32)> {
    // Ignore OP_RETURN (0x6a) unspendable metadata case-insensitively
    let trimmed = script_hex_or_asm.trim();
    let lower = trimmed.to_lowercase();
    if lower.starts_with("6a") || lower.starts_with("op_return") {
        return None;
    }

    // 1. Text ASM script format
    if trimmed.contains("OP_CHECKLOCKTIMEVERIFY") {
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        for (i, &tok) in tokens.iter().enumerate() {
            if tok == "OP_CHECKLOCKTIMEVERIFY" && i > 0 {
                let timelock_str = tokens[i - 1];
                let timelock = if let Some(hex_part) = timelock_str.strip_prefix("0x").or_else(|| timelock_str.strip_prefix("0X")) {
                    u32::from_str_radix(hex_part, 16).unwrap_or(0)
                } else {
                    timelock_str.parse::<u32>().unwrap_or(0)
                };

                // Find hash160 token following OP_HASH160
                let mut hash160 = [0u8; 20];
                for (j, &h_tok) in tokens.iter().enumerate() {
                    if h_tok == "OP_HASH160" && j + 1 < tokens.len() {
                        let clean_hash = tokens[j + 1].strip_prefix("0x").or_else(|| tokens[j + 1].strip_prefix("0X")).unwrap_or(tokens[j + 1]);
                        if let Ok(bytes) = hex::decode(clean_hash) {
                            if bytes.len() == 20 {
                                hash160.copy_from_slice(&bytes);
                            }
                        }
                        break;
                    }
                }
                if hash160 != [0u8; 20] && timelock > 0 {
                    return Some((hash160, timelock));
                }
            }
        }
    }

    // 2. Binary Hex format: require canonical 103-byte TRU HTLC with valid secp256k1 pubkeys
    if let Ok(bytes) = hex::decode(trimmed) {
        if let Some(parsed) = crate::core::script::inspect_canonical_htlc_script(&bytes) {
            return Some((parsed.hash160, parsed.timelock));
        }
    }

    None
}

