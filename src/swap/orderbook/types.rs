use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tokio::sync::RwLock;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OrderSide {
    BuyTruWithBaseUsdc, // Locked USDC on Base, waiting for TRU
    SellTruForBaseUsdc, // Locked TRU on TRU chain, waiting for USDC
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UnifiedOrder {
    pub id: String,
    pub side: OrderSide,
    pub amount_tru: f64,
    pub amount_usdc: f64,
    pub hash160_hex: String,
    pub timelock: u32,
    pub source_chain: String,
    pub is_active: bool,
    #[serde(default)]
    pub is_matched: bool,
    pub maker_base_address: Option<String>,
    #[serde(default)]
    pub maker_solana_address: Option<String>,
    pub maker_tru_pubkey: Option<String>,
    pub taker_tru_pubkey: Option<String>,
    #[serde(default)]
    pub taker_base_address: Option<String>,
    #[serde(default)]
    pub taker_solana_address: Option<String>,
    #[serde(default)]
    pub counter_chain: Option<String>,
    #[serde(default)]
    pub chain: Option<String>,
}

pub struct Orderbook {
    pub(crate) orders: Arc<RwLock<HashMap<String, UnifiedOrder>>>,
    pub(crate) base_swap_ids: Arc<RwLock<HashMap<String, String>>>,
    pub(crate) confirmed_base_swap_ids: Arc<RwLock<HashMap<String, String>>>,
    pub(crate) base_lock_txs: Arc<RwLock<HashMap<String, String>>>,
    pub(crate) tru_lock_txs: Arc<RwLock<HashMap<String, String>>>,
    pub(crate) base_claimed: Arc<RwLock<HashSet<String>>>,
    pub(crate) taker_pubkeys: Arc<RwLock<HashMap<String, String>>>,
    pub(crate) maker_pubkeys: Arc<RwLock<HashMap<String, String>>>,
    pub(crate) taker_base_addresses: Arc<RwLock<HashMap<String, String>>>,
    pub(crate) taker_solana_addresses: Arc<RwLock<HashMap<String, String>>>,
    pub(crate) maker_solana_addresses: Arc<RwLock<HashMap<String, String>>>,
    pub(crate) address_to_pubkey: Arc<RwLock<HashMap<String, String>>>,
    pub(crate) secrets: Arc<RwLock<HashMap<String, zeroize::Zeroizing<String>>>>,
}

