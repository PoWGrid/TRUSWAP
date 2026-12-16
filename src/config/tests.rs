use super::constants::{
    BASE_MAINNET_FALLBACK_RPCS, BASE_MAINNET_RPC, BASE_MAINNET_USDC, BASE_SEPOLIA_FALLBACK_RPCS,
    BASE_SEPOLIA_HTLC, BASE_SEPOLIA_RPC, BASE_SEPOLIA_USDC, DEFAULT_RELAY_NODE_URL,
    SOLANA_DEVNET_FALLBACK_RPCS, SOLANA_DEVNET_RPC, SOLANA_MAINNET_FALLBACK_RPCS,
    SOLANA_MAINNET_RPC, resolve_solana_endpoints,
};
use super::types::{Config, RelayMode};

#[test]
fn test_default_config_is_base_mainnet() {
    let cfg = Config::parse_from_args(vec!["truswap"]);
    assert!(!cfg.is_testnet);
    assert_eq!(cfg.chain_id(), crate::chains::types::ChainId::BaseMainnet);
    assert_eq!(cfg.chain_id().as_u64(), 8453);
    assert_eq!(cfg.network_name(), "Base");
    assert_eq!(cfg.explorer_url(), "https://basescan.org");
    assert_eq!(cfg.base_usdc_contract, BASE_MAINNET_USDC);
    assert_eq!(cfg.base_rpc_url, BASE_MAINNET_RPC);
    assert_eq!(cfg.relay_node_url, DEFAULT_RELAY_NODE_URL);
}

#[test]
fn test_flag_testnet_switches_to_sepolia() {
    let cfg = Config::parse_from_args(vec!["truswap", "--testnet"]);
    assert!(cfg.is_testnet);
    assert_eq!(cfg.chain_id(), crate::chains::types::ChainId::BaseSepolia);
    assert_eq!(cfg.chain_id().as_u64(), 84532);
    assert_eq!(cfg.network_name(), "Base");
    assert_eq!(cfg.explorer_url(), "https://sepolia.basescan.org");
    assert_eq!(cfg.base_usdc_contract, BASE_SEPOLIA_USDC);
    assert_eq!(cfg.base_htlc_contract, BASE_SEPOLIA_HTLC);
    assert_eq!(cfg.base_rpc_url, BASE_SEPOLIA_RPC);
}

#[test]
fn test_mainnet_overrides_testnet() {
    let cfg = Config::parse_from_args(vec!["truswap", "--testnet", "--mainnet"]);
    assert!(!cfg.is_testnet);
    assert_eq!(cfg.chain_id().as_u64(), 8453);
    assert_eq!(cfg.base_usdc_contract, BASE_MAINNET_USDC);
}

#[test]
fn test_custom_htlc_and_usdc_flags() {
    let cfg = Config::parse_from_args(vec![
        "truswap",
        "--base-htlc",
        "1111111111111111111111111111111111111111",
        "--base-usdc",
        "0x2222222222222222222222222222222222222222",
    ]);
    assert_eq!(
        cfg.base_htlc_contract,
        "0x1111111111111111111111111111111111111111"
    );
    assert_eq!(
        cfg.base_usdc_contract,
        "0x2222222222222222222222222222222222222222"
    );
}

#[test]
fn test_resync_flag() {
    let cfg = Config::parse_from_args(vec!["truswap", "--resync"]);
    assert!(cfg.resync_from_genesis);
}

#[test]
fn test_relay_flag() {
    let cfg = Config::parse_from_args(vec!["truswap", "--relay"]);
    assert!(cfg.is_relay);
}

#[test]
fn test_fallback_rpcs_selection() {
    let mut cfg = Config::default();
    assert_eq!(cfg.fallback_rpcs(), BASE_MAINNET_FALLBACK_RPCS);
    assert_eq!(cfg.solana_fallback_rpcs(), SOLANA_MAINNET_FALLBACK_RPCS);
    cfg.set_testnet(true);
    assert_eq!(cfg.fallback_rpcs(), BASE_SEPOLIA_FALLBACK_RPCS);
    assert_eq!(cfg.solana_fallback_rpcs(), SOLANA_DEVNET_FALLBACK_RPCS);
}

#[test]
fn test_resolve_solana_endpoints_and_loopback_preservation() {
    let mainnet_eps = resolve_solana_endpoints(SOLANA_MAINNET_RPC, false);
    assert!(mainnet_eps.len() >= 2);
    assert_eq!(mainnet_eps[0], SOLANA_MAINNET_RPC);
    assert!(mainnet_eps.contains(&SOLANA_MAINNET_FALLBACK_RPCS[1].to_string()));

    let devnet_eps = resolve_solana_endpoints(SOLANA_DEVNET_RPC, true);
    assert!(devnet_eps.len() >= 2);
    assert_eq!(devnet_eps[0], SOLANA_DEVNET_RPC);
    assert!(devnet_eps.contains(&SOLANA_DEVNET_FALLBACK_RPCS[1].to_string()));

    // Loopback mock RPCs in unit tests must never append external public mirrors
    let mock_eps = resolve_solana_endpoints("http://127.0.0.1:9", true);
    assert_eq!(mock_eps, vec!["http://127.0.0.1:9".to_string()]);
}

