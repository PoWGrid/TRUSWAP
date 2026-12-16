use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use futures_util::{SinkExt, StreamExt};
use tokio::sync::{mpsc, RwLock};
use crate::relay::ws_connect::connect_ws_happy_eyeballs;
use tokio_tungstenite::tungstenite::Message;
use tracing::{debug, info, warn};

use crate::relay::protocol::ClientMessage;
use crate::swap::engine::SwapEngine;
use crate::swap::orderbook::Orderbook;
use crate::tui::TuiManager;
use super::types::{RelayClient, RelayClientHandle};
use super::handler::handle_text_frame;

impl RelayClient {
    pub fn start_background(
        relay_url: String,
        orderbook: Arc<Orderbook>,
        swap_engine: Arc<SwapEngine>,
        tui: Arc<TuiManager>,
        ui_events: tokio::sync::broadcast::Sender<serde_json::Value>,
    ) -> Arc<RelayClientHandle> {
        let (outbound_tx, mut outbound_rx) = mpsc::channel::<ClientMessage>(128);
        let pending_orders = Arc::new(RwLock::new(HashMap::new()));
        let is_connected = Arc::new(AtomicBool::new(false));
        let backup_notify = Arc::new(tokio::sync::Notify::new());

        let handle = Arc::new(RelayClientHandle {
            outbound_tx: outbound_tx.clone(),
            pending_orders: pending_orders.clone(),
            is_connected: is_connected.clone(),
            relay_url: relay_url.clone(),
            backup_notify: backup_notify.clone(),
        });

        let relay_url_bg = relay_url.clone();
        let is_conn_bg = is_connected.clone();
        let pending_bg = pending_orders.clone();
        let outbound_tx_repub = outbound_tx.clone();

        tokio::spawn(async move {
            loop {
                info!("[RELAY-CLIENT-BG] Connecting to Relay WS at {}", relay_url_bg);
                let connect_res = tokio::time::timeout(
                    Duration::from_secs(10),
                    connect_ws_happy_eyeballs(&relay_url_bg),
                )
                .await;
                match connect_res {
                    Ok(Ok((ws_stream, _response))) => {
                        tui.log("Connected to TRUSWAP Orderbook Relay Mesh".to_string()).await;
                        info!("[RELAY-CLIENT-BG] Connected successfully to {}", relay_url_bg);

                        let (mut write, mut read) = ws_stream.split();
                        let mut ping_interval = tokio::time::interval(Duration::from_secs(15));
                        let mut last_seen = tokio::time::Instant::now();
                        let ws_write_timeout = Duration::from_secs(10);

                        // Send initial signed Heartbeats immediately upon connection for active + all accounts with open orders
                        let mut initial_send_ok = true;
                        for hb in build_all_signed_heartbeats(&swap_engine).await {
                            let init_hb = ClientMessage::Heartbeat(hb);
                            if let Ok(serialized) = serde_json::to_string(&init_hb) {
                                if !matches!(
                                    tokio::time::timeout(ws_write_timeout, write.send(Message::Text(serialized))).await,
                                    Ok(Ok(()))
                                ) {
                                    warn!("[RELAY-CLIENT-BG] Initial heartbeat write error/timeout");
                                    initial_send_ok = false;
                                    break;
                                }
                            }
                        }

                        // Pull zero-trust E2EE SwapRecord backups on connect & push any local changes
                        let mut backup_sync_state = super::sync_backups::BackupSyncState::default();
                        let mut backup_interval = tokio::time::interval_at(
                            tokio::time::Instant::now() + Duration::from_secs(5),
                            Duration::from_secs(5),
                        );
                        let mut backup_fetch_interval = tokio::time::interval_at(
                            tokio::time::Instant::now() + Duration::from_secs(60),
                            Duration::from_secs(60),
                        );
                        if initial_send_ok {
                            for fetch_msg in super::sync_backups::build_fetch_backup_messages(&swap_engine).await {
                                if let Ok(serialized) = serde_json::to_string(&fetch_msg) {
                                    if !matches!(
                                        tokio::time::timeout(ws_write_timeout, write.send(Message::Text(serialized))).await,
                                        Ok(Ok(()))
                                    ) {
                                        warn!("[RELAY-CLIENT-BG] Initial backup fetch write error/timeout");
                                        initial_send_ok = false;
                                        break;
                                    }
                                }
                            }
                        }
                        if initial_send_ok {
                            for bkp_msg in super::sync_backups::collect_dirty_backup_messages(&swap_engine, &mut backup_sync_state).await {
                                if let Ok(serialized) = serde_json::to_string(&bkp_msg) {
                                    if !matches!(
                                        tokio::time::timeout(ws_write_timeout, write.send(Message::Text(serialized))).await,
                                        Ok(Ok(()))
                                    ) {
                                        warn!("[RELAY-CLIENT-BG] Initial backup upsert write error/timeout");
                                        initial_send_ok = false;
                                        break;
                                    }
                                }
                            }
                        }

                        if !initial_send_ok {
                            is_conn_bg.store(false, Ordering::Relaxed);
                            {
                                let mut pending = pending_bg.write().await;
                                for (_, tx) in pending.drain() {
                                    let _ = tx.send(Err("Relay WebSocket disconnected during initial handshake".to_string()));
                                }
                            }
                            while outbound_rx.try_recv().is_ok() {}
                            tokio::time::sleep(Duration::from_secs(3)).await;
                            continue;
                        }

                        // Only advertise connected AFTER initial sends complete cleanly
                        is_conn_bg.store(true, Ordering::Relaxed);

                        // Reset reconcile grace timer synchronously before reading OrderbookSnapshot, then republish in background
                        super::republish::refresh_resting_order_grace_timestamps(&swap_engine).await;
                        let repub_engine = swap_engine.clone();
                        let repub_tx = outbound_tx_repub.clone();
                        let repub_conn = is_conn_bg.clone();
                        let repub_handle = tokio::spawn(async move {
                            super::republish::republish_resting_maker_orders(
                                &repub_engine,
                                &repub_tx,
                                &repub_conn,
                            ).await;
                        });

                        'ws_loop: loop {
                            tokio::select! {
                                _ = ping_interval.tick() => {
                                    if last_seen.elapsed() > Duration::from_secs(45) {
                                        warn!("[RELAY-CLIENT-BG] Connection stale (no frames for >45s). Reconnecting...");
                                        break 'ws_loop;
                                    }
                                    if !matches!(
                                        tokio::time::timeout(ws_write_timeout, write.send(Message::Ping(vec![]))).await,
                                        Ok(Ok(()))
                                    ) {
                                        warn!("[RELAY-CLIENT-BG] Ping write error/timeout");
                                        break 'ws_loop;
                                    }

                                    // Refresh signed maker heartbeats for active account + any non-active accounts with open orders
                                    for hb in build_all_signed_heartbeats(&swap_engine).await {
                                        let hb_msg = ClientMessage::Heartbeat(hb);
                                        if let Ok(serialized) = serde_json::to_string(&hb_msg) {
                                            if !matches!(
                                                tokio::time::timeout(ws_write_timeout, write.send(Message::Text(serialized))).await,
                                                Ok(Ok(()))
                                            ) {
                                                warn!("[RELAY-CLIENT-BG] Heartbeat write error/timeout");
                                                break 'ws_loop;
                                            }
                                        }
                                    }
                                }
                                _ = backup_interval.tick() => {
                                    for bkp_msg in super::sync_backups::collect_dirty_backup_messages(&swap_engine, &mut backup_sync_state).await {
                                        if let Ok(serialized) = serde_json::to_string(&bkp_msg) {
                                            if !matches!(
                                                tokio::time::timeout(ws_write_timeout, write.send(Message::Text(serialized))).await,
                                                Ok(Ok(()))
                                            ) {
                                                warn!("[RELAY-CLIENT-BG] Backup upsert write error/timeout");
                                                break 'ws_loop;
                                            }
                                        }
                                    }
                                }
                                _ = backup_fetch_interval.tick() => {
                                    for fetch_msg in super::sync_backups::build_fetch_backup_messages(&swap_engine).await {
                                        if let Ok(serialized) = serde_json::to_string(&fetch_msg) {
                                            if !matches!(
                                                tokio::time::timeout(ws_write_timeout, write.send(Message::Text(serialized))).await,
                                                Ok(Ok(()))
                                            ) {
                                                warn!("[RELAY-CLIENT-BG] Periodic backup fetch write error/timeout");
                                                break 'ws_loop;
                                            }
                                        }
                                    }
                                }
                                _ = backup_notify.notified() => {
                                    for fetch_msg in super::sync_backups::build_fetch_backup_messages(&swap_engine).await {
                                        if let Ok(serialized) = serde_json::to_string(&fetch_msg) {
                                            if !matches!(
                                                tokio::time::timeout(ws_write_timeout, write.send(Message::Text(serialized))).await,
                                                Ok(Ok(()))
                                            ) {
                                                warn!("[RELAY-CLIENT-BG] Backup fetch write error/timeout");
                                                break 'ws_loop;
                                            }
                                        }
                                    }
                                    for bkp_msg in super::sync_backups::collect_dirty_backup_messages(&swap_engine, &mut backup_sync_state).await {
                                        if let Ok(serialized) = serde_json::to_string(&bkp_msg) {
                                            if !matches!(
                                                tokio::time::timeout(ws_write_timeout, write.send(Message::Text(serialized))).await,
                                                Ok(Ok(()))
                                            ) {
                                                warn!("[RELAY-CLIENT-BG] Backup notify write error/timeout");
                                                break 'ws_loop;
                                            }
                                        }
                                    }
                                }
                                Some(outbound_msg) = outbound_rx.recv() => {
                                    if let Ok(text) = serde_json::to_string(&outbound_msg) {
                                        if !matches!(
                                            tokio::time::timeout(ws_write_timeout, write.send(Message::Text(text))).await,
                                            Ok(Ok(()))
                                        ) {
                                            warn!("[RELAY-CLIENT-BG] Failed/timed out sending outbound message");
                                            break 'ws_loop;
                                        }
                                    }
                                }
                                msg = read.next() => {
                                    last_seen = tokio::time::Instant::now();
                                    match msg {
                                        Some(Ok(Message::Text(text))) => {
                                            if text.contains("\"STREAM_LAGGED\"") {
                                                warn!("[RELAY-CLIENT-BG] Relay signaled STREAM_LAGGED; reconnecting for fresh snapshot.");
                                                break 'ws_loop;
                                            }
                                            let is_bkp_rate = text.contains("\"RATE_LIMITED\"")
                                                && text.to_ascii_lowercase().contains("backup");
                                            if text.contains("\"BACKUP_UPSERT_REJECTED\"") || is_bkp_rate {
                                                backup_sync_state.handle_upsert_rejection(is_bkp_rate);
                                            }
                                            handle_text_frame(
                                                &text,
                                                &orderbook,
                                                &swap_engine,
                                                &tui,
                                                &ui_events,
                                                &pending_bg,
                                            ).await;
                                        }
                                        Some(Ok(Message::Binary(bin))) => {
                                            debug!("[RELAY-CLIENT-BG] Ignoring deprecated binary WS frame ({} bytes)", bin.len());
                                        }
                                        Some(Ok(Message::Ping(p))) => {
                                            if !matches!(
                                                tokio::time::timeout(ws_write_timeout, write.send(Message::Pong(p))).await,
                                                Ok(Ok(()))
                                            ) {
                                                warn!("[RELAY-CLIENT-BG] Pong write error/timeout");
                                                break 'ws_loop;
                                            }
                                        }
                                        Some(Ok(Message::Pong(_))) => {
                                            // Handled by updating last_seen
                                        }
                                        Some(Ok(Message::Close(_))) => {
                                            warn!("[RELAY-CLIENT-BG] Server closed connection");
                                            break 'ws_loop;
                                        }
                                        Some(Err(e)) => {
                                            warn!("[RELAY-CLIENT-BG] WS read error: {}", e);
                                            break 'ws_loop;
                                        }
                                        None => {
                                            warn!("[RELAY-CLIENT-BG] WS stream ended");
                                            break 'ws_loop;
                                        }
                                        _ => {}
                                    }
                                }
                            }
                        }

                        repub_handle.abort();
                        is_conn_bg.store(false, Ordering::Relaxed);
                        // Fail all in-flight pending waiters immediately on disconnect and drain stale queued messages
                        // so submit/take/cancel callers fall back or return without waiting for full timeout.
                        {
                            let mut pending = pending_bg.write().await;
                            for (_, tx) in pending.drain() {
                                let _ = tx.send(Err("Relay WebSocket disconnected before confirmation".to_string()));
                            }
                        }
                        while outbound_rx.try_recv().is_ok() {}
                    }
                    Ok(Err(e)) => {
                        is_conn_bg.store(false, Ordering::Relaxed);
                        warn!("[RELAY-CLIENT-BG] Connection failed: {}. Retrying in 3s...", e);
                    }
                    Err(_) => {
                        is_conn_bg.store(false, Ordering::Relaxed);
                        warn!("[RELAY-CLIENT-BG] Connection attempt timed out (10s). Retrying in 3s...");
                    }
                }
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
        });

        handle
    }
}

