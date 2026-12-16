use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use futures_util::{SinkExt, StreamExt};
use tracing::{debug, warn};

use super::cancel::handle_cancel_order;
use super::take::handle_take_order_ws;
use super::types::RelayServerContext;
use crate::relay::protection::MAX_WS_FRAME_BYTES;
use crate::relay::protocol::{ClientMessage, RelayBroadcastEvent};

pub async fn health_handler(State(ctx): State<RelayServerContext>) -> Response {
    let active_orders = ctx.orderbook.orders.read().await.len();
    let active_conns = ctx.guard.active_clients.load(Ordering::Relaxed);
    let payload = serde_json::json!({
        "status": "healthy",
        "service": "truswap-relay",
        "mode": ctx.mode_str,
        "active_connections": active_conns,
        "active_orders": active_orders
    });
    (StatusCode::OK, axum::Json(payload)).into_response()
}

pub async fn ws_orderbook_handler(
    ws: WebSocketUpgrade,
    headers: HeaderMap,
    ConnectInfo(peer_addr): ConnectInfo<SocketAddr>,
    State(ctx): State<RelayServerContext>,
) -> Response {
    let client_ip = super::ws_ip::extract_client_ip(&headers, peer_addr);

    // Enforce connection limits and IP quotas before upgrade
    if let Err(reason) = ctx.guard.check_capacity(client_ip) {
        warn!("[RELAY-WS] Rejected connection attempt from {}: {}", client_ip, reason);
        return (StatusCode::SERVICE_UNAVAILABLE, reason).into_response();
    }

    ws.max_frame_size(MAX_WS_FRAME_BYTES)
        .max_message_size(MAX_WS_FRAME_BYTES)
        .on_upgrade(move |socket| handle_ws_session(socket, client_ip, ctx))
}

static NEXT_SESSION_ID: AtomicU64 = AtomicU64::new(1);

struct SessionGuard {
    guard: std::sync::Arc<crate::relay::protection::ConnectionGuard>,
    ip: std::net::IpAddr,
}

impl Drop for SessionGuard {
    fn drop(&mut self) {
        self.guard.release_connection(self.ip);
    }
}

fn try_send_event(tx: &tokio::sync::mpsc::Sender<Message>, event: &RelayBroadcastEvent) -> bool {
    match serde_json::to_string(event) {
        Ok(json_str) => tx.try_send(Message::Text(json_str)).is_ok(),
        Err(_) => true,
    }
}

