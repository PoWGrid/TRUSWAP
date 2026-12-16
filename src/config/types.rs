use std::path::PathBuf;

use super::constants::{
    BASE_MAINNET_FALLBACK_RPCS, BASE_MAINNET_HTLC_DEFAULT, BASE_MAINNET_RPC, BASE_MAINNET_USDC,
    BASE_MAINNET_WSS, BASE_SEPOLIA_FALLBACK_RPCS, BASE_SEPOLIA_HTLC, BASE_SEPOLIA_RPC,
    BASE_SEPOLIA_USDC, BASE_SEPOLIA_WSS, DEFAULT_RELAY_NODE_URL, DEFAULT_TRU_SEEDS,
    SOLANA_DEVNET_FALLBACK_RPCS, SOLANA_DEVNET_HTLC_DEFAULT, SOLANA_DEVNET_RPC, SOLANA_DEVNET_USDC,
    SOLANA_MAINNET_FALLBACK_RPCS, SOLANA_MAINNET_HTLC_DEFAULT, SOLANA_MAINNET_RPC,
    SOLANA_MAINNET_USDC,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RelayMode {
    #[default]
    Blazing,
    UltraBlazing,
}

#[derive(Clone)]
pub struct Config {
    pub bind_addr: String,
    pub is_testnet: bool,
    pub base_rpc_url: String,
    pub base_wss_url: String,
    pub base_htlc_contract: String,
    pub base_usdc_contract: String,
    pub tru_seeds: Vec<String>,
    pub data_dir: PathBuf,
    pub is_relay: bool,
    pub relay_mode: RelayMode,
    pub max_relay_clients: usize,
    pub min_eth_gas: f64,
    pub resync_from_genesis: bool,
    pub relay_node_url: String,
    pub solana_rpc_url: String,
    pub solana_htlc_program_id: String,
    pub solana_usdc_mint: String,
    pub launch_token: Option<String>,
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("bind_addr", &self.bind_addr)
            .field("is_testnet", &self.is_testnet)
            .field("base_rpc_url", &self.base_rpc_url)
            .field("base_wss_url", &self.base_wss_url)
            .field("base_htlc_contract", &self.base_htlc_contract)
            .field("base_usdc_contract", &self.base_usdc_contract)
            .field("tru_seeds", &self.tru_seeds)
            .field("data_dir", &self.data_dir)
            .field("is_relay", &self.is_relay)
            .field("relay_mode", &self.relay_mode)
            .field("max_relay_clients", &self.max_relay_clients)
            .field("min_eth_gas", &self.min_eth_gas)
            .field("resync_from_genesis", &self.resync_from_genesis)
            .field("relay_node_url", &self.relay_node_url)
            .field("solana_rpc_url", &self.solana_rpc_url)
            .field("solana_htlc_program_id", &self.solana_htlc_program_id)
            .field("solana_usdc_mint", &self.solana_usdc_mint)
            .field("launch_token", &self.launch_token.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            bind_addr: "127.0.0.1:8899".to_string(),
            is_testnet: false, // Default is Mainnet!
            base_rpc_url: BASE_MAINNET_RPC.to_string(),
            base_wss_url: BASE_MAINNET_WSS.to_string(),
            base_htlc_contract: BASE_MAINNET_HTLC_DEFAULT.to_string(),
            base_usdc_contract: BASE_MAINNET_USDC.to_string(),
            tru_seeds: DEFAULT_TRU_SEEDS.iter().map(|s| s.to_string()).collect(),
            data_dir: PathBuf::from("./data"),
            is_relay: false,
            relay_mode: RelayMode::Blazing,
            max_relay_clients: 5000,
            min_eth_gas: 0.0001,
            resync_from_genesis: false,
            relay_node_url: DEFAULT_RELAY_NODE_URL.to_string(),
            solana_rpc_url: SOLANA_MAINNET_RPC.to_string(),
            solana_htlc_program_id: SOLANA_MAINNET_HTLC_DEFAULT.to_string(),
            solana_usdc_mint: SOLANA_MAINNET_USDC.to_string(),
            launch_token: None,
        }
    }
}

impl Config {
    pub fn chain_id(&self) -> crate::chains::types::ChainId {
        if self.is_testnet {
            crate::chains::types::ChainId::BaseSepolia
        } else {
            crate::chains::types::ChainId::BaseMainnet
        }
    }

    pub fn explorer_url(&self) -> &'static str {
        self.chain_id().default_explorer()
    }

    pub fn network_name(&self) -> &'static str {
        self.chain_id().display_name()
    }

    pub fn fallback_rpcs(&self) -> &'static [&'static str] {
        if self.is_testnet {
            BASE_SEPOLIA_FALLBACK_RPCS
        } else {
            BASE_MAINNET_FALLBACK_RPCS
        }
    }

    pub fn solana_fallback_rpcs(&self) -> &'static [&'static str] {
        if self.is_testnet {
            SOLANA_DEVNET_FALLBACK_RPCS
        } else {
            SOLANA_MAINNET_FALLBACK_RPCS
        }
    }

    pub fn set_testnet(&mut self, testnet: bool) {
        self.is_testnet = testnet;
        if testnet {
            if self.data_dir.as_os_str() == "./data" {
                self.data_dir = PathBuf::from("./data-testnet");
            }
            self.base_rpc_url = BASE_SEPOLIA_RPC.to_string();
            self.base_wss_url = BASE_SEPOLIA_WSS.to_string();
            self.base_htlc_contract = BASE_SEPOLIA_HTLC.to_string();
            self.base_usdc_contract = BASE_SEPOLIA_USDC.to_string();
            self.solana_rpc_url = SOLANA_DEVNET_RPC.to_string();
            self.solana_htlc_program_id = SOLANA_DEVNET_HTLC_DEFAULT.to_string();
            self.solana_usdc_mint = SOLANA_DEVNET_USDC.to_string();
        } else {
            if self.data_dir.as_os_str() == "./data-testnet" {
                self.data_dir = PathBuf::from("./data");
            }
            self.base_rpc_url = BASE_MAINNET_RPC.to_string();
            self.base_wss_url = BASE_MAINNET_WSS.to_string();
            self.base_htlc_contract = BASE_MAINNET_HTLC_DEFAULT.to_string();
            self.base_usdc_contract = BASE_MAINNET_USDC.to_string();
            self.solana_rpc_url = SOLANA_MAINNET_RPC.to_string();
            self.solana_htlc_program_id = SOLANA_MAINNET_HTLC_DEFAULT.to_string();
            self.solana_usdc_mint = SOLANA_MAINNET_USDC.to_string();
        }
    }
}

