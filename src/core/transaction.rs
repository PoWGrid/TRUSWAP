use crate::core::fee::{read_var_int, write_var_int};
use crate::core::keys::sha256;

pub const MAX_TX_INPUTS: usize = 1000;
pub const MAX_TX_OUTPUTS: usize = 1000;

#[derive(Clone, Debug, Default)]
pub struct TxInput {
    pub txid: String, // 64 hex chars
    pub vout: u32,
    pub script_sig: Vec<u8>,
    pub sequence: u32,
    pub pub_key: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct TxOutput {
    pub amount_atoms: u64,
    pub script_pubkey: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct RawTransaction {
    pub version: u32,
    pub inputs: Vec<TxInput>,
    pub outputs: Vec<TxOutput>,
    pub lock_time: u32,
    pub token_metadata: Option<Vec<u8>>,
}

impl Default for RawTransaction {
    fn default() -> Self {
        Self::new()
    }
}

impl RawTransaction {
    pub fn new() -> Self {
        Self {
            version: 1,
            inputs: Vec::new(),
            outputs: Vec::new(),
            lock_time: 0,
            token_metadata: None,
        }
    }

    /// Serializes binary according to TRU wire format
    pub fn serialize_binary(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&self.version.to_le_bytes());
        write_var_int(&mut out, self.inputs.len() as u64);
        for input in &self.inputs {
            let mut txid_buf = [0u8; 32];
            let clean_txid = crate::core::strip_0x_prefix(&input.txid);
            if let Ok(decoded) = hex::decode(clean_txid) {
                if decoded.len() == 32 {
                    txid_buf.copy_from_slice(&decoded);
                }
            }
            out.extend_from_slice(&txid_buf);
            out.extend_from_slice(&input.vout.to_le_bytes());
            write_var_int(&mut out, input.script_sig.len() as u64);
            out.extend_from_slice(&input.script_sig);
            out.extend_from_slice(&input.sequence.to_le_bytes());
        }
        write_var_int(&mut out, self.outputs.len() as u64);
        for output in &self.outputs {
            out.extend_from_slice(&output.amount_atoms.to_le_bytes());
            write_var_int(&mut out, output.script_pubkey.len() as u64);
            out.extend_from_slice(&output.script_pubkey);
        }
        out.extend_from_slice(&self.lock_time.to_le_bytes());
        if let Some(ref meta) = self.token_metadata {
            // metadata flag: 1 = token metadata payload attached
            out.push(1);
            write_var_int(&mut out, meta.len() as u64);
            out.extend_from_slice(meta);
        } else {
            // metadata flag: 0 = no metadata
            out.push(0);
        }
        out
    }

    /// Computes canonical transaction ID matching TRU-Core: clears non-coinbase scriptSigs
    /// and excludes token_metadata while preserving coinbase scriptSig.
    pub fn compute_txid(&self) -> String {
        let is_coinbase = self.inputs.len() == 1
            && self.inputs[0].txid.trim().len() == 64
            && self.inputs[0].txid.trim().bytes().all(|b| b == b'0')
            && (self.inputs[0].vout == u32::MAX || self.inputs[0].vout == 0);
        let mut stripped = self.clone();
        stripped.token_metadata = None;
        if !is_coinbase {
            for inp in &mut stripped.inputs {
                inp.script_sig.clear();
            }
        }
        let bin = stripped.serialize_binary();
        let h1 = sha256(&bin);
        let h2 = sha256(&h1);
        hex::encode(h2)
    }

    /// Converts transaction to canonical TRU pipe-delimited text format required by C++ nodes on P2P wire:
    /// `txid|isCoinbase|vin_count|vout_count|in0_txid|in0_vout|in0_scriptSigHex|in0_pubKeyHex|in0_seq|...|out0_amt|out0_spk|...[|TXCORE:version:locktime]`
    pub fn to_pipe_string(&self, txid: &str) -> String {
        let is_coinbase = self.inputs.len() == 1
            && self.inputs[0].txid.trim().len() == 64
            && self.inputs[0].txid.trim().bytes().all(|b| b == b'0')
            && (self.inputs[0].vout == u32::MAX || self.inputs[0].vout == 0);
        let mut parts = vec![
            txid.to_string(),
            if is_coinbase { "1" } else { "0" }.to_string(),
            self.inputs.len().to_string(),
            self.outputs.len().to_string(),
        ];
        for inp in &self.inputs {
            parts.push(inp.txid.clone());
            parts.push(inp.vout.to_string());
            parts.push(hex::encode(&inp.script_sig));
            parts.push(hex::encode(&inp.pub_key));
            parts.push(inp.sequence.to_string());
        }
        for out in &self.outputs {
            parts.push(out.amount_atoms.to_string());
            parts.push(hex::encode(&out.script_pubkey));
        }
        if self.version != 1 || self.lock_time != 0 {
            parts.push(format!("TXCORE:{}:{}", self.version, self.lock_time));
        }
        parts.join("|")
    }

    /// Deserializes a raw binary wire transaction into a RawTransaction
    pub fn deserialize_binary(bytes: &[u8]) -> Result<Self, String> {
        let mut cursor = 0;
        if bytes.len() < 4 {
            return Err("Payload too short for version".to_string());
        }
        let mut v_bytes = [0u8; 4];
        v_bytes.copy_from_slice(&bytes[cursor..cursor + 4]);
        let version = u32::from_le_bytes(v_bytes);
        cursor += 4;

        let (vin_count_u64, read) = read_var_int(&bytes[cursor..]).ok_or("Failed to read vin_count")?;
        cursor += read;
        let vin_count = usize::try_from(vin_count_u64).map_err(|_| "vin_count overflow".to_string())?;
        if vin_count == 0 || vin_count > MAX_TX_INPUTS {
            return Err(format!("Transaction inputs ({}) must be between 1 and {}", vin_count, MAX_TX_INPUTS));
        }
        let remaining_for_inputs = bytes.len().saturating_sub(cursor);
        if vin_count > remaining_for_inputs / 41 {
            return Err(format!("Transaction claims {} inputs, but remaining payload only {} bytes (min 41 bytes per input)", vin_count, remaining_for_inputs));
        }
        let mut inputs = Vec::with_capacity(vin_count);
        for _ in 0..vin_count {
            if cursor + 36 > bytes.len() {
                return Err("Truncated input header".to_string());
            }
            let txid = hex::encode(&bytes[cursor..cursor + 32]);
            cursor += 32;
            let mut vout_bytes = [0u8; 4];
            vout_bytes.copy_from_slice(&bytes[cursor..cursor + 4]);
            let vout = u32::from_le_bytes(vout_bytes);
            cursor += 4;
            let (sig_len_u64, read) = read_var_int(&bytes[cursor..]).ok_or("Failed to read script_sig length")?;
            cursor += read;
            let sig_len = usize::try_from(sig_len_u64).map_err(|_| "script_sig length overflow".to_string())?;
            if sig_len > bytes.len().saturating_sub(cursor) {
                return Err("Truncated script_sig".to_string());
            }
            let script_sig = bytes[cursor..cursor + sig_len].to_vec();
            cursor += sig_len;

            if cursor + 4 > bytes.len() {
                return Err("Truncated sequence".to_string());
            }
            let mut seq_bytes = [0u8; 4];
            seq_bytes.copy_from_slice(&bytes[cursor..cursor + 4]);
            let sequence = u32::from_le_bytes(seq_bytes);
            cursor += 4;

            // Extract pub_key from script_sig if standard P2PKH (<sig_len> <sig> 0x21 <33_byte_pubkey>)
            let mut pub_key = Vec::new();
            if script_sig.len() >= 35 && script_sig[script_sig.len() - 34] == 33 {
                pub_key = script_sig[script_sig.len() - 33..].to_vec();
            }

            inputs.push(TxInput {
                txid,
                vout,
                script_sig,
                sequence,
                pub_key,
            });
        }

        let (vout_count_u64, read) = read_var_int(&bytes[cursor..]).ok_or("Failed to read vout_count")?;
        cursor += read;
        let vout_count = usize::try_from(vout_count_u64).map_err(|_| "vout_count overflow".to_string())?;
        if vout_count == 0 || vout_count > MAX_TX_OUTPUTS {
            return Err(format!("Transaction outputs ({}) must be between 1 and {}", vout_count, MAX_TX_OUTPUTS));
        }
        let remaining_for_outputs = bytes.len().saturating_sub(cursor);
        if vout_count > remaining_for_outputs / 9 {
            return Err(format!("Transaction claims {} outputs, but remaining payload only {} bytes (min 9 bytes per output)", vout_count, remaining_for_outputs));
        }
        let mut outputs = Vec::with_capacity(vout_count);
        for _ in 0..vout_count {
            if cursor + 8 > bytes.len() {
                return Err("Truncated output amount".to_string());
            }
            let mut amt_bytes = [0u8; 8];
            amt_bytes.copy_from_slice(&bytes[cursor..cursor + 8]);
            let amount_atoms = u64::from_le_bytes(amt_bytes);
            cursor += 8;
            let (spk_len_u64, read) = read_var_int(&bytes[cursor..]).ok_or("Failed to read script_pubkey length")?;
            cursor += read;
            let spk_len = usize::try_from(spk_len_u64).map_err(|_| "script_pubkey length overflow".to_string())?;
            if spk_len > bytes.len().saturating_sub(cursor) {
                return Err("Truncated script_pubkey".to_string());
            }
            let script_pubkey = bytes[cursor..cursor + spk_len].to_vec();
            cursor += spk_len;

            outputs.push(TxOutput {
                amount_atoms,
                script_pubkey,
            });
        }

        if cursor + 4 > bytes.len() {
            return Err("Truncated lock_time".to_string());
        }
        let mut lt_bytes = [0u8; 4];
        lt_bytes.copy_from_slice(&bytes[cursor..cursor + 4]);
        let lock_time = u32::from_le_bytes(lt_bytes);
        cursor += 4;

        // Parse optional token metadata if present (matches TRU Core serializeBinary / deserializeBinary)
        let mut token_metadata = None;
        if cursor < bytes.len() {
            let has_metadata = bytes[cursor];
            cursor += 1;
            if has_metadata == 1 {
                let (meta_len_u64, read) = read_var_int(&bytes[cursor..])
                    .ok_or_else(|| "Failed to read token metadata length".to_string())?;
                cursor += read;
                let meta_len = usize::try_from(meta_len_u64)
                    .map_err(|_| "token metadata length overflow".to_string())?;
                if meta_len > bytes.len().saturating_sub(cursor) {
                    return Err("Truncated token metadata".to_string());
                }
                token_metadata = Some(bytes[cursor..cursor + meta_len].to_vec());
                cursor += meta_len;
            } else if has_metadata != 0 {
                return Err(format!("Invalid transaction metadata flag: expected 0 or 1, got {}", has_metadata));
            }
        }

        if cursor != bytes.len() {
            return Err(format!(
                "Trailing unexpected payload: {} unconsumed bytes",
                bytes.len() - cursor
            ));
        }

        Ok(RawTransaction {
            version,
            inputs,
            outputs,
            lock_time,
            token_metadata,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_deserialize_binary_rejects_varint_overflow() {
        // version=1, vin_count=1, txid(32), vout(4), sig_len=0xffffffffffffffff (overflow wrap trap)
        let mut bad_sig = vec![1, 0, 0, 0, 1];
        bad_sig.extend_from_slice(&[0x11; 32]);
        bad_sig.extend_from_slice(&[0; 4]);
        bad_sig.push(0xff);
        bad_sig.extend_from_slice(&u64::MAX.to_le_bytes());
        assert!(RawTransaction::deserialize_binary(&bad_sig).is_err());

        // Valid 1 input (empty sig), vout_count=1, amount=100, spk_len=0xffffffffffffffff
        let mut bad_spk = vec![1, 0, 0, 0, 1];
        bad_spk.extend_from_slice(&[0x22; 32]);
        bad_spk.extend_from_slice(&[0; 4]);
        bad_spk.push(0); // sig_len = 0
        bad_spk.extend_from_slice(&0xffffffffu32.to_le_bytes());
        bad_spk.push(1); // vout_count = 1
        bad_spk.extend_from_slice(&100u64.to_le_bytes());
        bad_spk.push(0xff);
        bad_spk.extend_from_slice(&u64::MAX.to_le_bytes());
        assert!(RawTransaction::deserialize_binary(&bad_spk).is_err());

        // Valid 1 input + 1 output, meta_flag=1, meta_len=0xffffffffffffffff
        let mut bad_meta = vec![1, 0, 0, 0, 1];
        bad_meta.extend_from_slice(&[0x33; 32]);
        bad_meta.extend_from_slice(&[0; 4]);
        bad_meta.push(0);
        bad_meta.extend_from_slice(&0xffffffffu32.to_le_bytes());
        bad_meta.push(1);
        bad_meta.extend_from_slice(&100u64.to_le_bytes());
        bad_meta.extend_from_slice(&[1, 0x51, 0, 0, 0, 0, 1, 0xff]);
        bad_meta.extend_from_slice(&u64::MAX.to_le_bytes());
        assert!(RawTransaction::deserialize_binary(&bad_meta).is_err());
    }
}
