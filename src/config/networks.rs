// Centralized Networks, Contracts & Endpoints Configuration
// Defines all official on-chain contracts, SBF programs, RPCs, WSS, and explorers in one place.

use crate::chains::types::ChainId;

// --- Base (Ethereum L2) Mainnet (Chain ID 8453) ---
pub const BASE_MAINNET_CHAIN_ID: u64 = 8453;
pub const BASE_MAINNET_NAME: &str = "Base";
pub const BASE_MAINNET_RPC: &str = "https://mainnet.base.org";
pub const BASE_MAINNET_WSS: &str = "wss://mainnet.base.org";
pub const BASE_MAINNET_EXPLORER: &str = "https://basescan.org";
pub const BASE_MAINNET_USDC: &str = "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913"; // Circle Official USDC Base Mainnet
pub const BASE_MAINNET_HTLC_DEFAULT: &str = "0x4D493a165A1d002a521BD1FC77c4088C785Daf8e";

pub const BASE_MAINNET_FALLBACK_RPCS: &[&str] = &[
    "https://mainnet.base.org",
    "https://base-rpc.publicnode.com",
    "https://1rpc.io/base",
    "https://base.llamarpc.com",
    "https://base.meowrpc.com",
    "https://base.drpc.org",
];

// --- Base Sepolia Testnet (Chain ID 84532) ---
pub const BASE_SEPOLIA_CHAIN_ID: u64 = 84532;
pub const BASE_SEPOLIA_NAME: &str = "Base Sepolia";
pub const BASE_SEPOLIA_RPC: &str = "https://sepolia.base.org";
pub const BASE_SEPOLIA_WSS: &str = "wss://sepolia.base.org";
pub const BASE_SEPOLIA_EXPLORER: &str = "https://sepolia.basescan.org";
pub const BASE_SEPOLIA_USDC: &str = "0x036CbD53842c5426634e7929541eC2318f3dCF7e";
pub const BASE_SEPOLIA_HTLC: &str = "0xdEfC528f26aD607ed65CcF24149CA72FA074b6a4";

pub const BASE_SEPOLIA_FALLBACK_RPCS: &[&str] = &[
    "https://sepolia.base.org",
    "https://base-sepolia-rpc.publicnode.com",
    "https://gateway.tenderly.co/public/base-sepolia",
    "https://base-sepolia.blockpi.network/v1/rpc/public",
];

// --- Solana Mainnet (Chain ID 101) ---
pub const SOLANA_MAINNET_CHAIN_ID: u64 = 101;
pub const SOLANA_MAINNET_NAME: &str = "Solana";
pub const SOLANA_MAINNET_RPC: &str = "https://api.mainnet-beta.solana.com";
pub const SOLANA_MAINNET_EXPLORER: &str = "https://explorer.solana.com";
pub const SOLANA_MAINNET_SOLSCAN: &str = "https://solscan.io";
pub const SOLANA_MAINNET_USDC: &str = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v";
pub const SOLANA_MAINNET_HTLC_DEFAULT: &str = "Ei25k7xHyc21E5XffxvHpiJHNdwaiXF4TEpnVZv6EjKt";

pub const SOLANA_MAINNET_FALLBACK_RPCS: &[&str] = &[
    "https://api.mainnet-beta.solana.com",
    "https://solana-rpc.publicnode.com",
    "https://api.mainnet.solana.com",
    "https://solana.publicnode.com",
];

// --- Solana Devnet (Chain ID 103) ---
pub const SOLANA_DEVNET_CHAIN_ID: u64 = 103;
pub const SOLANA_DEVNET_NAME: &str = "Solana Devnet";
pub const SOLANA_DEVNET_RPC: &str = "https://api.devnet.solana.com";
pub const SOLANA_DEVNET_EXPLORER: &str = "https://explorer.solana.com/?cluster=devnet";
pub const SOLANA_DEVNET_SOLSCAN: &str = "https://solscan.io?cluster=devnet";
pub const SOLANA_DEVNET_USDC: &str = "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU";
pub const SOLANA_DEVNET_HTLC_DEFAULT: &str = "Ei25k7xHyc21E5XffxvHpiJHNdwaiXF4TEpnVZv6EjKt";

pub const SOLANA_DEVNET_FALLBACK_RPCS: &[&str] = &[
    "https://api.devnet.solana.com",
    "https://solana-devnet.api.onfinality.io/public",
];

/// Returns true for official Base RPC endpoints for the specified network (or either network via `is_official_base_rpc`).
/// Localhost, test mocks, and custom user RPC URLs return false so requests never leak to public third parties.
pub fn is_official_base_rpc_for_network(endpoint: &str, is_testnet: bool) -> bool {
    let normalized = endpoint.trim().trim_end_matches('/');
    if normalized.is_empty() || is_local_or_mock_rpc(normalized) {
        return false;
    }
    if is_testnet {
        normalized.eq_ignore_ascii_case(BASE_SEPOLIA_RPC.trim_end_matches('/'))
            || BASE_SEPOLIA_FALLBACK_RPCS
                .iter()
                .any(|fb| normalized.eq_ignore_ascii_case(fb.trim_end_matches('/')))
    } else {
        normalized.eq_ignore_ascii_case(BASE_MAINNET_RPC.trim_end_matches('/'))
            || BASE_MAINNET_FALLBACK_RPCS
                .iter()
                .any(|fb| normalized.eq_ignore_ascii_case(fb.trim_end_matches('/')))
    }
}

/// Returns true for official Base Mainnet/Sepolia RPC endpoints eligible for public fallback rotation.
pub fn is_official_base_rpc(endpoint: &str) -> bool {
    is_official_base_rpc_for_network(endpoint, false)
        || is_official_base_rpc_for_network(endpoint, true)
}

