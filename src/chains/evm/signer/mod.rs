//! Autonomous pure-Rust EVM Transaction Signer.
//! Implements headless EIP-155 transaction construction, RLP encoding,
//! ECDSA signing via secp256k1 recovery, and RPC broadcast.

pub mod contracts;
pub mod rlp;
pub mod rpc;
pub mod tx;

#[cfg(test)]
mod tests;

pub use rlp::{
    rlp_encode_bytes, rlp_encode_list, rlp_encode_u128, rlp_encode_u64, rlp_encode_uint_bytes,
    to_be_bytes_trimmed,
};

use std::sync::Arc;
use std::time::Duration;
use reqwest::Client;

pub struct EvmSigner {
    pub(crate) priv_key: [u8; 32],
    pub(crate) address: String,
    pub(crate) chain_id: u64,
    pub(crate) rpc_url: String,
    pub(crate) htlc_contract: String,
    pub(crate) usdc_contract: String,
    pub(crate) http_client: Client,
    pub(crate) tx_lock: Arc<tokio::sync::Mutex<Option<u64>>>,
    pub(crate) usdc_spend_lock: Arc<tokio::sync::Mutex<()>>,
    pub(crate) cached_eth: Arc<tokio::sync::RwLock<Option<f64>>>,
    pub(crate) cached_usdc: Arc<tokio::sync::RwLock<Option<f64>>>,
}

impl EvmSigner {
    pub const MAINNET_FALLBACK_RPCS: &'static [&'static str] = &[
        "https://mainnet.base.org",
        "https://base-rpc.publicnode.com",
        "https://1rpc.io/base",
        "https://base.llamarpc.com",
        "https://base.meowrpc.com",
        "https://base.drpc.org",
    ];

    pub const SEPOLIA_FALLBACK_RPCS: &'static [&'static str] = &[
        "https://sepolia.base.org",
        "https://base-sepolia-rpc.publicnode.com",
        "https://gateway.tenderly.co/public/base-sepolia",
        "https://base-sepolia.blockpi.network/v1/rpc/public",
    ];

    pub const DEFAULT_FALLBACK_RPCS: &'static [&'static str] = Self::MAINNET_FALLBACK_RPCS;

    pub fn new(
        priv_key: [u8; 32],
        chain_id: u64,
        rpc_url: String,
        htlc_contract: String,
        usdc_contract: String,
    ) -> Result<Self, String> {
        let address = crate::core::keys::evm_address_from_priv_key(&priv_key)?;
        let http_client = Client::builder()
            .timeout(Duration::from_secs(15))
            .user_agent(concat!("TRUSWAP-EvmSigner/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| e.to_string())?;

        Ok(Self {
            priv_key,
            address,
            chain_id,
            rpc_url,
            htlc_contract,
            usdc_contract,
            http_client,
            tx_lock: Arc::new(tokio::sync::Mutex::new(None)),
            usdc_spend_lock: Arc::new(tokio::sync::Mutex::new(())),
            cached_eth: Arc::new(tokio::sync::RwLock::new(None)),
            cached_usdc: Arc::new(tokio::sync::RwLock::new(None)),
        })
    }

    pub fn address(&self) -> &str {
        &self.address
    }

    pub fn htlc_contract(&self) -> &str {
        &self.htlc_contract
    }

    pub fn usdc_contract(&self) -> &str {
        &self.usdc_contract
    }

    pub fn chain_id(&self) -> u64 {
        self.chain_id
    }

    pub fn rpc_url(&self) -> &str {
        &self.rpc_url
    }
}

impl Drop for EvmSigner {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.priv_key.zeroize();
    }
}

pub(crate) const MAX_SAFE_GAS_PRICE_WEI: u64 = 500_000_000_000;

pub(crate) fn parse_and_cap_gas_price(clean_hex: &str) -> Result<u64, String> {
    if clean_hex.is_empty() {
        return Err("eth_gasPrice returned empty hex".to_string());
    }
    let raw = u64::from_str_radix(clean_hex, 16)
        .map_err(|e| format!("Invalid eth_gasPrice hex: {}", e))?;
    if raw == 0 {
        return Err("eth_gasPrice returned 0 wei".to_string());
    }
    let buffered = raw
        .checked_mul(130)
        .ok_or_else(|| "eth_gasPrice overflowed safe cap".to_string())?
        / 100;
    if buffered > MAX_SAFE_GAS_PRICE_WEI {
        return Err(format!(
            "eth_gasPrice {} wei exceeds safe cap {} wei",
            buffered, MAX_SAFE_GAS_PRICE_WEI
        ));
    }
    Ok(buffered)
}

