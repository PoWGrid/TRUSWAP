use std::sync::Arc;
use tokio::sync::broadcast;
use crate::chains::evm::BaseSwapOrder;
use crate::swap::orderbook::Orderbook;
use crate::tru_p2p::BlockScanner;
use crate::tui::TuiManager;
use crate::wallet::vault::TruLiteClient;

/// Waits for either Ctrl+C or Unix SIGTERM for clean service shutdown.
pub async fn wait_for_shutdown_signal() -> &'static str {
    let sigterm = async {
        #[cfg(unix)]
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            s.recv().await;
            return;
        }
        std::future::pending::<()>().await;
    };
    tokio::select! {
        _ = tokio::signal::ctrl_c() => "Ctrl+C",
        _ = sigterm => "SIGTERM",
    }
}

pub fn spawn_background_tasks(
    tui: Arc<TuiManager>,
    orderbook: Arc<Orderbook>,
    mut rx_events: broadcast::Receiver<BaseSwapOrder>,
    block_scanner: Arc<BlockScanner>,
    tru_client: Arc<TruLiteClient>,
) {
    // TUI event subscriber
    let tui_ev = tui.clone();
    let orderbook_ev = orderbook.clone();
    tokio::spawn(async move {
        let mut seen_swaps = std::collections::HashSet::new();
        let mut seen_order = std::collections::VecDeque::new();
        loop {
            match rx_events.recv().await {
                Ok(order) => {
                    let active = orderbook_ev.get_active_orders().await;
                    tui_ev.update_orders_count(active.len(), 0).await;
                    if seen_swaps.insert(order.swap_id.clone()) {
                        seen_order.push_back(order.swap_id.clone());
                        while seen_order.len() > 4096 {
                            if let Some(old) = seen_order.pop_front() {
                                seen_swaps.remove(&old);
                            }
                        }
                        let clean_id = order.swap_id.strip_prefix("0x").unwrap_or(&order.swap_id);
                        let short_id: String = clean_id.chars().take(8).collect();
                        tui_ev
                            .log(format!(
                                "Base HTLC: {:.2} USDC locked (ID: 0x{}...)",
                                order.amount_usdc, short_id
                            ))
                            .await;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    // Safety watchdog: ensure UI is released within 30s if offline or slow network
    tokio::spawn(async move {
        tokio::time::sleep(tokio::time::Duration::from_secs(30)).await;
        let cur = crate::api::routes::get_startup_status();
        if !cur.ready {
            crate::api::routes::set_startup_status(
                "ready",
                100,
                "TRUSWAP Console Ready! Launching...",
                true,
            );
        }
    });

    // Node state background updater
    let tui_node = tui.clone();
    let tru_node_bg = tru_client.clone();
    let scanner_bg = block_scanner.clone();
    tokio::spawn(async move {
        loop {
            let verified = scanner_bg.verified_height();
            let block = if verified > 0 {
                verified as u32
            } else {
                tru_node_bg.get_block_count().await
            };
            let balance = scanner_bg.vault_balance_atoms();
            tru_node_bg.set_balance_atoms(balance);
            let addr = if let Some(a) = scanner_bg.vault_address().await {
                a
            } else {
                tru_node_bg.get_or_create_swap_address().await
            };
            let p2p_peers = tru_node_bg.p2p_node.peer_count();
            tui_node
                .update_tru_state(block, balance, addr, p2p_peers)
                .await;
            tokio::time::sleep(tokio::time::Duration::from_millis(1500)).await;
        }
    });

    // TUI periodic render loop (every 500ms)
    let tui_render = tui.clone();
    tokio::spawn(async move {
        loop {
            tui_render.render().await;
            tokio::time::sleep(tokio::time::Duration::from_millis(500)).await;
        }
    });
}
