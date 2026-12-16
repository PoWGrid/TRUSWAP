use std::sync::atomic::Ordering;
use std::time::Duration;
use futures_util::{SinkExt, StreamExt};
use crate::relay::ws_connect::connect_ws_happy_eyeballs;
use tokio_tungstenite::tungstenite::Message;
use tracing::{debug, info, warn};

use crate::relay::protocol::{ClientMessage, RelayBroadcastEvent, SignedCancelPayload, SignedOrderPayload, TakeOrderPayload};
use super::types::RelayClientHandle;

impl RelayClientHandle {
    /// Submits a signed order to the Relay mesh and awaits confirmed OrderAdded ACK or explicit Error.
    pub async fn submit_order_with_ack(
        &self,
        payload: SignedOrderPayload,
        timeout: Duration,
    ) -> Result<(), String> {
        let order_id = payload.order_id.clone();
        let clean_order_id = order_id.strip_prefix("0x").unwrap_or(&order_id).to_lowercase();
        let clean_hash = payload.hash160_hex.strip_prefix("0x").unwrap_or(&payload.hash160_hex).to_lowercase();
        let submit_key = format!("submit:{}", clean_order_id);

        let (ack_tx, ack_rx) = tokio::sync::oneshot::channel();

        // 1. Register namespaced pending ACK listener for submit
        {
            let mut pending = self.pending_orders.write().await;
            pending.insert(submit_key.clone(), ack_tx);
        }

        // 2. Fast-path: try dispatching via multiplexed persistent connection if connected
        let mut dispatched_via_persistent = false;
        if self.is_connected.load(Ordering::Relaxed) {
            let msg = ClientMessage::SubmitOrder(payload.clone());
            if matches!(
                tokio::time::timeout(timeout.min(Duration::from_secs(2)), self.outbound_tx.send(msg)).await,
                Ok(Ok(()))
            ) {
                dispatched_via_persistent = true;
            }
        }

        let fast_timeout = Duration::from_millis(4500).min(timeout);
        if dispatched_via_persistent {
            // Await ACK from Relay Mesh before opening a fallback probe (allow time for Base/Solana RPC balance check)
            match tokio::time::timeout(fast_timeout, ack_rx).await {
                Ok(Ok(res)) => {
                    return res;
                }
                Ok(Err(_)) => {
                    debug!("[RELAY-CLIENT] Channel dropped during fast-path ACK, falling back to direct probe");
                }
                Err(_) => {
                    warn!("[RELAY-CLIENT] Multiplex connection ACK delayed (>4.5s). Engaging direct probe fallback...");
                }
            }
        }

        // Cleanup any pending slot from the first attempt before fallback
        {
            let mut pending = self.pending_orders.write().await;
            pending.remove(&submit_key);
            pending.remove(&format!("submit:{}", clean_hash));
        }

        // 3. Fallback: direct isolated WebSocket probe honoring remaining timeout budget
        let probe_timeout = if dispatched_via_persistent && timeout > fast_timeout {
            timeout.saturating_sub(fast_timeout).max(Duration::from_secs(2))
        } else {
            timeout.max(Duration::from_millis(500)).min(Duration::from_secs(6))
        };
        Self::direct_submit_probe(
            &self.relay_url,
            &payload,
            probe_timeout,
            dispatched_via_persistent,
        )
        .await
    }

    /// Shared isolated WebSocket probe for direct Relay submit/take acknowledgement
    async fn direct_probe_request<F>(
        relay_url: &str,
        msg: &ClientMessage,
        timeout: Duration,
        label: &str,
        mut on_event: F,
    ) -> Result<(), String>
    where
        F: FnMut(RelayBroadcastEvent) -> Option<Result<(), String>>,
    {
        let text = serde_json::to_string(msg)
            .map_err(|e| format!("Failed to serialize {}: {}", label, e))?;

        let (mut ws, _) = match tokio::time::timeout(Duration::from_secs(4), connect_ws_happy_eyeballs(relay_url)).await {
            Ok(Ok(stream)) => stream,
            Ok(Err(e)) => return Err(format!("Direct relay connection failed: {}", e)),
            Err(_) => return Err("Direct relay connection timed out (check internet/DNS)".to_string()),
        };

        if let Err(e) = ws.send(Message::Text(text)).await {
            return Err(format!("Failed to transmit {} on direct probe: {}", label, e));
        }

        let deadline = tokio::time::Instant::now() + timeout;
        while tokio::time::Instant::now() < deadline {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                break;
            }

            match tokio::time::timeout(remaining, ws.next()).await {
                Ok(Some(Ok(Message::Text(resp_text)))) => {
                    if let Ok(evt) = serde_json::from_str::<RelayBroadcastEvent>(&resp_text) {
                        if let Some(res) = on_event(evt) {
                            return res;
                        }
                    }
                }
                Ok(Some(Ok(Message::Close(_)))) | Ok(None) => {
                    return Err("Relay closed connection during direct probe".to_string());
                }
                Ok(Some(Err(e))) => {
                    return Err(format!("WS read error on direct probe: {}", e));
                }
                Err(_) => break,
                _ => {}
            }
        }

