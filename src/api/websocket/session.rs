use axum::extract::ws::{Message, WebSocket};
use futures_util::StreamExt;
use tracing::{info, warn};

use crate::api::handlers::{
    build_swaps_ledger_json, build_vault_status_json, fetch_raw_vault_status,
};
use crate::api::routes::AppState;
use super::actions_native::handle_native_action;
use super::actions_trade::handle_trade_action;
use super::actions_vault::handle_vault_action;
use super::session_writer::{run_writer_loop, WriterInitialState};

pub async fn push_authenticated_snapshots(
    out_tx: &tokio::sync::mpsc::Sender<String>,
    state: &AppState,
) {
    let raw_v = fetch_raw_vault_status(state).await;
    let v_json = build_vault_status_json(state).await;
    let l_json = build_swaps_ledger_json(state).await;

    let verified = state.block_scanner.verified_height() as u32;
    let target = state.block_scanner.target_height() as u32;
    let p2p_tip = state.tru_client.p2p_node.current_height() as u32;
    let block_height = verified.max(target).max(p2p_tip);
    let p2p_peers = state.tru_client.p2p_node.peer_count();

    let _ = out_tx.send(serde_json::json!({
        "type": "init",
        "data": {
            "authenticated": true,
            "block_height": block_height,
            "p2p_peers": p2p_peers,
            "verified_height": verified,
            "target_height": target,
            "confirmed_atoms": raw_v.confirmed_atoms,
            "unconfirmed_atoms": raw_v.unconfirmed_atoms,
            "vault_address": raw_v.address,
        }
    }).to_string()).await;

    let _ = out_tx.send(serde_json::json!({
        "type": "vault",
        "data": v_json,
    }).to_string()).await;

    let _ = out_tx.send(serde_json::json!({
        "type": "swaps_ledger",
        "data": l_json,
    }).to_string()).await;

    let mempool_txs = state.block_scanner.get_mempool().await;
    let _ = out_tx.send(serde_json::json!({
        "type": "mempool",
        "data": mempool_txs,
    }).to_string()).await;

    let active_orders = state.orderbook.get_active_orders().await;
    let _ = out_tx.send(serde_json::json!({
        "type": "orderbook_snapshot",
        "data": active_orders,
    }).to_string()).await;

    let accounts_res = {
        let mut vault = state.vault.lock().await;
        vault.get_accounts()
    };
    if let Ok(accounts) = accounts_res {
        let _ = out_tx.send(serde_json::json!({
            "type": "vault_accounts",
            "data": { "success": true, "accounts": accounts },
        }).to_string()).await;
    }
}

