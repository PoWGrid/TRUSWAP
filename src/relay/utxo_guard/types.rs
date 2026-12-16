use std::collections::{HashMap, VecDeque};
use std::sync::atomic::AtomicU64;
use std::sync::Arc;
use tokio::sync::RwLock;

use super::script::HTLC_TOTAL_FEE_BUFFER_ATOMS;

/// Records spent and created outputs per block to enable deterministic rollback on chain reorgs
#[derive(Clone, Debug, Default)]
pub struct BlockUndoRecord {
    pub height: u64,
    pub block_hash: String,
    pub timestamp: u32,
    pub bits: u32,
    pub spent_utxos: Vec<(String, String, u64)>, // (utxo_key, address, amount_atoms)
    pub created_utxos: Vec<String>,              // utxo_key
    pub spent_coinbases: Vec<(String, String, u64, u64)>, // (utxo_key, address, amount_atoms, created_height)
}

/// Unspent coinbase output index: `"txid:vout" -> (address, amount_atoms, created_height)`.
pub type CoinbaseOutputsMap = HashMap<String, (String, u64, u64)>;

/// In-memory UTXO and balance validator for TRU network
pub struct UtxoGuard {
    /// In-memory balance index: TRU address -> confirmed balance in atoms
    pub balances: Arc<RwLock<HashMap<String, u64>>>,
    /// In-memory UTXO index: "txid:vout" -> (TRU address, amount_atoms)
    pub utxos: Arc<RwLock<HashMap<String, (String, u64)>>>,
    /// Unspent coinbase outputs tracked for 100-block maturity enforcement
    pub coinbase_outputs: Arc<RwLock<CoinbaseOutputsMap>>,
    /// Highest applied block height
    pub tip_height: Arc<AtomicU64>,
    /// Block hash of the highest applied block (for chain continuity checks)
    pub last_block_hash: Arc<RwLock<String>>,
    /// Ring buffer of block undo history for reorg rollbacks
    pub undo_history: Arc<RwLock<VecDeque<BlockUndoRecord>>>,
    /// Competing verified fork blocks queued by hash -> (block, prev_hash) for reorg resolution
    pub fork_blocks: Arc<RwLock<HashMap<String, (crate::tru_p2p::wire::BlockProto, String)>>>,
    /// Flag indicating that a deep reorg or missing undo record requires state resync
    pub needs_resync: Arc<std::sync::atomic::AtomicBool>,
    /// Deferred clear flag so the P2P block-receiver task still drops its local `pending_blocks` even if `start_p2p_sync` consumed `needs_resync` first.
    pub pending_blocks_clear: Arc<std::sync::atomic::AtomicBool>,
}

impl UtxoGuard {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            balances: Arc::new(RwLock::new(HashMap::new())),
            utxos: Arc::new(RwLock::new(HashMap::new())),
            coinbase_outputs: Arc::new(RwLock::new(HashMap::new())),
            tip_height: Arc::new(AtomicU64::new(0)),
            last_block_hash: Arc::new(RwLock::new(String::new())),
            undo_history: Arc::new(RwLock::new(VecDeque::new())),
            fork_blocks: Arc::new(RwLock::new(HashMap::new())),
            needs_resync: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            pending_blocks_clear: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        })
    }

    fn normalize_lookup_address(address: &str) -> String {
        if address.len() == 66
            && (address.starts_with("02") || address.starts_with("03"))
        {
            if let Ok(b) = hex::decode(address) {
                if b.len() == 33 {
                    let mut arr = [0u8; 33];
                    arr.copy_from_slice(&b);
                    let pkh = crate::core::keys::hash160(&arr);
                    return crate::core::keys::pkh_to_tru_address(&pkh);
                }
            }
        }
        address.to_string()
    }

    /// O(1) in-memory mature spendable balance verification for a TRU seller/taker
    pub async fn verify_tru_balance(
        &self,
        address: &str,
        required_atoms: u64,
    ) -> Result<u64, String> {
        let total_required = required_atoms.saturating_add(HTLC_TOTAL_FEE_BUFFER_ATOMS);
        let balance = self.get_spendable_balance(address).await;

        if balance >= total_required {
            Ok(balance)
        } else {
            Err(format!(
                "Insufficient mature TRU balance: spendable {:.8} TRU, required {:.8} TRU (+500 atoms fee buffer: 250 claim surplus + 250 tx fee)",
                crate::core::units::atoms_to_tru(balance),
                crate::core::units::atoms_to_tru(total_required)
            ))
        }
    }

    /// Returns spendable confirmed balance in atoms after excluding immature coinbase outputs
    /// (`tip_height + 1 < created_height + COINBASE_MATURITY`).
    pub async fn get_spendable_balance(&self, address: &str) -> u64 {
        let addr = Self::normalize_lookup_address(address);
        let tip = self.tip_height.load(std::sync::atomic::Ordering::Relaxed);
        let next_h = tip.saturating_add(1);
        let maturity = crate::tru_p2p::scanner::consensus::COINBASE_MATURITY as u64;
        // Canonical lock order: balances -> coinbase_outputs
        let balances = self.balances.read().await;
        let total = balances.get(&addr).copied().unwrap_or(0);
        if total == 0 {
            return 0;
        }
        let cbs = self.coinbase_outputs.read().await;
        let immature: u64 = cbs
            .values()
            .filter(|(a, _, created_h)| {
                a == &addr && !(next_h > *created_h && next_h.saturating_sub(*created_h) >= maturity)
            })
            .map(|(_, atoms, _)| *atoms)
            .fold(0u64, |acc, v| acc.saturating_add(v));
        total.saturating_sub(immature)
    }

    /// Fast lookup of current confirmed balance for an address (in atoms, including immature coinbase outputs)
    pub async fn get_balance(&self, address: &str) -> u64 {
        let addr = Self::normalize_lookup_address(address);
        let balances = self.balances.read().await;
        balances.get(&addr).copied().unwrap_or(0)
    }
}

