pub mod base_watcher;
pub mod client;
pub mod crypto;
pub mod protection;
pub mod protocol;
pub mod server;
pub mod solana_watcher;
pub mod state;
pub mod utxo_guard;
pub mod ws_connect;

use std::net::SocketAddr;
use std::sync::Arc;
use tokio::net::TcpListener;
use tracing::info;

use crate::config::{Config, RelayMode};
use crate::relay::base_watcher::BaseWatcher;
use crate::relay::protection::{tune_kernel_limits, ConnectionGuard};
use crate::relay::server::{create_relay_router, RelayServerContext};
use crate::relay::solana_watcher::SolanaWatcher;
use crate::relay::state::HotOrderbookState;
use crate::relay::utxo_guard::UtxoGuard;
use crate::tru_p2p::client::TruP2PNode;

/// Primary entry point for running the high-throughput TRUSwap Relay service
pub async fn run_relay_service(cfg: Config) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let listener = TcpListener::bind(&cfg.bind_addr).await?;
    run_relay_service_with_listener(cfg, listener).await
}

/// Runs the high-throughput TRUSwap Relay service using a pre-bound TCP listener.
pub async fn run_relay_service_with_listener(
    cfg: Config,
    listener: TcpListener,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    // 1. Elevate OS limits (1,048,576 file descriptors on Linux)
    tune_kernel_limits();

    let bound_addr = listener
        .local_addr()
        .map(|a| a.to_string())
        .unwrap_or_else(|_| cfg.bind_addr.clone());

    let mode_str = match cfg.relay_mode {
        RelayMode::Blazing => "Standard (5s Polling)".to_string(),
        RelayMode::UltraBlazing => "Highload (WSS Streaming)".to_string(),
    };

    info!("========================================================");
    info!("   Starting Native TRUSwap Orderbook Relay Service      ");
    info!("   Mode: {}", mode_str);
    info!("   Binding Address: {}", bound_addr);
    info!("   Base RPC: {}", cfg.base_rpc_url);
    info!("   Base WSS: {}", cfg.base_wss_url);
    info!("   Max Client Connections: {}", cfg.max_relay_clients);
    info!("========================================================");

    // 2. Initialize in-memory hot orderbook state + zero-trust SwapRecord backup store
    let orderbook = HotOrderbookState::new();
    let backup_path = cfg.data_dir.join("swap_backups.dat");
    let now_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    match orderbook.backup_store.attach_and_load(backup_path.clone(), now_secs).await {
        Ok(cnt) if cnt > 0 => info!("Loaded {} encrypted E2EE SwapRecord backup(s) from {}", cnt, backup_path.display()),
        Ok(_) => info!("Initialized empty E2EE SwapRecord backup store at {}", backup_path.display()),
        Err(e) => tracing::warn!("Could not load E2EE SwapRecord backups (starting fresh): {}", e),
    }
    let backup_store_for_shutdown = orderbook.backup_store.clone();
    let backup_flush_handle = backup_store_for_shutdown.clone().start_flush_loop();

    // 3. Initialize connection guard with per-IP quotas
    let guard = ConnectionGuard::new(cfg.max_relay_clients);

    // 4. Initialize in-memory TRU UTXO guard & load cached chain (skip cache when resyncing from genesis)
    let utxo_guard = UtxoGuard::new();
    let cache_path = cfg.data_dir.join("tru.dat");
    if !cfg.resync_from_genesis {
        utxo_guard.load_from_cache(&cache_path).await;
    } else {
        info!("[UTXO-GUARD] Skipping tru.dat cache load due to --resync-from-genesis");
    }

    // 5. Start TRU P2P node for real-time live block streams with compressed peers.dat persistence
    let p2p_node = Arc::new(TruP2PNode::new_with_data_dir(cfg.tru_seeds.clone(), Some(cfg.data_dir.clone())));
    let _p2p_handle = p2p_node.clone().start();
    let _utxo_sync_handle = utxo_guard
        .clone()
        .start_p2p_sync(p2p_node.clone(), orderbook.clone());

    // 6. Initialize BlockScanner for real-time Post-Quantum WOTS+ Explorer
    let empty_orderbook = Arc::new(crate::swap::Orderbook::new());
    let block_scanner = Arc::new(crate::tru_p2p::BlockScanner::new_with_data_dir(
        p2p_node.clone(),
        empty_orderbook,
        Some(cfg.data_dir.clone()),
    ));
    block_scanner.set_data_dir(cfg.data_dir.clone());
    block_scanner.enable_batch_export();
    if cfg.resync_from_genesis {
        block_scanner.set_resync_from_genesis(true);
    }
    block_scanner.clone().start();
    orderbook.set_block_scanner(block_scanner.clone()).await;

    // 7. Initialize Base watcher (blazing or ultrablazing)
    let base_watcher = BaseWatcher::new(&cfg);
    let _base_handle = base_watcher.clone().start(orderbook.clone());

    // 7b. Initialize Solana watcher (blazing or ultrablazing)
    let solana_watcher = SolanaWatcher::new(&cfg);
    let _solana_handle = solana_watcher.clone().start(orderbook.clone());

    // 8. Assemble server context and create Axum router
    let ctx = RelayServerContext {
        orderbook: orderbook.clone(),
        guard,
        utxo_guard,
        base_watcher,
        solana_watcher,
        mode_str,
        block_scanner,
    };

    let router = create_relay_router(ctx);

    // 9. Serve incoming WebSocket and HTTP requests on the pre-bound listener
    info!("[RELAY-READY] Relay listening on ws://{}/orderbook", bound_addr);

    let backup_store_for_sig = backup_store_for_shutdown.clone();
    axum::serve(
        listener,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        relay_shutdown_signal().await;
        // Flush immediately on signal so stalled HTTP clients cannot delay backup persistence until SIGKILL.
        let _ = backup_store_for_sig.flush_if_dirty().await;
    })
    .await?;

    backup_flush_handle.abort();
    if let Err(e) = backup_store_for_shutdown.flush_if_dirty().await {
        tracing::warn!("Failed to flush dirty E2EE SwapRecord backups on shutdown: {}", e);
    } else {
        info!("Flushed E2EE SwapRecord backups cleanly before Relay exit");
    }

    Ok(())
}

/// Waits for Ctrl-C (or SIGTERM on Unix) so the Relay flushes state before exiting.
async fn relay_shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sigterm) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sigterm.recv().await;
        } else {
            std::future::pending::<()>().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}
