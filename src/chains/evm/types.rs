use crate::chains::types::ChainId;
use serde::{Deserialize, Serialize};
use std::sync::atomic::AtomicU64;
use tokio::sync::broadcast;

// keccak256("SwapCreated(bytes32,address,address,address,uint256,bytes20,uint256)")
pub const TOPIC_SWAP_CREATED: &str =
    "0x6095347ebb4084720e12a89ad2c70fc169534308159a6884c677a6ec9a30742c";

// keccak256("SwapClaimed(bytes32,bytes,address)")
pub const TOPIC_SWAP_CLAIMED: &str =
    "0xd14278a0c2b5ef6c1c6418dba05a4ebd99536912416835fde879006db64b8d06";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BaseSwapOrder {
    pub swap_id: String,
    pub sender: String,
    pub beneficiary: String,
    pub token: String,
    pub amount_usdc: f64,
    pub hash160: [u8; 20],
    pub timelock: u32,
    pub claimed: bool,
    pub refunded: bool,
    #[serde(default)]
    pub tx_hash: Option<String>,
}

pub type EvmSwapOrder = BaseSwapOrder;

/// Generic on-chain watcher for EVM chains (Base, Arbitrum, Ethereum, Polygon, etc.)
pub struct EvmWatcher {
    pub(crate) chain_id: ChainId,
    pub(crate) rpc_url: String,
    pub(crate) contract_addr: String,
    pub(crate) http_client: reqwest::Client,
    pub(crate) tx_events: broadcast::Sender<BaseSwapOrder>,
    pub(crate) last_scanned_order_block: AtomicU64,
    pub(crate) last_scanned_claim_block: AtomicU64,
}

impl EvmWatcher {
    pub fn new(
        chain_id: ChainId,
        rpc_url: String,
        contract_addr: String,
        tx_events: broadcast::Sender<BaseSwapOrder>,
    ) -> Self {
        let http_client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(10))
            .user_agent(concat!("TRUSWAP-Native/", env!("CARGO_PKG_VERSION")))
            .build()
            .unwrap_or_default();

        Self {
            chain_id,
            rpc_url,
            contract_addr,
            http_client,
            tx_events,
            last_scanned_order_block: AtomicU64::new(0),
            last_scanned_claim_block: AtomicU64::new(0),
        }
    }

    pub fn chain_id(&self) -> ChainId {
        self.chain_id
    }
}

/// Convenience alias for Base Sepolia
pub type BaseWatcher = EvmWatcher;

