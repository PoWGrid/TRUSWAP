use std::path::PathBuf;

use super::constants::{normalize_eth_address, normalize_relay_url};
use super::types::{Config, RelayMode};

impl Config {
    pub fn parse() -> Self {
        Self::parse_from_args(std::env::args())
    }

    pub fn parse_from_args<I, T>(args: I) -> Self
    where
        I: IntoIterator<Item = T>,
        T: Into<String>,
    {
        let mut cfg = Self::default();

        let args: Vec<String> = args.into_iter().map(Into::into).collect();
        for a in args.iter().skip(1) {
            match a.as_str() {
                "-h" | "--help" => {
                    println!(
                        "TRUSWAP v{} — Cross-Chain Atomic Swap Node & Relay\n\n\
Usage: truswap [OPTIONS]\n\n\
Options:\n\
  --mainnet                    Use Mainnet chains (TRU, Base 8453, Solana 101) [default]\n\
  --testnet                    Use Testnet chains (Base Sepolia 84532, Solana Devnet 103)\n\
  --relay, --truswap-relay     Run stateless WSS orderbook relay + /explorer\n\
  --standard, --blazing        Relay preset: 5s HTTP watcher polling, max 5,000 clients\n\
  --highload, --ultrablazing   Relay preset: upstream WSS watchers, max 100,000 clients\n\
  --mode <standard|highload>   Explicit relay mode preset (also accepts blazing/ultrablazing)\n\
  --bind, --relay-bind <ADDR>  HTTP/WS bind address (default: 127.0.0.1:8899)\n\
  --relay-url, --relay-node U  Upstream relay WSS URL/host\n\
  --data-dir <PATH>            Vault and chain cache directory\n\
  --resync                     Clear cached TRU chain files and resync from genesis\n\
  --tru-seeds <H1,H2>          Comma-separated TRU P2P seed hosts\n\
  --base-rpc <URL>             Override Base JSON-RPC endpoint\n\
  --base-wss <URL>             Override Base WSS endpoint\n\
  --base-htlc, --htlc <ADDR>   Override BaseHTLC contract address\n\
  --base-usdc, --usdc <ADDR>   Override Base USDC token address\n\
  --solana-rpc <URL>           Override Solana JSON-RPC endpoint\n\
  --solana-htlc <ID>           Override Solana HTLC program ID\n\
  --solana-usdc <MINT>         Override Solana USDC SPL mint\n\
  --max-clients <N>            Override max relay WebSocket clients\n\
  --min-eth-gas <ETH>          Minimum Base ETH threshold for relay balance checks\n\
  -V, --version                Print version and exit\n\
  -h, --help                   Print this help message and exit",
                        env!("CARGO_PKG_VERSION")
                    );
                    std::process::exit(0);
                }
                "-V" | "--version" => {
                    println!("truswap v{}", env!("CARGO_PKG_VERSION"));
                    std::process::exit(0);
                }
                _ => {}
            }
        }
        let mut use_testnet = std::env::var("TRUSWAP_TESTNET")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        for a in &args {
            match a.as_str() {
                "--testnet" => use_testnet = true,
                "--mainnet" => use_testnet = false,
                _ => {}
            }
        }

        if use_testnet {
            cfg.set_testnet(true);
        }

        let env_non_empty = |key: &str| -> Option<String> {
            std::env::var(key)
                .ok()
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };

        if let Some(v) = env_non_empty("BIND_ADDR") {
            cfg.bind_addr = v;
        }
        if let Some(v) = env_non_empty("TRU_SEEDS") {
            let parsed: Vec<String> = v
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if !parsed.is_empty() {
                cfg.tru_seeds = parsed;
            }
        }
        if let Some(v) = env_non_empty("BASE_RPC_URL") {
            cfg.base_rpc_url = v;
        }
        if let Some(v) = env_non_empty("BASE_WSS_URL") {
            cfg.base_wss_url = v;
        }
        if let Some(v) = env_non_empty("BASE_HTLC_CONTRACT") {
            cfg.base_htlc_contract = normalize_eth_address(&v);
        }
        if let Some(v) = env_non_empty("BASE_USDC_CONTRACT") {
            cfg.base_usdc_contract = normalize_eth_address(&v);
        }
        if let Some(v) = env_non_empty("SOLANA_RPC_URL") {
            cfg.solana_rpc_url = v;
        }
        if let Some(v) = env_non_empty("SOLANA_HTLC_PROGRAM_ID") {
            cfg.solana_htlc_program_id = v;
        }
        if let Some(v) = env_non_empty("SOLANA_USDC_MINT") {
            cfg.solana_usdc_mint = v;
        }
        if let Some(v) = env_non_empty("DATA_DIR") {
            cfg.data_dir = PathBuf::from(v);
        }
        if let Ok(v) = std::env::var("TRUSWAP_RELAY") {
            cfg.is_relay = v == "1" || v.eq_ignore_ascii_case("true");
        }
        if let Some(v) = env_non_empty("TRUSWAP_RELAY_NODE") {
            cfg.relay_node_url = normalize_relay_url(&v);
        }
        if let Some(v) = env_non_empty("RELAY_NODE_URL") {
            cfg.relay_node_url = normalize_relay_url(&v);
        }
        if let Some(v) = env_non_empty("RELAY_MODE") {
            if v.eq_ignore_ascii_case("ultrablazing") || v.eq_ignore_ascii_case("highload") {
                cfg.relay_mode = RelayMode::UltraBlazing;
                cfg.max_relay_clients = 100_000;
            } else {
                cfg.relay_mode = RelayMode::Blazing;
                cfg.max_relay_clients = 5_000;
            }
        }

        if let Ok(v) = std::env::var("RESYNC") {
            cfg.resync_from_genesis = v == "1" || v.eq_ignore_ascii_case("true");
        }

        let mut i = 1;
        let mut max_clients_overridden = false;
        while i < args.len() {
            match args[i].as_str() {
                "--testnet" | "--mainnet" => {}
                "--resync" => {
                    cfg.resync_from_genesis = true;
                }
                "--relay" | "--truswap-relay" => {
                    cfg.is_relay = true;
                }
                "--relay-node" | "--relay-url" => {
                    if i + 1 < args.len() {
                        i += 1;
                        cfg.relay_node_url = normalize_relay_url(&args[i]);
                    } else {
                        eprintln!("Error: argument '{}' requires a value", args[i]);
                        std::process::exit(1);
                    }
                }
                "--ultrablazing" | "--highload" => {
                    cfg.relay_mode = RelayMode::UltraBlazing;
                    if !max_clients_overridden {
                        cfg.max_relay_clients = 100_000;
                    }
                }
                "--blazing" | "--standard" => {
                    cfg.relay_mode = RelayMode::Blazing;
                    if !max_clients_overridden {
                        cfg.max_relay_clients = 5_000;
                    }
                }
                "--mode" => {
                    if i + 1 < args.len() {
                        i += 1;
                        if args[i].eq_ignore_ascii_case("ultrablazing")
                            || args[i].eq_ignore_ascii_case("highload")
                        {
                            cfg.relay_mode = RelayMode::UltraBlazing;
                            if !max_clients_overridden {
                                cfg.max_relay_clients = 100_000;
                            }
                        } else if args[i].eq_ignore_ascii_case("blazing")
                            || args[i].eq_ignore_ascii_case("standard")
                        {
                            cfg.relay_mode = RelayMode::Blazing;
                            if !max_clients_overridden {
                                cfg.max_relay_clients = 5_000;
                            }
                        } else {
                            eprintln!(
                                "Error: invalid '--mode' value '{}' (expected standard or highload)",
                                args[i]
                            );
                            std::process::exit(1);
                        }
                    } else {
                        eprintln!("Error: argument '--mode' requires a value (standard or highload)");
                        std::process::exit(1);
                    }
                }
                "--relay-bind" | "--bind" => {
                    if i + 1 < args.len() {
                        i += 1;
                        cfg.bind_addr = args[i].clone();
                    } else {
                        eprintln!("Error: argument '{}' requires a value", args[i]);
                        std::process::exit(1);
                    }
                }
                "--base-rpc" => {
                    if i + 1 < args.len() {
                        i += 1;
                        cfg.base_rpc_url = args[i].clone();
                    } else {
                        eprintln!("Error: argument '--base-rpc' requires a value");
                        std::process::exit(1);
                    }
                }
                "--base-wss" => {
                    if i + 1 < args.len() {
                        i += 1;
                        cfg.base_wss_url = args[i].clone();
                    } else {
                        eprintln!("Error: argument '--base-wss' requires a value");
                        std::process::exit(1);
                    }
                }
                "--base-htlc" | "--htlc" => {
                    if i + 1 < args.len() {
                        i += 1;
                        cfg.base_htlc_contract = normalize_eth_address(&args[i]);
                    } else {
                        eprintln!("Error: argument '{}' requires a contract address", args[i]);
                        std::process::exit(1);
                    }
                }
                "--base-usdc" | "--usdc" => {
                    if i + 1 < args.len() {
                        i += 1;
                        cfg.base_usdc_contract = normalize_eth_address(&args[i]);
                    } else {
                        eprintln!("Error: argument '{}' requires a contract address", args[i]);
                        std::process::exit(1);
                    }
                }
                "--solana-rpc" => {
                    if i + 1 < args.len() {
                        i += 1;
                        cfg.solana_rpc_url = args[i].clone();
                    } else {
                        eprintln!("Error: argument '--solana-rpc' requires a value");
                        std::process::exit(1);
                    }
                }
                "--solana-htlc" => {
                    if i + 1 < args.len() {
                        i += 1;
                        cfg.solana_htlc_program_id = args[i].clone();
                    } else {
                        eprintln!("Error: argument '--solana-htlc' requires a program id");
                        std::process::exit(1);
                    }
                }
                "--solana-usdc" => {
                    if i + 1 < args.len() {
                        i += 1;
                        cfg.solana_usdc_mint = args[i].clone();
                    } else {
                        eprintln!("Error: argument '--solana-usdc' requires a mint address");
                        std::process::exit(1);
                    }
                }
                "--max-clients" => {
                    if i + 1 < args.len() {
                        i += 1;
                        match args[i].parse::<usize>() {
                            Ok(num) if num > 0 => {
                                cfg.max_relay_clients = num;
                                max_clients_overridden = true;
                            }
                            _ => {
                                eprintln!(
                                    "Error: invalid '--max-clients' value '{}' (expected positive integer)",
                                    args[i]
                                );
                                std::process::exit(1);
                            }
                        }
                    } else {
                        eprintln!("Error: argument '--max-clients' requires a number");
                        std::process::exit(1);
                    }
                }
                "--min-eth-gas" => {
                    if i + 1 < args.len() {
                        i += 1;
                        match args[i].parse::<f64>() {
                            Ok(num) if num.is_finite() && num >= 0.0 => {
                                cfg.min_eth_gas = num;
                            }
                            _ => {
                                eprintln!(
                                    "Error: invalid '--min-eth-gas' value '{}' (expected non-negative finite number)",
                                    args[i]
                                );
                                std::process::exit(1);
                            }
                        }
                    } else {
                        eprintln!("Error: argument '--min-eth-gas' requires a number");
                        std::process::exit(1);
                    }
                }
                "--data-dir" => {
                    if i + 1 < args.len() {
                        i += 1;
                        cfg.data_dir = PathBuf::from(&args[i]);
                    } else {
                        eprintln!("Error: argument '--data-dir' requires a path");
                        std::process::exit(1);
                    }
                }
                "--tru-seeds" => {
                    if i + 1 < args.len() {
                        i += 1;
                        cfg.tru_seeds = args[i]
                            .split(',')
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty())
                            .collect();
                    } else {
                        eprintln!("Error: argument '--tru-seeds' requires seed hosts");
                        std::process::exit(1);
                    }
                }
                unknown => {
                    eprintln!(
                        "Error: unknown argument '{}' (run with --help for usage)",
                        unknown
                    );
                    std::process::exit(1);
                }
            }
            i += 1;
        }

        cfg
    }

    pub fn from_env() -> Self {
        Self::parse()
    }
}