async fn build_all_signed_heartbeats(
    swap_engine: &SwapEngine,
) -> Vec<crate::relay::protocol::HeartbeatPayload> {
    let mut indices: Vec<u32> = Vec::new();
    {
        let v = swap_engine.vault.lock().await;
        let active_idx = v.get_active_account_index();
        indices.push(active_idx);
        if let Ok(records) = v.load_records() {
            for r in records {
                if r.status == 0 && r.step <= 2 && !indices.contains(&r.account_index) {
                    indices.push(r.account_index);
                }
            }
        }
    }

    let mut out = Vec::with_capacity(indices.len());
    for idx in indices {
        out.push(build_signed_heartbeat_for_account(swap_engine, idx).await);
    }
    out
}

async fn build_signed_heartbeat_for_account(
    swap_engine: &SwapEngine,
    idx: u32,
) -> crate::relay::protocol::HeartbeatPayload {
    use zeroize::Zeroize;
    let (base_key, base_addr, sol_key, sol_addr, tru_key, tru_addr) = {
        let mut v = swap_engine.vault.lock().await;
        let (b_k, b_a) = match v.get_account_base_key(idx) {
            Ok((mut k, a)) => {
                let z = zeroize::Zeroizing::new(k);
                k.zeroize();
                (Some(z), Some(a))
            }
            Err(_) => (None, None),
        };
        let (s_k, s_a) = match v.get_account_solana_key(idx) {
            Ok((mut k, a)) => {
                let z = zeroize::Zeroizing::new(k);
                k.zeroize();
                (Some(z), Some(a))
            }
            Err(_) => (None, None),
        };
        let (t_k, t_a) = match v.get_account_tru_key(idx) {
            Ok((mut k, a, _pk)) => {
                let z = zeroize::Zeroizing::new(k);
                k.zeroize();
                (Some(z), Some(a))
            }
            Err(_) => (None, None),
        };
        (b_k, b_a, s_k, s_a, t_k, t_a)
    };

    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let dom = swap_engine.ctx.relay_domain().await;
    let msg = crate::relay::crypto::canonical_heartbeat_message(
        ts,
        base_addr.as_deref(),
        sol_addr.as_deref(),
        tru_addr.as_deref(),
        &dom,
    );
    let signature_base = base_key
        .as_ref()
        .and_then(|k| crate::relay::crypto::sign_personal_message(&msg, k).ok());
    let signature_solana = sol_key
        .as_ref()
        .and_then(|k| crate::relay::crypto::sign_solana_message(&msg, &**k).ok());
    let signature_tru = tru_key
        .as_ref()
        .and_then(|k| crate::relay::crypto::sign_tru_message(&msg, k).ok());

    crate::relay::protocol::HeartbeatPayload {
        maker_base_address: if signature_base.is_some() { base_addr } else { None },
        maker_solana_address: if signature_solana.is_some() { sol_addr } else { None },
        maker_tru_address: if signature_tru.is_some() { tru_addr } else { None },
        timestamp: Some(ts),
        signature_base,
        signature_solana,
        signature_tru,
    }
}

