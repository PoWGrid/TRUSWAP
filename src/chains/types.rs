use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ChainId {
    BaseMainnet,
    BaseSepolia,
    ArbitrumSepolia,
    OptimismSepolia,
    EthereumSepolia,
    EthereumMainnet,
    SolanaMainnet,
    SolanaDevnet,
    Custom(u64),
}

impl ChainId {
    pub fn as_u64(&self) -> u64 {
        match self {
            ChainId::BaseMainnet => 8453,
            ChainId::BaseSepolia => 84532,
            ChainId::ArbitrumSepolia => 421614,
            ChainId::OptimismSepolia => 11155420,
            ChainId::EthereumSepolia => 11155111,
            ChainId::EthereumMainnet => 1,
            ChainId::SolanaMainnet => 101,
            ChainId::SolanaDevnet => 103,
            ChainId::Custom(id) => *id,
        }
    }

    pub fn display_name(&self) -> &'static str {
        match self {
            ChainId::BaseMainnet => "Base",
            ChainId::BaseSepolia => "Base",
            ChainId::ArbitrumSepolia => "Arbitrum",
            ChainId::OptimismSepolia => "Optimism",
            ChainId::EthereumSepolia => "Ethereum",
            ChainId::EthereumMainnet => "Ethereum",
            ChainId::SolanaMainnet => "Solana",
            ChainId::SolanaDevnet => "Solana Devnet",
            ChainId::Custom(_) => "Custom EVM",
        }
    }

    pub fn default_explorer(&self) -> &'static str {
        crate::config::networks::explorer_base_url(*self)
    }

    pub fn is_solana(&self) -> bool {
        matches!(self, ChainId::SolanaMainnet | ChainId::SolanaDevnet)
    }

    pub fn is_evm(&self) -> bool {
        !self.is_solana()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OnChainHtlcEvent {
    pub contract_id: [u8; 32],
    pub hash160: [u8; 20],
    pub sender: String,
    pub receiver: String,
    pub amount: u64,
    pub timelock: u64,
    pub tx_hash: String,
    pub chain_id: ChainId,
}

#[derive(Debug)]
pub enum ChainError {
    RpcError(ChainId, String),
    ContractError(String),
    NetworkError(String),
}

impl fmt::Display for ChainError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ChainError::RpcError(cid, msg) => write!(f, "RPC error on chain {cid:?}: {msg}"),
            ChainError::ContractError(msg) => write!(f, "Contract error: {msg}"),
            ChainError::NetworkError(msg) => write!(f, "Network connection failed: {msg}"),
        }
    }
}

impl std::error::Error for ChainError {}
