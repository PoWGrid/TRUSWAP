use serde::Deserialize;
use std::sync::Arc;
use tokio::sync::broadcast;

use crate::chains::evm::BaseSwapOrder;
use crate::swap::engine::SwapEngine;
use crate::swap::orderbook::Orderbook;
use crate::tru_p2p::BlockScanner;
use crate::tui::TuiManager;
use crate::wallet::keystore::EncryptedVault;
use crate::wallet::vault::TruNodeClient;

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<crate::config::Config>,
    pub session_token: String,
    pub launch_token: String,
    pub launch_token_consumed: Arc<std::sync::atomic::AtomicBool>,
    pub orderbook: Arc<Orderbook>,
    pub tru_client: Arc<TruNodeClient>,
    pub tx_events: broadcast::Sender<BaseSwapOrder>,
    pub tui: Arc<TuiManager>,
    pub vault: Arc<tokio::sync::Mutex<EncryptedVault>>,
    pub swap_engine: Arc<SwapEngine>,
    pub block_scanner: Arc<BlockScanner>,
    pub ui_events: broadcast::Sender<serde_json::Value>,
    pub relay_client: Arc<crate::relay::client::RelayClientHandle>,
    pub solana_watcher: Arc<crate::chains::solana::SolanaWatcher>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct StartupStatus {
    pub stage: String,
    pub percent: u32,
    pub detail: String,
    pub ready: bool,
}

static STARTUP_STATUS: std::sync::RwLock<StartupStatus> = std::sync::RwLock::new(StartupStatus {
    stage: String::new(),
    percent: 8,
    detail: String::new(),
    ready: false,
});

pub fn set_startup_status(stage: &str, percent: u32, detail: &str, ready: bool) {
    if let Ok(mut lock) = STARTUP_STATUS.write() {
        lock.stage = stage.to_string();
        lock.percent = percent.min(100);
        lock.detail = detail.to_string();
        lock.ready = ready;
    }
}

pub fn get_startup_status() -> StartupStatus {
    STARTUP_STATUS.read().map(|s| s.clone()).unwrap_or_else(|_| StartupStatus {
        stage: "ready".to_string(),
        percent: 100,
        detail: "Console Ready".to_string(),
        ready: true,
    })
}

#[derive(Deserialize)]
pub struct AuthQuery {
    pub token: Option<String>,
    pub init_token: Option<String>,
}

#[derive(Deserialize)]
pub struct OpenBrowserQuery {
    pub url: Option<String>,
}

#[derive(Deserialize)]
pub struct OpenBrowserPayload {
    pub url: Option<String>,
}

#[derive(Deserialize)]
pub struct WithdrawRequest {
    pub destination: String,
    pub amount_tru: f64,
    pub account_index: Option<u32>,
}

#[derive(Deserialize)]
pub struct FeeEstimateQuery {
    pub amount_tru: Option<f64>,
}

#[derive(Deserialize)]
pub struct LockHtlcRequest {
    pub amount_tru: f64,
    pub claim_pubkey_hex: String,
    pub timelock: u32,
    pub hash160_hex: String,
    pub account_index: Option<u32>,
}

#[derive(Deserialize)]
pub struct ClaimHtlcRequest {
    pub htlc_txid: String,
    pub htlc_vout: u32,
    pub htlc_atoms: u64,
    pub htlc_script_hex: String,
    pub secret_hex: String,
    pub claimer_priv_key_hex: String,
    pub destination_address: String,
}

#[derive(Deserialize)]
pub struct CreateOrderRequest {
    pub amount_tru: f64,
    pub amount_usdc: f64,
    pub timelock_hours: Option<u16>,
    pub maker_base_address: Option<String>,
    pub maker_solana_address: Option<String>,
    pub counter_chain: Option<String>,
    pub side: Option<String>,
    pub account_index: Option<u32>,
}

#[derive(Deserialize)]
pub struct LockBaseHtlcRequest {
    pub hash160: String,
    pub amount_usdc: f64,
    pub beneficiary: Option<String>,
    pub timelock: Option<u32>,
    pub account_index: Option<u32>,
}

#[derive(Deserialize)]
pub struct ClaimBaseHtlcRequest {
    pub swap_id: Option<String>,
    pub hash160: Option<String>,
    pub secret: Option<String>,
    pub account_index: Option<u32>,
}

#[derive(Deserialize)]
pub struct CreateAccountRequest {
    pub name: Option<String>,
}

#[derive(Deserialize)]
pub struct SwitchAccountRequest {
    pub index: u32,
}

#[derive(Deserialize)]
pub struct RenameAccountRequest {
    pub index: u32,
    pub name: String,
}

#[derive(Deserialize)]
pub struct ImportSeedRequest {
    pub phrase: String,
    #[serde(default)]
    pub derivation_index: Option<u32>,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Deserialize)]
pub struct DerivePreviewRequest {
    pub phrase: String,
    #[serde(default)]
    pub count: Option<u32>,
    #[serde(default)]
    pub offset: Option<u32>,
}

#[derive(Deserialize)]
pub struct SecureFlagRequest {
    pub secure: bool,
}