#[test]
fn test_default_relay_node() {
    let cfg = Config::parse_from_args(vec!["truswap"]);
    assert_eq!(cfg.relay_node_url, DEFAULT_RELAY_NODE_URL);
}

#[test]
fn test_custom_relay_node_flag() {
    let cfg = Config::parse_from_args(vec!["truswap", "--relay-node", "127.0.0.1:9090"]);
    assert_eq!(cfg.relay_node_url, "ws://127.0.0.1:9090/orderbook");

    let cfg2 = Config::parse_from_args(vec![
        "truswap",
        "--relay-url",
        "wss://custom.relay.io/mesh",
    ]);
    assert_eq!(cfg2.relay_node_url, "wss://custom.relay.io/mesh");
}

#[test]
fn test_networks_explorer_url_generators() {
    use crate::chains::types::ChainId;
    use crate::config::networks::{explorer_address_url, explorer_tx_url, explorer_token_url};

    let base_addr = "0x4D493a165A1d002a521BD1FC77c4088C785Daf8e";
    assert_eq!(
        explorer_address_url(ChainId::BaseMainnet, base_addr),
        "https://basescan.org/address/0x4D493a165A1d002a521BD1FC77c4088C785Daf8e"
    );

    let sol_addr = "3JF3sEqM796hk5WFqA6EtmEwJQ9quALszsfJyvXNQKy3";
    assert_eq!(
        explorer_address_url(ChainId::SolanaMainnet, sol_addr),
        "https://explorer.solana.com/address/3JF3sEqM796hk5WFqA6EtmEwJQ9quALszsfJyvXNQKy3"
    );
    assert_eq!(
        explorer_address_url(ChainId::SolanaDevnet, sol_addr),
        "https://explorer.solana.com/address/3JF3sEqM796hk5WFqA6EtmEwJQ9quALszsfJyvXNQKy3?cluster=devnet"
    );

    let sol_tx = "5eK9b...dummy";
    assert_eq!(
        explorer_tx_url(ChainId::SolanaMainnet, sol_tx),
        "https://explorer.solana.com/tx/5eK9b...dummy"
    );
    assert_eq!(
        explorer_tx_url(ChainId::SolanaDevnet, sol_tx),
        "https://explorer.solana.com/tx/5eK9b...dummy?cluster=devnet"
    );

    let base_tx = "0xabcdef123456";
    assert_eq!(
        explorer_tx_url(ChainId::BaseSepolia, base_tx),
        "https://sepolia.basescan.org/tx/0xabcdef123456"
    );

    let usdc_mint = "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU";
    assert_eq!(
        explorer_token_url(ChainId::SolanaDevnet, usdc_mint),
        "https://explorer.solana.com/address/4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU?cluster=devnet"
    );
}

#[test]
fn test_late_testnet_flag_preserves_custom_rpc_override() {
    let custom_rpc = "https://custom-sepolia.example.invalid";
    let cfg = Config::parse_from_args(vec![
        "truswap",
        "--base-rpc",
        custom_rpc,
        "--testnet",
    ]);
    assert!(cfg.is_testnet);
    assert_eq!(cfg.base_rpc_url, custom_rpc);
}

#[test]
fn test_relay_mode_flags_and_aliases() {
    assert_eq!(Config::parse_from_args(vec!["truswap"]).relay_mode, RelayMode::Blazing);
    let std_cfg = Config::parse_from_args(vec!["truswap", "--standard"]);
    assert_eq!(std_cfg.relay_mode, RelayMode::Blazing);
    assert_eq!(std_cfg.max_relay_clients, 5_000);

    let hi_cfg = Config::parse_from_args(vec!["truswap", "--highload"]);
    assert_eq!(hi_cfg.relay_mode, RelayMode::UltraBlazing);
    assert_eq!(hi_cfg.max_relay_clients, 100_000);

    let mode_hi = Config::parse_from_args(vec!["truswap", "--mode", "highload"]);
    assert_eq!(mode_hi.relay_mode, RelayMode::UltraBlazing);

    let mode_std = Config::parse_from_args(vec!["truswap", "--mode", "standard"]);
    assert_eq!(mode_std.relay_mode, RelayMode::Blazing);

    // Legacy CLI flags remain accepted for existing systemd units
    assert_eq!(Config::parse_from_args(vec!["truswap", "--blazing"]).relay_mode, RelayMode::Blazing);
    assert_eq!(Config::parse_from_args(vec!["truswap", "--ultrablazing"]).relay_mode, RelayMode::UltraBlazing);
    assert_eq!(Config::parse_from_args(vec!["truswap", "--mode", "ultrablazing"]).relay_mode, RelayMode::UltraBlazing);
}

#[test]
fn test_normalize_relay_url_defaults_wss_for_remote_hosts() {
    use super::constants::{normalize_eth_address, normalize_relay_url};
    assert_eq!(
        normalize_relay_url("tru.powgrid.xyz"),
        "wss://tru.powgrid.xyz/orderbook"
    );
    assert_eq!(
        normalize_relay_url("localhost:8899"),
        "ws://localhost:8899/orderbook"
    );
    assert_eq!(
        normalize_eth_address(" 0xAbCdEF012345678901234567890123456789AbCd "),
        "0xabcdef012345678901234567890123456789abcd"
    );
}