pub async fn handle_socket(socket: WebSocket, state: AppState, is_authenticated: bool) {
    let (sender, mut receiver) = socket.split();
    info!("WebSocket client connected (authenticated: {})", is_authenticated);
    state.tui.inc_ws_clients().await;

    let auth_flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(is_authenticated));
    let auth_flag_reader = auth_flag.clone();
    let auth_flag_writer = auth_flag.clone();

    // Outbound text message queue
    let (out_tx, out_rx) = tokio::sync::mpsc::channel::<String>(256);

    // Initial state snapshot pushed immediately
    let verified = state.block_scanner.verified_height() as u32;
    let target = state.block_scanner.target_height() as u32;
    let p2p_tip = state.tru_client.p2p_node.current_height() as u32;
    let block_height = verified.max(target).max(p2p_tip);
    let block_height = if block_height > 0 {
        block_height
    } else {
        state.tru_client.get_block_count().await
    };

    let p2p_peers = state.tru_client.p2p_node.peer_count();
    let raw_vault = fetch_raw_vault_status(&state).await;
    let mempool_txs = if is_authenticated {
        state.block_scanner.get_mempool().await
    } else {
        Vec::new()
    };

    // 1. Send initial snapshot
    let init_data = if is_authenticated {
        serde_json::json!({
            "authenticated": true,
            "block_height": block_height,
            "confirmed_atoms": raw_vault.confirmed_atoms,
            "unconfirmed_atoms": raw_vault.unconfirmed_atoms,
            "vault_address": raw_vault.address,
            "p2p_peers": p2p_peers,
            "verified_height": verified,
            "target_height": target,
        })
    } else {
        serde_json::json!({
            "authenticated": false,
            "block_height": block_height,
            "p2p_peers": p2p_peers,
            "verified_height": verified,
            "target_height": target,
        })
    };
    let _ = out_tx.send(serde_json::json!({
        "type": "init",
        "data": init_data,
    }).to_string()).await;

    if is_authenticated {
        let out_tx_snap = out_tx.clone();
        let state_snap = state.clone();
        tokio::spawn(async move {
            push_authenticated_snapshots(&out_tx_snap, &state_snap).await;
        });
    }

    // Listen for broadcast events
    let rx_ui = state.ui_events.subscribe();
    let rx_tx_events = state.tx_events.subscribe();
    let state_reader = state.clone();
    let out_tx_reader = out_tx.clone();

    // Reader task: handles incoming JSON text messages from frontend
    let mut reader_task = tokio::spawn(async move {
        const MAX_API_WS_FRAME_BYTES: usize = 65536; // 64 KB limit
        let mut is_auth = is_authenticated;
        let mut qr_scanner_handle: Option<crate::ndk_camera::ScannerHandle> = None;
        while let Some(Ok(msg)) = receiver.next().await {
            if let Message::Text(text) = msg {
                if text.len() > MAX_API_WS_FRAME_BYTES {
                    warn!("WebSocket message exceeded maximum allowed size (64 KB)");
                    continue;
                }
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) {
                    let action = val.get("action").and_then(|v| v.as_str()).unwrap_or("");
                    let req_id_num = val.get("req_id").and_then(|v| v.as_u64()).unwrap_or(0);
                    let req_id = req_id_num.to_string();
                    let payload_val = val.get("payload").unwrap_or(&val).clone();

                    // 1. Explicit auth message
                    if action == "auth" {
                        let tok = payload_val.get("token")
                            .or_else(|| val.get("token"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        if !tok.is_empty()
                            && !state_reader.session_token.is_empty()
                            && subtle::ConstantTimeEq::ct_eq(
                                tok.as_bytes(),
                                state_reader.session_token.as_bytes(),
                            ).into()
                        {
                            is_auth = true;
                            auth_flag_reader.store(true, std::sync::atomic::Ordering::Relaxed);
                            let _ = out_tx_reader.send(serde_json::json!({
                                "type": "action_result",
                                "data": {
                                    "action": "auth",
                                    "req_id": req_id_num,
                                    "success": true,
                                    "message": "Authenticated successfully"
                                }
                            }).to_string()).await;

                            // Push private vault and swaps_ledger asynchronously so subsequent WS actions aren't stalled by RPC latency
                            let out_tx_snap = out_tx_reader.clone();
                            let state_snap = state_reader.clone();
                            tokio::spawn(async move {
                                push_authenticated_snapshots(&out_tx_snap, &state_snap).await;
                            });
                        } else {
                            let _ = out_tx_reader.send(serde_json::json!({
                                "type": "action_result",
                                "data": {
                                    "action": "auth",
                                    "req_id": req_id_num,
                                    "success": false,
                                    "error": "Invalid session token"
                                }
                            }).to_string()).await;
                        }
                        continue;
                    }

                    // 2. Authentication Check: Strictly public actions only (relays & ping)
                    let is_public_action = matches!(
                        action,
                        "ping"
                            | "req_orderbook"
                            | "req_mempool"
                    );

                    if !is_public_action && !is_auth {
                        let inline_token = val
                            .get("token")
                            .or_else(|| payload_val.get("token"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("");

                        if !inline_token.is_empty()
                            && !state_reader.session_token.is_empty()
                            && subtle::ConstantTimeEq::ct_eq(
                                inline_token.as_bytes(),
                                state_reader.session_token.as_bytes(),
                            ).into()
                        {
                            is_auth = true;
                            auth_flag_reader.store(true, std::sync::atomic::Ordering::Relaxed);
                        } else {
                            warn!("Blocked unauthorized WebSocket action '{}'", action);
                            let _ = out_tx_reader.send(serde_json::json!({
                                "type": "action_result",
                                "data": {
                                    "action": action,
                                    "req_id": req_id_num,
                                    "success": false,
                                    "error": "Unauthorized: Action requires valid session token"
                                }
                            }).to_string()).await;
                            continue;
                        }
                    }

                    // Dispatch action to submodules
                    if handle_native_action(
                        action,
                        &req_id,
                        &val,
                        &payload_val,
                        &mut qr_scanner_handle,
                        &out_tx_reader,
                    ).await {
                        continue;
                    }

                    if handle_vault_action(
                        action,
                        &req_id,
                        &val,
                        &payload_val,
                        &state_reader,
                        &out_tx_reader,
                        is_auth,
                    ).await {
                        continue;
                    }

                    let _ = handle_trade_action(
                        action,
                        &req_id,
                        payload_val,
                        &state_reader,
                        &out_tx_reader,
                    ).await;
                }
            }
        }
    });

    let state_writer = state.clone();
    let init_writer_state = WriterInitialState {
        block_height,
        verified,
        target,
        p2p_peers,
        raw_vault,
        mempool_txs,
    };

    let mut writer_task = tokio::spawn(async move {
        run_writer_loop(
            sender,
            out_rx,
            rx_ui,
            rx_tx_events,
            state_writer,
            auth_flag_writer,
            init_writer_state,
        ).await;
    });

    tokio::select! {
        _ = (&mut reader_task) => writer_task.abort(),
        _ = (&mut writer_task) => reader_task.abort(),
    };

    state.tui.dec_ws_clients().await;
    info!("WebSocket client disconnected");
}