        Err(format!("Timed out waiting for Relay {} confirmation (check connection or RPC)", label))
    }

    async fn direct_submit_probe(
        relay_url: &str,
        payload: &SignedOrderPayload,
        timeout: Duration,
        already_dispatched: bool,
    ) -> Result<(), String> {
        let clean_id = payload.order_id.strip_prefix("0x").unwrap_or(&payload.order_id).to_lowercase();
        let clean_hash = payload.hash160_hex.strip_prefix("0x").unwrap_or(&payload.hash160_hex).to_lowercase();
        let expected_tru = crate::relay::crypto::normalize_to_tru_address(&payload.maker_tru_address);
        let msg = ClientMessage::SubmitOrder(payload.clone());
        let mut foreign_maker_collision = false;
        Self::direct_probe_request(relay_url, &msg, timeout, "order", |evt| match evt {
            RelayBroadcastEvent::OrderbookSnapshot { orders, .. } => {
                let mut same_maker_listed = false;
                for o in &orders {
                    let o_id = o.order_id.strip_prefix("0x").unwrap_or(&o.order_id).to_lowercase();
                    let o_h = o.hash160_hex.strip_prefix("0x").unwrap_or(&o.hash160_hex).to_lowercase();
                    if o_id == clean_id || o_h == clean_hash {
                        let o_tru = crate::relay::crypto::normalize_to_tru_address(&o.maker_tru_address);
                        if !expected_tru.is_empty() && o_tru == expected_tru {
                            same_maker_listed = true;
                            break;
                        } else if !o_tru.is_empty() && !expected_tru.is_empty() {
                            foreign_maker_collision = true;
                        }
                    }
                }
                if same_maker_listed {
                    info!(
                        "[RELAY-DIRECT-PROBE] Order {} already active in Relay snapshot (persistent submit succeeded)",
                        payload.order_id
                    );
                    Some(Ok(()))
                } else {
                    None
                }
            }
            RelayBroadcastEvent::OrderAdded(o) => {
                let o_id = o.order_id.strip_prefix("0x").unwrap_or(&o.order_id).to_lowercase();
                let o_h = o.hash160_hex.strip_prefix("0x").unwrap_or(&o.hash160_hex).to_lowercase();
                let o_tru = crate::relay::crypto::normalize_to_tru_address(&o.maker_tru_address);
                if (o_id == clean_id || o_h == clean_hash)
                    && (expected_tru.is_empty() || o_tru == expected_tru)
                {
                    info!("[RELAY-DIRECT-PROBE] Order {} registered successfully on Relay mesh via direct probe", payload.order_id);
                    Some(Ok(()))
                } else {
                    None
                }
            }
            RelayBroadcastEvent::Error { code, message } => {
                if already_dispatched && code == "DUPLICATE_ORDER" && !foreign_maker_collision {
                    info!(
                        "[RELAY-DIRECT-PROBE] Order {} already registered via persistent WS (DUPLICATE_ORDER on fallback probe)",
                        payload.order_id
                    );
                    Some(Ok(()))
                } else {
                    Some(Err(format!("[{}]: {}", code, message)))
                }
            }
            _ => None,
        })
        .await
    }

    async fn direct_take_probe(
        relay_url: &str,
        payload: &TakeOrderPayload,
        timeout: Duration,
    ) -> Result<(), String> {
        let clean_id = payload.order_id.strip_prefix("0x").unwrap_or(&payload.order_id).to_lowercase();
        let expected_tru = crate::relay::crypto::normalize_to_tru_address(&payload.taker_tru_address);
        let msg = ClientMessage::TakeOrder(payload.clone());
        Self::direct_probe_request(relay_url, &msg, timeout, "take", |evt| match evt {
            RelayBroadcastEvent::OrderMatched { order_id, taker_tru, .. } => {
                let o_id = order_id.strip_prefix("0x").unwrap_or(&order_id).to_lowercase();
                let evt_tru = crate::relay::crypto::normalize_to_tru_address(&taker_tru);
                if o_id == clean_id && evt_tru == expected_tru {
                    info!("[RELAY-DIRECT-PROBE] Order {} matched on Relay mesh via direct take probe", payload.order_id);
                    Some(Ok(()))
                } else {
                    None
                }
            }
            RelayBroadcastEvent::Error { code, message } => Some(Err(format!("[{}]: {}", code, message))),
            _ => None,
        })
        .await
    }

    /// Dispatches a TakeOrder message to the Relay mesh and awaits OrderMatched or Error
    pub async fn take_order(
        &self,
        payload: TakeOrderPayload,
        timeout: Duration,
    ) -> Result<(), String> {
        let order_id = payload.order_id.clone();
        let clean_order_id = order_id.strip_prefix("0x").unwrap_or(&order_id).to_lowercase();
        let expected_tru = crate::relay::crypto::normalize_to_tru_address(&payload.taker_tru_address);
        let pending_key = format!("take:{}:{}", clean_order_id, expected_tru);

        let (ack_tx, ack_rx) = tokio::sync::oneshot::channel();

        // Register pending ACK listener scoped to this taker's canonical TRU address
        {
            let mut pending = self.pending_orders.write().await;
            pending.insert(pending_key.clone(), ack_tx);
        }

        let msg = ClientMessage::TakeOrder(payload.clone());
        let mut sent = false;
        if self.is_connected.load(Ordering::Relaxed)
            && matches!(
                tokio::time::timeout(timeout.min(Duration::from_secs(2)), self.outbound_tx.send(msg)).await,
                Ok(Ok(()))
            )
        {
            sent = true;
        }

        if !sent {
            let mut pending = self.pending_orders.write().await;
            pending.remove(&pending_key);
            drop(pending);
            return Self::direct_take_probe(&self.relay_url, &payload, timeout).await;
        }

        // Await OrderMatched or Error from Relay
        match tokio::time::timeout(timeout, ack_rx).await {
            Ok(Ok(res)) => res,
            Ok(Err(_)) => {
                let mut pending = self.pending_orders.write().await;
                pending.remove(&pending_key);
                Err("Relay channel dropped before take confirmation".to_string())
            }
            Err(_) => {
                let mut pending = self.pending_orders.write().await;
                pending.remove(&pending_key);
                Err("Timed out waiting for Relay take confirmation (order may not exist or relay is unreachable)".to_string())
            }
        }
    }

    /// Dispatches a CancelOrder message to the Relay mesh over the existing multiplex WebSocket connection
    pub async fn cancel_order(
        &self,
        payload: SignedCancelPayload,
        timeout: Duration,
    ) -> Result<(), String> {
        let order_id = payload.order_id.clone();
        let clean_order_id = order_id.strip_prefix("0x").unwrap_or(&order_id).to_lowercase();
        let cancel_key = format!("cancel:{}", clean_order_id);

        let (ack_tx, ack_rx) = tokio::sync::oneshot::channel();

        // Register namespaced pending ACK listener for cancel
        {
            let mut pending = self.pending_orders.write().await;
            pending.insert(cancel_key.clone(), ack_tx);
        }

        // Dispatch via existing persistent connection
        let msg = ClientMessage::CancelOrder(payload);
        if self.is_connected.load(Ordering::Relaxed) {
            match tokio::time::timeout(timeout.min(Duration::from_secs(2)), self.outbound_tx.send(msg)).await {
                Ok(Ok(())) => {}
                Ok(Err(e)) => {
                    let mut pending = self.pending_orders.write().await;
                    pending.remove(&cancel_key);
                    return Err(format!("Failed to send cancel over multiplex WS: {}", e));
                }
                Err(_) => {
                    let mut pending = self.pending_orders.write().await;
                    pending.remove(&cancel_key);
                    return Err("Timed out enqueueing cancel over multiplex WS".to_string());
                }
            }
        } else {
            let mut pending = self.pending_orders.write().await;
            pending.remove(&cancel_key);
            return Err("Relay WebSocket is not connected".to_string());
        }

        // Await OrderRemoved or Error from Relay
        match tokio::time::timeout(timeout, ack_rx).await {
            Ok(Ok(res)) => res,
            Ok(Err(_)) => {
                let mut pending = self.pending_orders.write().await;
                pending.remove(&cancel_key);
                Err("Relay channel dropped before cancel confirmation".to_string())
            }
            Err(_) => {
                let mut pending = self.pending_orders.write().await;
                pending.remove(&cancel_key);
                warn!("[RELAY-CLIENT] Cancel ACK timed out for order {}", order_id);
                Err(format!("Timed out waiting for Relay cancel confirmation for order {}", order_id))
            }
        }
    }

    pub fn new_stub(
        relay_url: impl Into<String>,
        outbound_tx: tokio::sync::mpsc::Sender<ClientMessage>,
        is_connected: bool,
    ) -> Self {
        Self {
            outbound_tx,
            pending_orders: std::sync::Arc::new(tokio::sync::RwLock::new(std::collections::HashMap::new())),
            is_connected: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(is_connected)),
            relay_url: relay_url.into(),
            backup_notify: std::sync::Arc::new(tokio::sync::Notify::new()),
        }
    }

    /// Wakes the background Relay client to immediately push dirty backups and pull remote snapshots.
    pub fn trigger_backup_sync(&self) {
        self.backup_notify.notify_one();
    }

    pub fn is_connected(&self) -> bool {
        self.is_connected.load(Ordering::Relaxed)
    }
}

