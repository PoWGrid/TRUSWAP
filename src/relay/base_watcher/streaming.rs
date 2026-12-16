use std::sync::Arc;
use std::time::Duration;
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use crate::relay::ws_connect::connect_ws_happy_eyeballs;
use tokio_tungstenite::tungstenite::Message;
use tracing::{debug, error, info, warn};

use crate::config::RelayMode;
use crate::relay::state::HotOrderbookState;
use super::types::BaseWatcher;

impl BaseWatcher {
    /// Fetches block details with transactions by block number hex
    pub(crate) async fn fetch_block_transactions(&self, block_hex: &str) -> Result<Vec<(String, String)>, String> {
        let payload = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 100,
            "method": "eth_getBlockByNumber",
            "params": [block_hex, true]
        });

        let body = self.send_rpc(&payload).await.map_err(|e| format!("Failed to fetch block: {}", e))?;
        let mut tx_participants = Vec::new();

        if let Some(block) = body.get("result") {
            if let Some(txs) = block.get("transactions").and_then(|t| t.as_array()) {
                for tx in txs {
                    let from = tx.get("from").and_then(|f| f.as_str()).unwrap_or("").to_lowercase();
                    let to = tx.get("to").and_then(|t| t.as_str()).unwrap_or("").to_lowercase();
                    if !from.is_empty() {
                        tx_participants.push((from, to));
                    }
                }
            }
        }
        Ok(tx_participants)
    }

    /// Starts the watcher background task
    pub fn start(self: Arc<Self>, orderbook: Arc<HotOrderbookState>) -> tokio::task::JoinHandle<()> {
        match self.relay_mode {
            RelayMode::Blazing => self.start_blazing_polling(orderbook),
            RelayMode::UltraBlazing => self.start_ultrablazing_streaming(orderbook),
        }
    }

    /// Standard mode: Polls active makers periodically
    fn start_blazing_polling(
        self: Arc<Self>,
        orderbook: Arc<HotOrderbookState>,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            info!("[BASE-WATCHER] Starting standard polling loop (5s interval)");
            let mut interval = tokio::time::interval(Duration::from_secs(5));

            loop {
                interval.tick().await;

                let active_makers: Vec<String> = {
                    let set = orderbook.active_evm_addresses.read().await;
                    set.iter().cloned().collect()
                };

                self.sync_confirmed_matched_orders(&orderbook).await;
                for maker in active_makers {
                    self.verify_maker_balances(&orderbook, &maker).await;
                }
            }
        })
    }

    /// Production mode: Streams new blocks via WebSocket
    fn start_ultrablazing_streaming(
        self: Arc<Self>,
        orderbook: Arc<HotOrderbookState>,
    ) -> tokio::task::JoinHandle<()> {
        let self_sweep = Arc::clone(&self);
        let ob_sweep = Arc::clone(&orderbook);

        // Fallback safety sweep every 10s (30s full balance refresh; on-chain HTLC confirmation every tick when matched orders pending)
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(10));
            let mut tick_count: u64 = 0;
            loop {
                interval.tick().await;
                tick_count = tick_count.wrapping_add(1);
                self_sweep.sync_confirmed_matched_orders(&ob_sweep).await;
                if tick_count % 3 == 1 {
                    let active_makers: Vec<String> = {
                        let set = ob_sweep.active_evm_addresses.read().await;
                        set.iter().cloned().collect()
                    };
                    for maker in active_makers {
                        self_sweep.verify_maker_balances(&ob_sweep, &maker).await;
                    }
                }
            }
        });

        tokio::spawn(async move {
            info!("[BASE-WATCHER] Starting highload real-time WSS stream to {}", self.wss_url);

            loop {
                match connect_ws_happy_eyeballs(&self.wss_url).await {
                    Ok((ws_stream, _)) => {
                        info!("[BASE-WATCHER] Connected to Base WebSocket. Subscribing to newHeads...");
                        let (mut write, mut read) = ws_stream.split();

                        let sub_payload = serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": 1,
                            "method": "eth_subscribe",
                            "params": ["newHeads"]
                        });

                        if let Err(e) = write.send(Message::Text(sub_payload.to_string())).await {
                            error!("[BASE-WATCHER] Failed to send newHeads subscription: {}", e);
                            tokio::time::sleep(Duration::from_secs(3)).await;
                            continue;
                        }

                        loop {
                            let next_msg = tokio::time::timeout(Duration::from_secs(45), read.next()).await;
                            let msg_result = match next_msg {
                                Ok(Some(res)) => res,
                                Ok(None) => {
                                    warn!("[BASE-WATCHER] WebSocket stream ended by remote peer, reconnecting...");
                                    break;
                                }
                                Err(_) => {
                                    warn!("[BASE-WATCHER] WebSocket idle timeout (45s without activity), reconnecting...");
                                    break;
                                }
                            };
                            match msg_result {
                                Ok(Message::Text(text)) => {
                                    if let Ok(v) = serde_json::from_str::<Value>(&text) {
                                        if let Some(params) = v.get("params") {
                                            if let Some(result) = params.get("result") {
                                                if let Some(block_hex) = result.get("number").and_then(|n| n.as_str()) {
                                                    debug!("[BASE-WATCHER] New Base block header: {}", block_hex);

                                                    // Fetch full block transactions
                                                    match self.fetch_block_transactions(block_hex).await {
                                                        Ok(participants) => {
                                                            let active_set = orderbook.active_evm_addresses.read().await;
                                                            let mut matched_makers = Vec::new();

                                                            // O(1) in-memory check for every transaction in the block
                                                            for (from, to) in participants {
                                                                if active_set.contains(&from) {
                                                                    matched_makers.push(from);
                                                                }
                                                                if active_set.contains(&to) {
                                                                    matched_makers.push(to);
                                                                }
                                                            }
                                                            drop(active_set);

                                                            matched_makers.sort_unstable();
                                                            matched_makers.dedup();

                                                            // Sync confirmed HTLC locks BEFORE pruning maker balances so newly locked
                                                            // matched swaps are not double-counted against resting BuyTru orders.
                                                            self.sync_confirmed_matched_orders(&orderbook).await;
                                                            for maker in matched_makers {
                                                                info!("[BASE-WATCHER] O(1) Match: Active maker {} active in block {}", maker, block_hex);
                                                                self.invalidate_balance_cache(&maker).await;
                                                                self.verify_maker_balances(&orderbook, &maker).await;
                                                            }
                                                        }
                                                        Err(e) => {
                                                            debug!("[BASE-WATCHER] Failed to inspect block {}: {}", block_hex, e);
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                Ok(Message::Ping(payload)) => {
                                    let _ = write.send(Message::Pong(payload)).await;
                                }
                                Ok(Message::Close(_)) => {
                                    warn!("[BASE-WATCHER] WebSocket closed by remote server, reconnecting...");
                                    break;
                                }
                                Err(e) => {
                                    warn!("[BASE-WATCHER] WebSocket error: {}, reconnecting...", e);
                                    break;
                                }
                                _ => {}
                            }
                        }
                    }
                    Err(e) => {
                        warn!("[BASE-WATCHER] Failed to connect to Base WSS ({}): {}. Retrying in 5s...", self.wss_url, e);
                        tokio::time::sleep(Duration::from_secs(5)).await;
                    }
                }
            }
        })
    }
}