async fn handle_ws_session(
    socket: WebSocket,
    client_ip: std::net::IpAddr,
    ctx: RelayServerContext,
) {
    if let Err(reason) = ctx.guard.acquire_connection(client_ip) {
        warn!("[RELAY-WS] Rejected connection from {}: {}", client_ip, reason);
        return;
    }
    let _session_guard = SessionGuard {
        guard: ctx.guard.clone(),
        ip: client_ip,
    };
    let session_id = NEXT_SESSION_ID.fetch_add(1, Ordering::Relaxed);
    debug!("[RELAY-WS] Client connected: {} (session #{})", client_ip, session_id);
    let (mut sender, mut receiver) = socket.split();

    // Subscribe to orderbook broadcast channel BEFORE snapshotting so no OrderAdded/OrderMatched
    // event between get_snapshot() and loop entry is ever missed!
    let mut broadcast_rx = ctx.orderbook.broadcast_tx.subscribe();

    // 1. Send initial orderbook snapshot with bounded write timeout
    let snapshot = ctx.orderbook.get_snapshot().await;
    let now_sec = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    let snapshot_event = RelayBroadcastEvent::OrderbookSnapshot {
        orders: snapshot,
        server_time: now_sec,
        mode: ctx.mode_str.clone(),
    };

    if let Ok(json_str) = serde_json::to_string(&snapshot_event) {
        match tokio::time::timeout(Duration::from_secs(10), sender.send(Message::Text(json_str))).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                warn!("[RELAY-WS] Failed to send snapshot to {}: {}", client_ip, e);
                return;
            }
            Err(_) => {
                warn!("[RELAY-WS] Initial snapshot write timed out for {}", client_ip);
                return;
            }
        }
    }

    // Offload WS writes to a bounded task so slow clients cannot stall ping_interval or 60s timeout.
    let (out_tx, mut out_rx) = tokio::sync::mpsc::channel::<Message>(256);
    let writer_handle = tokio::spawn(async move {
        while let Some(msg) = out_rx.recv().await {
            match tokio::time::timeout(Duration::from_secs(10), sender.send(msg)).await {
                Ok(Ok(())) => {}
                Ok(Err(_)) | Err(_) => break,
            }
        }
    });

    // 2. Main event loop: client incoming & server broadcast with 15s ping-pong interval
    let mut ping_interval = tokio::time::interval(Duration::from_secs(15));
    let mut last_activity = tokio::time::Instant::now();
    let mut last_touch_at: Option<tokio::time::Instant> = None;
    let mut lagged_close = false;

    loop {
        tokio::select! {
            // Heartbeat ping every 15 seconds & client liveness enforcement (60s inactivity timeout)
            _ = ping_interval.tick() => {
                if last_activity.elapsed() >= Duration::from_secs(60) {
                    warn!("[RELAY-WS] Client {} inactive for >=60s (no pong or frames). Terminating session #{}", client_ip, session_id);
                    break;
                }
                if out_tx.try_send(Message::Ping(vec![])).is_err() {
                    debug!("[RELAY-WS] Slow or closed write channel on ping for {}", client_ip);
                    break;
                }
            }

            // Broadcast events to client
            broadcast_msg = broadcast_rx.recv() => {
                match broadcast_msg {
                    Ok(event) => {
                        if !try_send_event(&out_tx, &event) {
                            debug!("[RELAY-WS] Slow or closed write channel on broadcast for {}", client_ip);
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                        warn!(
                            "[RELAY-WS] Client {} lagged behind by {} broadcast messages; closing session #{} for snapshot resync",
                            client_ip, skipped, session_id
                        );
                        let err_evt = RelayBroadcastEvent::Error {
                            code: "STREAM_LAGGED".to_string(),
                            message: "Broadcast stream lagged behind; reconnecting for fresh orderbook snapshot".to_string(),
                        };
                        let _ = try_send_event(&out_tx, &err_evt);
                        lagged_close = true;
                        break;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        break;
                    }
                }
            }

            // Incoming client messages
            client_msg = receiver.next() => {
                match client_msg {
                    Some(Ok(Message::Binary(bin))) => {
                        if bin.len() > MAX_WS_FRAME_BYTES {
                            warn!("[RELAY-WS] Binary frame size limit exceeded by {}", client_ip);
                            break;
                        }
                        if ctx.guard.check_ws_control_ip_rate(client_ip).is_err() {
                            break;
                        }
                        let err_evt = RelayBroadcastEvent::Error {
                            code: "UNSUPPORTED_FRAME".to_string(),
                            message: "Binary WebSocket frames are deprecated. All communication uses UTF-8 JSON text frames.".to_string(),
                        };
                        if !try_send_event(&out_tx, &err_evt) {
                            break;
                        }
                    }
                    Some(Ok(Message::Text(text))) => {
                        if text.len() > MAX_WS_FRAME_BYTES {
                            warn!("[RELAY-WS] Frame size limit exceeded by {}", client_ip);
                            break;
                        }

                        match serde_json::from_str::<ClientMessage>(&text) {
                            Ok(msg) => {
                                // Security [H-8]: refresh session activity only on valid ClientMessage frames
                                // (and only extend maker order heartbeats on valid SubmitOrder/Ping/Heartbeat).
                                last_activity = tokio::time::Instant::now();
                                match msg {
                                    ClientMessage::SubmitOrder(payload) => {
                                        if let Err(rate_err) = ctx.guard.check_submit_ip_rate(client_ip) {
                                            let err_evt = RelayBroadcastEvent::Error {
                                                code: "RATE_LIMIT_EXCEEDED".to_string(),
                                                message: rate_err.to_string(),
                                            };
                                            if !try_send_event(&out_tx, &err_evt) {
                                                break;
                                            }
                                            continue;
                                        }
                                        let order_id = payload.order_id.clone();
                                        let maker_base = payload.maker_base_address.clone();
                                        let maker_tru = payload.maker_tru_address.clone();
                                        let maker_sol = payload.maker_solana_address.clone();
                                        match super::submit::handle_submit_order_for_session(&ctx, Some(session_id), payload).await {
                                            Err(err_evt) => {
                                                if !try_send_event(&out_tx, &err_evt) {
                                                    break;
                                                }
                                            }
                                            Ok(auth) => {
                                                // Bind only cryptographically verified maker addresses to this session
                                                let verified_base = if auth.base { maker_base.as_str() } else { "" };
                                                let verified_tru = if auth.tru { maker_tru.as_str() } else { "" };
                                                ctx.orderbook.register_session_order(session_id, &order_id, verified_base, verified_tru).await;
                                                if auth.solana {
                                                    if let Some(ref sol) = maker_sol {
                                                        ctx.orderbook.associate_session_maker_solana(session_id, sol).await;
                                                    }
                                                }
                                                ctx.orderbook.touch_session(session_id).await;
                                            }
                                        }
                                    }
                                    ClientMessage::CancelOrder(payload) => {
                                        if let Err(rate_err) = ctx.guard.check_ws_control_ip_rate(client_ip) {
                                            let err_evt = RelayBroadcastEvent::Error {
                                                code: "RATE_LIMIT_EXCEEDED".to_string(),
                                                message: rate_err.to_string(),
                                            };
                                            if !try_send_event(&out_tx, &err_evt) {
                                                break;
                                            }
                                        } else if let Err(err_evt) = handle_cancel_order(&ctx, payload).await {
                                            if !try_send_event(&out_tx, &err_evt) {
                                                break;
                                            }
                                        }
                                    }
                                    ClientMessage::TakeOrder(payload) => {
                                        let norm_ip = crate::relay::protection::normalize_rate_limit_ip(client_ip);
                                        let ip_rate_res = if !norm_ip.is_loopback() {
                                            ctx.guard.check_take_rate(&format!("ip:{}", norm_ip))
                                        } else {
                                            Ok(())
                                        };
                                        if let Err(rate_err) = ip_rate_res {
                                            let err_evt = RelayBroadcastEvent::Error {
                                                code: "RATE_LIMIT_EXCEEDED".to_string(),
                                                message: rate_err.to_string(),
                                            };
                                            if !try_send_event(&out_tx, &err_evt) {
                                                break;
                                            }
                                        } else if let Err(err_evt) = handle_take_order_ws(&ctx, payload, Some(client_ip)).await {
                                            warn!("[RELAY-TAKE-FAIL] Text TakeOrder error: {:?}", err_evt);
                                            if !try_send_event(&out_tx, &err_evt) {
                                                break;
                                            }
                                        }
                                    }
                                    ClientMessage::Ping => {
                                        if ctx.guard.check_ws_control_ip_rate(client_ip).is_err() {
                                            break;
                                        }
                                        if last_touch_at.map(|t| t.elapsed() >= Duration::from_secs(5)).unwrap_or(true) {
                                            last_touch_at = Some(tokio::time::Instant::now());
                                            ctx.orderbook.touch_session(session_id).await;
                                        }
                                        if !try_send_event(&out_tx, &RelayBroadcastEvent::Pong) {
                                            break;
                                        }
                                    }
                                    ClientMessage::Heartbeat(payload) => {
                                        if let Err(rate_err) = ctx.guard.check_ws_control_ip_rate(client_ip) {
                                            let err_evt = RelayBroadcastEvent::Error {
                                                code: "RATE_LIMIT_EXCEEDED".to_string(),
                                                message: rate_err.to_string(),
                                            };
                                            if !try_send_event(&out_tx, &err_evt) {
                                                break;
                                            }
                                        } else if let Err(err_evt) = super::heartbeat::handle_heartbeat(&ctx, session_id, &payload).await {
                                            warn!("[RELAY-HEARTBEAT-FAIL] Rejected invalid heartbeat: {:?}", err_evt);
                                            if !try_send_event(&out_tx, &err_evt) {
                                                break;
                                            }
                                        } else if !try_send_event(&out_tx, &RelayBroadcastEvent::Pong) {
                                            break;
                                        }
                                    }
                                    ClientMessage::UpsertSwapBackup(entry) => {
                                        let resp = super::backup::handle_upsert_swap_backup(&ctx, client_ip, entry).await;
                                        if !try_send_event(&out_tx, &resp) {
                                            break;
                                        }
                                    }
                                    ClientMessage::FetchSwapBackups(payload) => {
                                        let resp = super::backup::handle_fetch_swap_backups(&ctx, client_ip, payload).await;
                                        if !try_send_event(&out_tx, &resp) {
                                            break;
                                        }
                                    }
                                }
                            }
                            Err(e) => {
                                if ctx.guard.check_ws_control_ip_rate(client_ip).is_err() {
                                    break;
                                }
                                let err_evt = RelayBroadcastEvent::Error {
                                    code: "INVALID_JSON".to_string(),
                                    message: format!("Malformed JSON payload: {}", e),
                                };
                                if !try_send_event(&out_tx, &err_evt) {
                                    break;
                                }
                            }
                        }
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        if ctx.guard.check_ws_control_ip_rate(client_ip).is_err() {
                            break;
                        }
                        last_activity = tokio::time::Instant::now();
                        if last_touch_at.map(|t| t.elapsed() >= Duration::from_secs(5)).unwrap_or(true) {
                            last_touch_at = Some(tokio::time::Instant::now());
                            ctx.orderbook.touch_session(session_id).await;
                        }
                        if out_tx.try_send(Message::Pong(payload)).is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Pong(_))) => {
                        last_activity = tokio::time::Instant::now();
                        if last_touch_at.map(|t| t.elapsed() >= Duration::from_secs(5)).unwrap_or(true) {
                            last_touch_at = Some(tokio::time::Instant::now());
                            ctx.orderbook.touch_session(session_id).await;
                        }
                    }
                    Some(Ok(Message::Close(_))) => {
                        debug!("[RELAY-WS] Client {} closed session #{}", client_ip, session_id);
                        break;
                    }
                    Some(Err(e)) => {
                        debug!("[RELAY-WS] Error reading from {}: {}", client_ip, e);
                        break;
                    }
                    None => {
                        break;
                    }
                }
            }
        }
    }

    drop(out_tx);
    if lagged_close {
        // Give the writer task up to 500ms to flush the STREAM_LAGGED frame before aborting
        let mut wh = writer_handle;
        if tokio::time::timeout(Duration::from_millis(500), &mut wh).await.is_err() {
            wh.abort();
        }
    } else {
        writer_handle.abort();
    }
    ctx.orderbook.release_session(session_id).await;
    debug!("[RELAY-WS] Session #{} closed for {}", session_id, client_ip);
}