/// Returns true for official Solana RPC endpoints eligible for public cluster fallback rotation.
pub fn is_official_solana_rpc(endpoint: &str, is_testnet: bool) -> bool {
    let normalized = endpoint.trim().trim_end_matches('/');
    if normalized.is_empty() || is_local_or_mock_rpc(normalized) {
        return false;
    }
    if is_testnet {
        normalized.eq_ignore_ascii_case(SOLANA_DEVNET_RPC.trim_end_matches('/'))
            || SOLANA_DEVNET_FALLBACK_RPCS
                .iter()
                .any(|fb| normalized.eq_ignore_ascii_case(fb.trim_end_matches('/')))
    } else {
        normalized.eq_ignore_ascii_case(SOLANA_MAINNET_RPC.trim_end_matches('/'))
            || SOLANA_MAINNET_FALLBACK_RPCS
                .iter()
                .any(|fb| normalized.eq_ignore_ascii_case(fb.trim_end_matches('/')))
    }
}

/// Returns true for local/synthetic test RPC endpoints so tests don't leak to public clusters.
pub fn is_local_or_mock_rpc(endpoint: &str) -> bool {
    let lower = endpoint.trim().to_ascii_lowercase();
    lower.contains("127.0.0.1")
        || lower.contains("localhost")
        || lower.contains("[::1]")
        || lower.contains(".invalid")
}

/// Builds a deduplicated list of Solana JSON-RPC endpoints (primary first, followed by cluster fallbacks
/// only when all configured endpoints are official public cluster URLs).
pub fn resolve_solana_endpoints(primary_rpc: &str, is_testnet: bool) -> Vec<String> {
    let mut endpoints: Vec<String> = primary_rpc
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if endpoints.is_empty() {
        endpoints.push(if is_testnet { SOLANA_DEVNET_RPC } else { SOLANA_MAINNET_RPC }.to_string());
    }
    if endpoints.iter().any(|ep| is_local_or_mock_rpc(ep))
        || !endpoints.iter().all(|ep| is_official_solana_rpc(ep, is_testnet))
    {
        return endpoints;
    }
    let fallbacks = if is_testnet {
        SOLANA_DEVNET_FALLBACK_RPCS
    } else {
        SOLANA_MAINNET_FALLBACK_RPCS
    };
    for fb in fallbacks {
        if !endpoints.iter().any(|existing| existing == fb) {
            endpoints.push((*fb).to_string());
        }
    }
    endpoints
}

// --- Relay Network ---
pub const DEFAULT_RELAY_NODE_URL: &str = "wss://tru.powgrid.xyz/orderbook";

// --- TRU Proof-of-Work Network ---
pub const DEFAULT_TRU_P2P_PORT: u16 = 21833;
pub const DEFAULT_TRU_SEEDS: &[&str] = &[
    "137.184.68.43:21833",
    "193.181.216.10:21833",
];

// --- Explorer URL Generators ---
pub fn explorer_base_url(chain: ChainId) -> &'static str {
    match chain {
        ChainId::BaseMainnet => BASE_MAINNET_EXPLORER,
        ChainId::BaseSepolia => BASE_SEPOLIA_EXPLORER,
        ChainId::ArbitrumSepolia => "https://sepolia.arbiscan.io",
        ChainId::OptimismSepolia => "https://sepolia-optimism.etherscan.io",
        ChainId::EthereumSepolia => "https://sepolia.etherscan.io",
        ChainId::EthereumMainnet => "https://etherscan.io",
        ChainId::SolanaMainnet => SOLANA_MAINNET_EXPLORER,
        ChainId::SolanaDevnet => SOLANA_DEVNET_EXPLORER,
        ChainId::Custom(_) => BASE_MAINNET_EXPLORER,
    }
}

pub fn explorer_address_url(chain: ChainId, address: &str) -> String {
    let clean = address.trim();
    match chain {
        ChainId::SolanaMainnet => format!("{}/address/{}", SOLANA_MAINNET_EXPLORER, clean),
        ChainId::SolanaDevnet => format!("https://explorer.solana.com/address/{}?cluster=devnet", clean),
        _ => format!("{}/address/{}", explorer_base_url(chain), clean),
    }
}

pub fn explorer_tx_url(chain: ChainId, tx_hash: &str) -> String {
    let clean = tx_hash.trim();
    match chain {
        ChainId::SolanaMainnet => format!("{}/tx/{}", SOLANA_MAINNET_EXPLORER, clean),
        ChainId::SolanaDevnet => format!("https://explorer.solana.com/tx/{}?cluster=devnet", clean),
        _ => format!("{}/tx/{}", explorer_base_url(chain), clean),
    }
}

pub fn explorer_token_url(chain: ChainId, token: &str) -> String {
    let clean = token.trim();
    match chain {
        ChainId::SolanaMainnet => format!("{}/address/{}", SOLANA_MAINNET_EXPLORER, clean),
        ChainId::SolanaDevnet => format!("https://explorer.solana.com/address/{}?cluster=devnet", clean),
        _ => format!("{}/token/{}", explorer_base_url(chain), clean),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_official_base_rpc_gates_custom_and_local_rpcs() {
        assert!(is_official_base_rpc(BASE_MAINNET_RPC));
        assert!(is_official_base_rpc("https://mainnet.base.org/"));
        assert!(is_official_base_rpc("https://base-rpc.publicnode.com"));
        assert!(is_official_base_rpc(BASE_SEPOLIA_RPC));
        assert!(!is_official_base_rpc("http://127.0.0.1:8545"));
        assert!(!is_official_base_rpc("https://custom-private-rpc.example.com/v2/key"));
        assert!(!is_official_base_rpc(""));
    }
}

