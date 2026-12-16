use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SwapStatus {
    Active,       // Unspent and has sufficient time remaining
    ExpiringSoon, // Unspent but less than min_margin hours remaining
    Expired,      // Unspent but timelock has passed
    Claimed,      // Successfully claimed on-chain
    Refunded,     // Refunded on-chain after timeout
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DiscoveredTruSwap {
    pub txid: String,
    pub vout: u32,
    pub block_height: u32,
    #[serde(default)]
    pub confirmations: u32,
    #[serde(default)]
    pub is_safe: bool,
    pub amount_atoms: u64,
    pub amount_tru: f64,
    pub hash160_hex: String,
    pub timelock: u32,
    pub hours_remaining: f64,
    pub is_spent: bool,
    pub spent_by_txid: Option<String>,
    pub status: SwapStatus,
    pub raw_script: String,
    #[serde(default)]
    pub secret_hex: Option<String>,
}

pub const MAX_REORG_DEPTH: u64 = 100;

pub type ModifiedSwapState = (String, SwapStatus, bool, Option<String>, Option<String>);

#[derive(Clone, Debug, Default)]
pub struct BlockUndo {
    pub height: u32,
    pub vault_utxos_added: Vec<String>,
    pub vault_utxos_spent: Vec<UtxoEntry>,
    pub address_utxos_added: Vec<String>,
    pub address_utxos_spent: Vec<(String, String, u64)>, // (id, addr, atoms)
    pub address_received_deltas: Vec<(String, u64)>,
    pub address_sent_deltas: Vec<(String, u64)>,
    pub swaps_added: Vec<String>,
    pub swaps_modified: Vec<ModifiedSwapState>,
    pub txids: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UtxoEntry {
    pub txid: String,
    pub vout: u32,
    pub amount_atoms: u64,
    pub amount_tru: f64,
    pub block_height: u32,
    pub script_pubkey: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MempoolEntry {
    pub txid: String,
    pub first_seen_sec: u64,
    pub size_bytes: usize,
    pub inputs_count: usize,
    pub outputs_count: usize,
    pub total_out_atoms: u64,
    pub total_out_tru: f64,
    pub target_amount_atoms: u64,
    pub target_amount_tru: f64,
    pub change_amount_atoms: u64,
    pub change_amount_tru: f64,
    pub is_vault_related: bool,
    pub is_htlc: bool,
    #[serde(default)]
    pub is_evolve: bool,
    #[serde(default)]
    pub fee_atoms: u64,
    #[serde(default)]
    pub fee_tru: f64,
    pub htlc_hash160: Option<String>,
    pub htlc_timelock: Option<u32>,
    pub outputs: Vec<MempoolOutput>,
    #[serde(default)]
    pub spent_inputs: Vec<String>,
    /// True only when every input was authenticated against confirmed UTXOs or verified mempool ancestors.
    #[serde(default, skip_serializing)]
    pub inputs_verified: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MempoolOutput {
    pub vout: u32,
    pub amount_atoms: u64,
    pub amount_tru: f64,
    pub script_pubkey: String,
    pub address: Option<String>,
    pub is_vault: bool,
    pub is_htlc: bool,
    #[serde(default)]
    pub is_quantum: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CachedTruTx {
    pub txid: String,
    pub version: i32,
    pub lock_time: u32,
    pub is_coinbase: bool,
    #[serde(default)]
    pub is_quantum: bool,
    #[serde(default)]
    pub is_evolve: bool,
    pub block_height: Option<u32>,
    pub block_hash: Option<String>,
    pub confirmations: u32,
    pub timestamp: u64,
    pub inputs: Vec<CachedTruTxIn>,
    pub outputs: Vec<CachedTruTxOut>,
}

impl CachedTruTx {
    fn compact_size_len(n: usize) -> usize {
        if n < 0xfd {
            1
        } else if n <= 0xffff {
            3
        } else if n <= 0xffff_ffff {
            5
        } else {
            9
        }
    }

    pub fn total_out_tru(&self) -> f64 {
        let atoms_sum: u64 = self.outputs.iter().map(|o| o.amount_atoms).sum();
        if atoms_sum > 0 {
            crate::core::units::atoms_to_tru(atoms_sum)
        } else {
            self.outputs.iter().map(|o| o.amount_tru).sum()
        }
    }

    pub fn estimated_size_bytes(&self) -> usize {
        let vin_count = self.inputs.len().max(1);
        let vin_len: usize = if self.inputs.is_empty() {
            32 + 4 + 1 + 107 + 4
        } else {
            self.inputs
                .iter()
                .map(|inp| {
                    let sig_bytes = if inp.script_sig.is_empty() {
                        if inp.is_coinbase { 4 } else { 107 }
                    } else {
                        inp.script_sig.len() / 2
                    };
                    32 + 4 + Self::compact_size_len(sig_bytes) + sig_bytes + 4
                })
                .sum()
        };
        let vout_len: usize = self
            .outputs
            .iter()
            .map(|out| {
                let spk_bytes = if out.script_pubkey.is_empty() {
                    25
                } else {
                    out.script_pubkey.len() / 2
                };
                8 + Self::compact_size_len(spk_bytes) + spk_bytes
            })
            .sum();
        4 + Self::compact_size_len(vin_count)
            + vin_len
            + Self::compact_size_len(self.outputs.len())
            + vout_len
            + 4
    }

    pub fn to_explorer_json(&self) -> serde_json::Value {
        let is_confirmed = self.confirmations > 0 && self.block_height.is_some();
        let status = if is_confirmed { "CONFIRMED" } else { "PENDING" };
        let formatted_time = if self.timestamp > 0 {
            chrono::DateTime::from_timestamp(self.timestamp as i64, 0)
                .map(|dt| dt.format("%m/%d/%Y, %I:%M:%S %p UTC").to_string())
                .unwrap_or_else(|| "Recent".to_string())
        } else {
            "Pending".to_string()
        };

        serde_json::json!({
            "found": true,
            "txid": self.txid,
            "status": status,
            "is_confirmed": is_confirmed,
            "confirmations": self.confirmations,
            "block_height": self.block_height,
            "block_hash": self.block_hash,
            "timestamp": self.timestamp,
            "formatted_time": formatted_time,
            "version": self.version,
            "lock_time": self.lock_time,
            "is_coinbase": self.is_coinbase,
            "is_quantum": self.is_quantum,
            "total_out_tru": self.total_out_tru(),
            "size_bytes": self.estimated_size_bytes(),
            "inputs": self.inputs,
            "outputs": self.outputs,
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CachedTruTxIn {
    pub prev_txid: String,
    pub prev_vout: u32,
    pub script_sig: String,
    pub is_coinbase: bool,
    #[serde(default)]
    pub is_quantum: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CachedTruTxOut {
    pub vout: u32,
    pub amount_atoms: u64,
    pub amount_tru: f64,
    pub script_pubkey: String,
    pub address: Option<String>,
    pub display_target: String,
    pub is_htlc: bool,
    pub is_vault: bool,
    #[serde(default)]
    pub is_quantum: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CachedBlockTxSummary {
    pub txid: String,
    pub amount_tru: f64,
    #[serde(default)]
    pub fee_tru: f64,
    #[serde(default)]
    pub is_evolve: bool,
    #[serde(default)]
    pub is_coinbase: bool,
    #[serde(default)]
    pub is_quantum: bool,
    #[serde(default)]
    pub is_htlc: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ExplorerFeedTx {
    pub txid: String,
    pub height: u32,
    pub timestamp: u64,
    pub amount_tru: f64,
    #[serde(default)]
    pub fee_tru: f64,
    #[serde(default)]
    pub is_evolve: bool,
    #[serde(default)]
    pub is_htlc: bool,
    #[serde(default)]
    pub is_quantum: bool,
    #[serde(default)]
    pub is_coinbase: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CachedTruBlock {
    pub height: u32,
    pub hash: String,
    pub prev_hash: String,
    pub merkle_root: String,
    pub timestamp: u64,
    pub formatted_time: String,
    pub version: i32,
    pub bits: u32,
    pub nonce: u64,
    pub tx_count: usize,
    pub size_bytes: usize,
    pub total_amount_tru: f64,
    pub txids: Vec<String>,
    #[serde(default)]
    pub tx_summaries: Vec<CachedBlockTxSummary>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TruBlockHeader {
    pub version: i32,
    pub prev_hash: String,
    pub merkle_root: String,
    pub timestamp: u32,
    pub bits: u32,
    pub nonce: u64,
}

