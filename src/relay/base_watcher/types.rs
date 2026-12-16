use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use reqwest::Client;
use tokio::sync::{RwLock, Semaphore};

use crate::config::{Config, RelayMode};

pub type BaseBalanceCache = Arc<RwLock<HashMap<String, (Instant, u128, f64, u128)>>>;

pub struct BaseWatcher {
    pub(crate) http_client: Client,
    pub(crate) rpc_url: String,
    pub(crate) wss_url: String,
    pub(crate) usdc_contract: String,
    pub(crate) htlc_contract: String,
    pub(crate) min_eth_gas_wei: u128,
    pub(crate) relay_mode: RelayMode,
    pub(crate) is_testnet: bool,
    pub balance_cache: BaseBalanceCache,
    pub(crate) rpc_semaphore: Arc<Semaphore>,
    pub(crate) last_gas_price_wei: Arc<RwLock<u128>>,
    pub(crate) last_gas_price_updated: Arc<RwLock<Option<Instant>>>,
    pub(crate) last_htlc_scan_block: std::sync::atomic::AtomicU64,
}

impl BaseWatcher {
    pub fn new(cfg: &Config) -> Arc<Self> {
        let http_client = Client::builder()
            .timeout(Duration::from_secs(10))
            .user_agent(concat!("TRUSWAP-Relay/", env!("CARGO_PKG_VERSION")))
            .build()
            .unwrap_or_default();

        // 1 ETH = 10^18 Wei
        let min_eth_gas_wei = crate::core::units::eth_to_wei(cfg.min_eth_gas).unwrap_or(0);

        Arc::new(Self {
            http_client,
            rpc_url: cfg.base_rpc_url.clone(),
            wss_url: cfg.base_wss_url.clone(),
            usdc_contract: cfg.base_usdc_contract.clone(),
            htlc_contract: cfg.base_htlc_contract.clone(),
            min_eth_gas_wei,
            relay_mode: cfg.relay_mode,
            is_testnet: cfg.is_testnet,
            balance_cache: Arc::new(RwLock::new(HashMap::new())),
            rpc_semaphore: Arc::new(Semaphore::new(6)),
            last_gas_price_wei: Arc::new(RwLock::new(20_000_000)), // 0.02 Gwei default
            last_gas_price_updated: Arc::new(RwLock::new(None)),
            last_htlc_scan_block: std::sync::atomic::AtomicU64::new(0),
        })
    }

    /// Invalidates cached balances for an address to force a fresh RPC fetch
    pub async fn invalidate_balance_cache(&self, address: &str) {
        let clean = address.strip_prefix("0x").unwrap_or(address).trim().to_lowercase();
        self.balance_cache.write().await.remove(&clean);
    }
}

