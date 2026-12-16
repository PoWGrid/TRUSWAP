use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Weak};
use tokio::sync::{broadcast, Mutex, RwLock};

use crate::relay::protocol::{RelayBroadcastEvent, RelayOrder};

/// Shared TTL governing both taker collateral allocations and unfulfilled swap reservations.
pub const ORDER_RESERVATION_TTL_SECS: u64 = 600;

#[derive(Debug, Clone)]
pub struct TakerAllocation {
    pub order_id: String,
    pub amount_usdc: f64,
    pub amount_usdc_atomic: u64,
    pub amount_atoms: u64,
    pub matched_at: u64,
}

pub type MatchedReservationEntry = (std::time::Instant, String, Option<String>, String);
pub type MatchedReservationMap = RwLock<HashMap<String, MatchedReservationEntry>>;

pub struct HotOrderbookState {
    /// Primary storage: order_id -> RelayOrder
    pub orders: RwLock<HashMap<String, RelayOrder>>,
    /// Index: Base Maker Address (lowercase) -> List of active Order IDs
    pub base_maker_index: RwLock<HashMap<String, Vec<String>>>,
    /// Index: Solana Maker Address -> List of active Order IDs
    pub solana_maker_index: RwLock<HashMap<String, Vec<String>>>,
    /// Index: TRU Maker Address -> List of active Order IDs
    pub tru_maker_index: RwLock<HashMap<String, Vec<String>>>,
    /// Inverted O(1) set of all active EVM maker addresses for lightning block scanning
    pub active_evm_addresses: RwLock<HashSet<String>>,
    /// Inverted O(1) set of all active Solana maker addresses for lightning block scanning
    pub active_solana_addresses: RwLock<HashSet<String>>,
    /// In-flight allocations committed by Takers for Base USDC (lowercase taker_base -> allocations)
    pub taker_allocations_base: RwLock<HashMap<String, Vec<TakerAllocation>>>,
    /// In-flight allocations committed by Takers for Solana USDC (taker_solana -> allocations)
    pub taker_allocations_solana: RwLock<HashMap<String, Vec<TakerAllocation>>>,
    /// In-flight allocations committed by Takers for TRU (taker_tru -> allocations)
    pub taker_allocations_tru: RwLock<HashMap<String, Vec<TakerAllocation>>>,
    /// Broadcast channel to stream live updates to all connected WebSockets
    pub broadcast_tx: broadcast::Sender<RelayBroadcastEvent>,
    /// Tracks last communication timestamp from maker: order_id -> Instant
    pub order_heartbeats: RwLock<HashMap<String, std::time::Instant>>,
    /// Tracks which orders belong to which WebSocket session: session_id -> Set of order_ids
    pub session_orders: RwLock<HashMap<u64, HashSet<String>>>,
    /// Tracks which maker addresses belong to which WebSocket session: session_id -> Set of maker_base_address (lowercase)
    pub session_makers: RwLock<HashMap<u64, HashSet<String>>>,
    /// Tracks which Solana maker addresses belong to which WebSocket session: session_id -> Set of maker_solana_address
    pub session_solana_makers: RwLock<HashMap<u64, HashSet<String>>>,
    /// Tracks which TRU maker addresses belong to which WebSocket session: session_id -> Set of maker_tru_address
    pub session_tru_makers: RwLock<HashMap<u64, HashSet<String>>>,
    /// Tracks active matched reservations: order_id -> (matched_at_instant, taker_base, taker_solana, taker_tru)
    pub matched_reservations: MatchedReservationMap,
    /// Maps order_id -> (penalize_base, penalize_solana, penalize_tru) for verified taker addresses
    pub verified_taker_penalty_scope: RwLock<HashMap<String, (bool, bool, bool)>>,
    /// Tracks penalized taker addresses: address (lowercase) -> penalty_expires_at
    pub penalized_takers: RwLock<HashMap<String, std::time::Instant>>,
    /// Tracks consecutive unfulfilled SellTru reservation abandonments: taker_address -> (count, last_seen)
    pub sell_tru_abandonments: RwLock<HashMap<String, (u32, std::time::Instant)>>,
    /// Tracks non-loopback client IPs associated with active reservations: order_id -> client IpAddr
    pub reservation_client_ips: RwLock<HashMap<String, std::net::IpAddr>>,
    /// Tracks penalized non-loopback client IPs for rotating-key reservation griefing
    pub penalized_ips: RwLock<HashMap<std::net::IpAddr, std::time::Instant>>,
    /// Tracks abandoned reservation counts per non-loopback client IP within 1h window
    pub ip_abandonments: RwLock<HashMap<std::net::IpAddr, (u32, std::time::Instant)>>,
    /// Optional block scanner reference to verify on-chain TRU locks before reaping
    pub block_scanner: RwLock<Option<Arc<crate::tru_p2p::BlockScanner>>>,
    /// Set of hash160 values confirmed on-chain on Base, Solana, or TRU
    pub confirmed_onchain_hashes: RwLock<HashSet<String>>,
    /// FIFO insertion order for bounded `confirmed_onchain_hashes` eviction.
    pub confirmed_onchain_order: RwLock<VecDeque<String>>,
    /// Single-use consumed TakeOrder signature fingerprints (blocks public OrderMatched sig replay).
    pub consumed_take_sigs: RwLock<HashSet<[u8; 32]>>,
    /// FIFO order for bounded `consumed_take_sigs` eviction.
    pub consumed_take_sigs_order: RwLock<VecDeque<[u8; 32]>>,
    /// Per-maker-asset mutexes serializing concurrent order submission balance checks & inserts
    pub maker_submit_locks: Mutex<HashMap<String, Weak<Mutex<()>>>>,
    /// Persistent zero-trust encrypted SwapRecord backups (AEAD ciphertexts indexed by owner TRU address)
    pub backup_store: Arc<super::backups::SwapBackupStore>,
}
