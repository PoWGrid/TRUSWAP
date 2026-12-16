use std::collections::HashMap;
use std::sync::atomic::AtomicU64;
use std::sync::Arc;
use std::time::{Duration, Instant};
use reqwest::Client;
use tokio::sync::{RwLock, Semaphore};

use crate::config::{Config, RelayMode};

pub const DEFAULT_MIN_SOL_LAMPORTS: u64 = 5_500_000; // 0.0055 SOL (2.04m escrow ATA + 2.50m swap PDA + 5k fee + 0.89m wallet floor)
pub const MIN_SOL_CLAIM_LAMPORTS: u64 = 900_000; // 0.0009 SOL (above 890,880 lamport Solana rent-exemption floor + 5k tx fee)
pub const MIN_SOL_CLAIM_NEW_ATA_LAMPORTS: u64 = 3_000_000; // 0.0030 SOL (2.04m USDC ATA rent + 0.89m wallet rent floor + tx/priority fee)

pub type SolanaBalanceCache = Arc<RwLock<HashMap<String, (Instant, u64, f64, bool)>>>;

pub struct SolanaWatcher {
    pub(crate) http_client: Client,
    pub(crate) rpc_url: String,
    pub(crate) endpoints: Vec<String>,
    pub(crate) wss_url: String,
    pub(crate) usdc_mint: String,
    pub(crate) program_id: String,
    pub(crate) min_sol_lamports: u64,
    pub relay_mode: RelayMode,
    pub is_testnet: bool,
    pub balance_cache: SolanaBalanceCache,
    pub rpc_semaphore: Arc<Semaphore>,
    pub(crate) last_ws_scan_secs: AtomicU64,
}

impl SolanaWatcher {
    pub fn new(cfg: &Config) -> Arc<Self> {
        let http_client = Client::builder()
            .timeout(Duration::from_secs(10))
            .user_agent(concat!("TRUSWAP-Relay-SolanaWatcher/", env!("CARGO_PKG_VERSION")))
            .build()
            .unwrap_or_default();

        let wss_url = Self::derive_wss_url(&cfg.solana_rpc_url);
        let endpoints = crate::config::resolve_solana_endpoints(&cfg.solana_rpc_url, cfg.is_testnet);

        Arc::new(Self {
            http_client,
            rpc_url: cfg.solana_rpc_url.clone(),
            endpoints,
            wss_url,
            usdc_mint: cfg.solana_usdc_mint.clone(),
            program_id: cfg.solana_htlc_program_id.clone(),
            min_sol_lamports: DEFAULT_MIN_SOL_LAMPORTS,
            relay_mode: cfg.relay_mode,
            is_testnet: cfg.is_testnet,
            balance_cache: Arc::new(RwLock::new(HashMap::new())),
            rpc_semaphore: Arc::new(Semaphore::new(6)),
            last_ws_scan_secs: AtomicU64::new(0),
        })
    }

    pub fn derive_wss_url(rpc_url: &str) -> String {
        let trimmed = rpc_url
            .split(',')
            .map(str::trim)
            .find(|s| !s.is_empty())
            .unwrap_or_else(|| rpc_url.trim());
        if let Some(rest) = trimmed.strip_prefix("https://") {
            format!("wss://{}", rest)
        } else if let Some(rest) = trimmed.strip_prefix("http://") {
            format!("ws://{}", rest)
        } else if trimmed.starts_with("wss://") || trimmed.starts_with("ws://") {
            trimmed.to_string()
        } else {
            format!("wss://{}", trimmed)
        }
    }

    /// Invalidates cached balances for an address to force a fresh RPC fetch
    pub async fn invalidate_balance_cache(&self, address: &str) {
        let clean = address.trim();
        self.balance_cache.write().await.remove(clean);
    }
}

