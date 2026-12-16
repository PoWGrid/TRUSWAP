use std::sync::Arc;
use std::time::Duration;
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use crate::relay::ws_connect::connect_ws_happy_eyeballs;
use tokio_tungstenite::tungstenite::Message;
use tracing::{error, info, warn};

use crate::config::RelayMode;
use crate::relay::state::HotOrderbookState;
use super::types::SolanaWatcher;

impl SolanaWatcher {
    /// Starts the Solana watcher service based on the configured RelayMode
    pub fn start(self: Arc<Self>, orderbook: Arc<HotOrderbookState>) -> tokio::task::JoinHandle<()> {
        match self.relay_mode {
            RelayMode::Blazing => self.start_blazing_polling(orderbook),
            RelayMode::UltraBlazing => self.start_ultrablazing_streaming(orderbook),
        }
    }

    /// Standard profile: batch polls active makers every 5s
    fn start_blazing_polling(
        self: Arc<Self>,
        orderbook: Arc<HotOrderbookState>,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            info!("[SOLANA-WATCHER] Starting standard polling loop (5s interval)");
            let mut interval = tokio::time::interval(Duration::from_secs(5));

            loop {
                interval.tick().await;

                let active_makers: Vec<String> = {
                    let set = orderbook.active_solana_addresses.read().await;
                    set.iter().cloned().collect()
                };

                self.sync_confirmed_matched_orders(&orderbook).await;
                for maker in active_makers {
                    self.verify_maker_balances(&orderbook, &maker).await;
                }
            }
        })
    }

    /// Highload production profile: streams blocks via WebSocket with O(1) inverted RAM check
    fn start_ultrablazing_streaming(
        self: Arc<Self>,
        orderbook: Arc<HotOrderbookState>,
    ) -> tokio::task::JoinHandle<()> {
        let self_sweep = Arc::clone(&self);
        let ob_sweep = Arc::clone(&orderbook);

        // Background sweep every 10s (30s full balance refresh; on-chain HTLC confirmation every tick when matched orders pending)
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(10));
            let mut tick_count: u64 = 0;
            loop {
                interval.tick().await;
                tick_count = tick_count.wrapping_add(1);
                self_sweep.sync_confirmed_matched_orders(&ob_sweep).await;
                if tick_count % 3 == 1 {
                    let active_makers: Vec<String> = {
                        let set = ob_sweep.active_solana_addresses.read().await;
                        set.iter().cloned().collect()
                    };
                    for maker in active_makers {
                        self_sweep.verify_maker_balances(&ob_sweep, &maker).await;
                    }
                }
            }
        });

        tokio::spawn(async move {
            info!("[SOLANA-WATCHER] Starting highload real-time WSS stream to {}", self.wss_url);

            loop {
                match connect_ws_happy_eyeballs(&self.wss_url).await {
                    Ok((ws_stream, _)) => {
                        info!("[SOLANA-WATCHER] Connected to Solana WebSocket. Subscribing to program logs...");
                        let (mut write, mut read) = ws_stream.split();

                        let sub_payload = serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": 1,
                            "method": "logsSubscribe",
                            "params": [
                                { "mentions": [&self.program_id] },
                                { "commitment": "confirmed" }
                            ]
                        });

                        if let Err(e) = write.send(Message::Text(sub_payload.to_string())).await {
                            error!("[SOLANA-WATCHER] Failed to send logsSubscribe: {}", e);
                            tokio::time::sleep(Duration::from_secs(3)).await;
                            continue;
                        }

                        let mut ping_interval = tokio::time::interval(Duration::from_secs(20));
                        let mut last_activity = tokio::time::Instant::now();
                        loop {
                            let msg_result = tokio::select! {
                                _ = ping_interval.tick() => {
                                    if last_activity.elapsed() >= Duration::from_secs(50) {
                                        warn!("[SOLANA-WATCHER] Solana WSS idle timeout (50s without activity/pong), reconnecting...");
                                        break;
                                    }
                                    if let Err(e) = write.send(Message::Ping(vec![])).await {
                                        warn!("[SOLANA-WATCHER] Solana WSS keepalive ping failed: {}", e);
                                        break;
                                    }
                                    continue;
                                }
                                maybe_msg = read.next() => {
                                    match maybe_msg {
                                        Some(res) => {
                                            last_activity = tokio::time::Instant::now();
                                            res
                                        }
                                        None => {
                                            warn!("[SOLANA-WATCHER] Solana WSS stream ended by remote peer, reconnecting...");
                                            break;
                                        }
                                    }
                                }
                            };
                            match msg_result {
                                Ok(Message::Text(text)) => {
                                    if let Ok(v) = serde_json::from_str::<Value>(&text) {
                                        if v.get("method").and_then(|m| m.as_str()) == Some("logsNotification") {
                                            let now_sec = std::time::SystemTime::now()
                                                .duration_since(std::time::UNIX_EPOCH)
                                                .unwrap_or_default()
                                                .as_secs();
                                            let last = self.last_ws_scan_secs.load(std::sync::atomic::Ordering::Relaxed);
                                            if now_sec.saturating_sub(last) >= 3
                                                && self
                                                    .last_ws_scan_secs
                                                    .compare_exchange(
                                                        last,
                                                        now_sec,
                                                        std::sync::atomic::Ordering::AcqRel,
                                                        std::sync::atomic::Ordering::Relaxed,
                                                    )
                                                    .is_ok()
                                            {
                                                let active_makers: Vec<String> = {
                                                    let set = orderbook.active_solana_addresses.read().await;
                                                    set.iter().cloned().collect()
                                                };
                                                self.sync_confirmed_matched_orders(&orderbook).await;
                                                for maker in active_makers {
                                                    self.invalidate_balance_cache(&maker).await;
                                                    self.verify_maker_balances(&orderbook, &maker).await;
                                                }
                                            }
                                        }
                                    }
                                }
                                Ok(Message::Ping(payload)) => {
                                    let _ = write.send(Message::Pong(payload)).await;
                                }
                                Ok(Message::Close(_)) => {
                                    warn!("[SOLANA-WATCHER] Solana WSS stream closed by remote server, reconnecting...");
                                    break;
                                }
                                Err(e) => {
                                    error!("[SOLANA-WATCHER] Solana WSS read error: {}", e);
                                    break;
                                }
                                _ => {}
                            }
                        }
                    }
                    Err(e) => {
                        warn!(
                            "[SOLANA-WATCHER] Failed to connect to Solana WSS ({}): {}. Retrying in 5s...",
                            self.wss_url, e
                        );
                    }
                }
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        })
    }
}

