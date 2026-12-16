use std::sync::Arc;
use tokio::sync::broadcast;
use crate::config::Config;
use crate::tui::TuiManager;
use crate::{api, chains, relay, swap, tru_p2p, wallet};
use super::tasks::spawn_background_tasks;

pub async fn run_node_with_listener(
    config: Config,
    listener: tokio::net::TcpListener,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    crate::core::security::init_process_security();
    let filter = std::env::var("RUST_LOG").unwrap_or_else(|_| "info,truswap=info".to_string());
    if config.is_relay {
        let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
        relay::run_relay_service_with_listener(config, listener).await?;
        return Ok(());
    }

    use std::io::IsTerminal;
    if !std::io::stdout().is_terminal() {
        let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
    }

    let local_addr = listener
        .local_addr()
        .map(|a| a.to_string())
        .unwrap_or_else(|_| config.bind_addr.clone());
    let session_token = hex::encode(rand::random::<[u8; 32]>());
    let launch_token = config
        .launch_token
        .clone()
        .unwrap_or_else(|| hex::encode(rand::random::<[u8; 16]>()));
    let ui_url = if !cfg!(target_os = "android") && !launch_token.is_empty() {
        format!("http://{}/?init_token={}", local_addr, launch_token)
    } else {
        format!("http://{}", local_addr)
    };
    if !cfg!(target_os = "android") && !std::io::stdout().is_terminal() {
        println!("TRUSWAP Web UI (single-use boot link): {}", ui_url);
    }

    crate::api::routes::set_startup_status(
        "init_enclave",
        12,
        "Initializing Sovereign Enclave & Storage...",
        false,
    );

    let orderbook = Arc::new(swap::orderbook::Orderbook::new());

    // Initialize TRU P2P Client with compressed peers.dat persistence
    let tru_p2p = Arc::new(tru_p2p::TruP2PNode::new_with_data_dir(
        config.tru_seeds.clone(),
        Some(config.data_dir.clone()),
    ));
    tru_p2p.clone().start();

    // Encrypted and compressed binary storage for TRU wallet and atomic swap preimages
    let vault_raw = wallet::keystore::EncryptedVault::open(&config.data_dir)
        .map_err(|e| format!("Failed to initialize encrypted vault: {}", e))?;
    let vault = Arc::new(tokio::sync::Mutex::new(vault_raw));

    crate::api::routes::set_startup_status(
        "keystore",
        22,
        "Unlocking Encrypted Multi-Chain Vault...",
        false,
    );

    // TRU Client
    let tru_client = Arc::new(wallet::vault::TruLiteClient::new(
        tru_p2p.clone(),
        vault.clone(),
    ));

    // Get initial vault address from encrypted binary vault
    let initial_vault = tru_client.get_or_create_swap_address().await;
    #[cfg(target_os = "android")]
    crate::android::android_log(&format!("Runner: initial_vault={}", initial_vault));

    // Initialize TUI in alternate screen buffer
    let tui = Arc::new(TuiManager::new(
        ui_url.clone(),
        config.base_htlc_contract.clone(),
        initial_vault.clone(),
        config.network_name().to_string(),
    ));

    tui.log("TRUSWAP initializing...".to_string()).await;
    tui.log(format!("TRU P2P: seeds {:?}", config.tru_seeds))
        .await;
    tui.log(format!(
        "{} HTLC: {}",
        config.network_name(),
        config.base_htlc_contract
    ))
    .await;
    tui.log(format!(
        "Vault initialized at {:?}",
        config.data_dir.join("vault.dat")
    ))
    .await;

    let (tx_events, rx_events) = broadcast::channel(100);

    let watcher = Arc::new(chains::evm::EvmWatcher::new(
        config.chain_id(),
        config.base_rpc_url.clone(),
        config.base_htlc_contract.clone(),
        tx_events.clone(),
    ));

    crate::api::routes::set_startup_status(
        "watchers",
        30,
        "Initializing Base EVM & Solana Watchers...",
        false,
    );

    // Initialize Autonomous Swap Engine
    let swap_engine = Arc::new(swap::engine::SwapEngine::new(
        vault.clone(),
        tru_client.clone(),
        orderbook.clone(),
        tui.clone(),
    ));
    swap_engine.set_relay_domain(crate::relay::crypto::config_relay_domain(&config)).await;

    // Initialize Headless EVM Signer for Base Wallet
    let base_priv_opt = {
        let mut v = vault.lock().await;
        v.get_base_priv_key().ok()
    };
    if let Some(base_priv) = base_priv_opt {
        match crate::chains::evm::EvmSigner::new(
            base_priv,
            config.chain_id().as_u64(),
            config.base_rpc_url.clone(),
            config.base_htlc_contract.clone(),
            config.base_usdc_contract.clone(),
        ) {
            Ok(signer) => {
                let evm_signer = Arc::new(signer);
                swap_engine.set_evm_signer(evm_signer.clone()).await;
                tui.log(format!(
                    "{} Vault active: {}",
                    config.network_name(),
                    evm_signer.address()
                ))
                .await;
            }
            Err(e) => {
                tui.log(format!(
                    "Failed to initialize {} Vault: {}",
                    config.network_name(),
                    e
                ))
                .await;
            }
        }
    }

    // Spawn watcher background polling loop (orders + claimed preimages)
    watcher
        .start_background_polling(orderbook.clone(), swap_engine.clone())
        .await;
    tui.log(format!(
        "{} on-chain HTLC watcher loop started (Auto-Claim enabled)",
        config.network_name()
    ))
    .await;

    // Initialize and start Solana HTLC watcher
    let (sol_tx_events, _) = broadcast::channel(100);
    let solana_chain_id = if config.is_testnet {
        chains::types::ChainId::SolanaDevnet
    } else {
        chains::types::ChainId::SolanaMainnet
    };
    let solana_watcher = Arc::new(chains::solana::SolanaWatcher::new(
        solana_chain_id,
        config.solana_rpc_url.clone(),
        config.solana_htlc_program_id.clone(),
        config.solana_usdc_mint.clone(),
        sol_tx_events,
    ));
    swap_engine
        .set_solana_watcher(solana_watcher.clone())
        .await;
    solana_watcher
        .clone()
        .start_background_polling(orderbook.clone(), swap_engine.clone())
        .await;
    tui.log(format!(
        "Solana HTLC watcher loop started ({})",
        config.solana_htlc_program_id
    ))
    .await;

    let solana_addr_opt = {
        let mut v = vault.lock().await;
        v.get_solana_address().ok()
    };
    if let Some(sol_addr) = solana_addr_opt {
        tui.log(format!("Solana Vault active: {}", sol_addr)).await;
    }

    // Start background safety monitor loop for timeouts & refunds
    swap_engine.clone().start_background_safety_loop().await;

    // UI events broadcast channel for web frontend showcase
    let (ui_events, _) = tokio::sync::broadcast::channel::<serde_json::Value>(512);
    tui.set_ui_events(ui_events.clone()).await;

    // Start background TRUSWAP Orderbook Relay client
    let relay_ws_url = config.relay_node_url.clone();
    tui.log(format!("Orderbook Relay node: {}", relay_ws_url))
        .await;
    crate::api::routes::set_startup_status(
        "relay",
        38,
        "Connecting TRUSWAP Orderbook Relay...",
        false,
    );
    let relay_client = crate::relay::client::RelayClient::start_background(
        relay_ws_url,
        orderbook.clone(),
        swap_engine.clone(),
        tui.clone(),
        ui_events.clone(),
    );

    // Start historical & real-time block scanner (continuous cryptographic SPV verification)
    let block_scanner = Arc::new(tru_p2p::BlockScanner::new_with_data_dir(
        tru_client.p2p_node.clone(),
        orderbook.clone(),
        Some(config.data_dir.clone()),
    ));
    block_scanner.set_data_dir(config.data_dir.clone());
    if config.resync_from_genesis {
        block_scanner.set_resync_from_genesis(true);
    } else {
        block_scanner.set_relay_ws_url(&config.relay_node_url).await;
    }
    block_scanner.set_vault_address(&initial_vault).await;
    swap_engine
        .set_block_scanner(block_scanner.clone())
        .await;
    crate::api::routes::set_startup_status(
        "scanner",
        44,
        "Initializing SPV Block Scanner...",
        false,
    );
    block_scanner.clone().start();
    tui.log("TRU SPV Scanner started (Continuous chain verification)".to_string())
        .await;

    spawn_background_tasks(
        tui.clone(),
        orderbook.clone(),
        rx_events,
        block_scanner.clone(),
        tru_client.clone(),
    );

    let config_arc = Arc::new(config.clone());
    let app_state = api::routes::AppState {
        config: config_arc,
        session_token,
        launch_token,
        launch_token_consumed: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        orderbook,
        tru_client,
        tx_events,
        tui: tui.clone(),
        vault,
        swap_engine,
        block_scanner,
        ui_events,
        relay_client,
        solana_watcher: solana_watcher.clone(),
    };

    let app = api::routes::create_router(app_state);
    tui.log(format!("Web UI listening on http://{}/", local_addr))
        .await;
    #[cfg(target_os = "android")]
    crate::android::android_log(&format!("Runner: axum::serve listening on http://{}", local_addr));

    let shutdown_sig = Arc::new(tokio::sync::Mutex::new("shutdown"));
    let shutdown_sig_tx = shutdown_sig.clone();
    let serve_res = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        let sig = super::tasks::wait_for_shutdown_signal().await;
        *shutdown_sig_tx.lock().await = sig;
    })
    .await;

    TuiManager::restore_terminal();
    if let Err(e) = serve_res {
        eprintln!("Server error: {}", e);
    } else {
        let sig = *shutdown_sig.lock().await;
        println!("\nTRUSWAP stopped cleanly ({}).", sig);
    }
    Ok(())
}
