
use super::types::HotOrderbookState;

pub const MAX_SESSION_MAKERS: usize = 16;

fn norm_base_hex(raw: &str) -> String {
    let t = raw.trim();
    t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")).unwrap_or(t).to_string()
}

impl HotOrderbookState {
    /// Registers a newly submitted order with a specific WebSocket session
    pub async fn register_session_order(&self, session_id: u64, order_id: &str, maker_base: &str, maker_tru: &str) {
        let clean_b = norm_base_hex(maker_base);
        let clean_base = if clean_b.len() == 40 && hex::decode(&clean_b).is_ok() {
            format!("0x{}", clean_b.to_lowercase())
        } else {
            String::new()
        };
        let clean_tru = crate::relay::crypto::normalize_to_tru_address(maker_tru);
        {
            let mut session_orders = self.session_orders.write().await;
            let entry = session_orders.entry(session_id).or_default();
            if entry.len() < 256 {
                entry.insert(order_id.to_string());
            }
        }
        if !clean_base.is_empty() {
            let mut session_makers = self.session_makers.write().await;
            let entry = session_makers.entry(session_id).or_default();
            if entry.len() < MAX_SESSION_MAKERS {
                entry.insert(clean_base);
            }
        }
        if !clean_tru.is_empty() && crate::core::script::is_valid_tru_destination(&clean_tru) {
            let mut session_tru = self.session_tru_makers.write().await;
            let entry = session_tru.entry(session_id).or_default();
            if entry.len() < MAX_SESSION_MAKERS {
                entry.insert(clean_tru);
            }
        }
        if self.orders.read().await.contains_key(order_id) {
            let mut heartbeats = self.order_heartbeats.write().await;
            heartbeats.insert(order_id.to_string(), std::time::Instant::now());
        }
    }

    /// Associates a Base maker address with an existing WebSocket session (e.g. on client reconnect / heartbeat)
    pub async fn associate_session_maker(&self, session_id: u64, maker_base: &str) {
        let clean = norm_base_hex(maker_base);
        if clean.len() == 40 && hex::decode(&clean).is_ok() {
            let clean_base = format!("0x{}", clean.to_lowercase());
            let mut session_makers = self.session_makers.write().await;
            let entry = session_makers.entry(session_id).or_default();
            if entry.len() < MAX_SESSION_MAKERS {
                entry.insert(clean_base);
            }
        }
        self.touch_session(session_id).await;
    }

    /// Associates a Solana maker address with an existing WebSocket session (e.g. on client reconnect / heartbeat)
    pub async fn associate_session_maker_solana(&self, session_id: u64, maker_sol: &str) {
        let clean_sol = maker_sol.trim();
        if clean_sol.len() >= 32 && clean_sol.len() <= 44 && crate::core::keys::base58_decode(clean_sol).map(|b| b.len() == 32).unwrap_or(false) {
            let mut session_sol = self.session_solana_makers.write().await;
            let entry = session_sol.entry(session_id).or_default();
            if entry.len() < MAX_SESSION_MAKERS {
                entry.insert(clean_sol.to_string());
            }
        }
        self.touch_session(session_id).await;
    }

    /// Associates a TRU maker address with an existing WebSocket session (e.g. on client reconnect / heartbeat)
    pub async fn associate_session_maker_tru(&self, session_id: u64, maker_tru: &str) {
        let clean_tru = crate::relay::crypto::normalize_to_tru_address(maker_tru);
        if !clean_tru.is_empty() && crate::core::script::is_valid_tru_destination(&clean_tru) {
            let mut session_tru = self.session_tru_makers.write().await;
            let entry = session_tru.entry(session_id).or_default();
            if entry.len() < MAX_SESSION_MAKERS {
                entry.insert(clean_tru);
            }
        }
        self.touch_session(session_id).await;
    }

    /// Touches the heartbeat timestamp for all orders associated with a WebSocket session
    pub async fn touch_session(&self, session_id: u64) {
        let now = std::time::Instant::now();
        let direct_orders = {
            let s_orders = self.session_orders.read().await;
            s_orders.get(&session_id).cloned().unwrap_or_default()
        };

        let base_makers = {
            let s_makers = self.session_makers.read().await;
            s_makers.get(&session_id).cloned().unwrap_or_default()
        };

        let solana_makers = {
            let s_sol = self.session_solana_makers.read().await;
            s_sol.get(&session_id).cloned().unwrap_or_default()
        };

        let tru_makers = {
            let s_tru = self.session_tru_makers.read().await;
            s_tru.get(&session_id).cloned().unwrap_or_default()
        };

        let mut all_orders_to_touch = direct_orders;
        if !base_makers.is_empty() {
            let base_idx = self.base_maker_index.read().await;
            for maker in base_makers {
                if let Some(orders) = base_idx.get(&maker) {
                    for o in orders {
                        all_orders_to_touch.insert(o.clone());
                    }
                }
            }
        }

        if !solana_makers.is_empty() {
            let sol_idx = self.solana_maker_index.read().await;
            for maker in solana_makers {
                if let Some(orders) = sol_idx.get(&maker) {
                    for o in orders {
                        all_orders_to_touch.insert(o.clone());
                    }
                }
            }
        }

        if !tru_makers.is_empty() {
            let tru_idx = self.tru_maker_index.read().await;
            for maker in tru_makers {
                if let Some(orders) = tru_idx.get(&maker) {
                    for o in orders {
                        all_orders_to_touch.insert(o.clone());
                    }
                }
            }
        }

        if !all_orders_to_touch.is_empty() {
            let active_ids: Vec<String> = {
                let orders_read = self.orders.read().await;
                all_orders_to_touch
                    .into_iter()
                    .filter(|id| orders_read.contains_key(id))
                    .collect()
            };
            if !active_ids.is_empty() {
                let mut heartbeats = self.order_heartbeats.write().await;
                for id in active_ids {
                    heartbeats.insert(id, now);
                }
            }
        }
    }

    /// Releases a closed WebSocket session from the tracking structures (orders remain subject to 60s timeout)
    pub async fn release_session(&self, session_id: u64) {
        let mut session_orders = self.session_orders.write().await;
        session_orders.remove(&session_id);
        let mut session_makers = self.session_makers.write().await;
        session_makers.remove(&session_id);
        let mut session_sol = self.session_solana_makers.write().await;
        session_sol.remove(&session_id);
        let mut session_tru = self.session_tru_makers.write().await;
        session_tru.remove(&session_id);
    }

    /// Prunes all unmatched orders whose makers have had no communication for longer than `timeout`
    /// or whose timelock is within 900s of expiry.
    pub async fn prune_stale_orders(&self, timeout: std::time::Duration) -> Vec<(String, String)> {
        let now = std::time::Instant::now();
        let now_sec = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        let stale_order_ids: Vec<(String, String, &'static str)> = {
            let orders = self.orders.read().await;
            let heartbeats = self.order_heartbeats.read().await;
            orders
                .iter()
                .filter_map(|(id, o)| {
                    if o.is_matched {
                        return None;
                    }
                    if o.timelock > 0 && (o.timelock as u64) <= now_sec.saturating_add(900) {
                        return Some((
                            id.clone(),
                            o.maker_base_address.clone(),
                            "Order timelock expired",
                        ));
                    }
                    let heartbeat_stale = if let Some(last) = heartbeats.get(id) {
                        now.duration_since(*last) >= timeout
                    } else {
                        // Fallback: if order has no explicit heartbeat, check created_at age
                        now_sec.saturating_sub(o.created_at) >= timeout.as_secs()
                    };
                    if heartbeat_stale {
                        Some((
                            id.clone(),
                            o.maker_base_address.clone(),
                            "Maker disconnected (no communication for 60s)",
                        ))
                    } else {
                        None
                    }
                })
                .collect()
        };

        let mut pruned = Vec::new();
        for (order_id, maker_base, reason) in stale_order_ids {
            if self.remove_order_if_unmatched(&order_id, reason).await.is_some() {
                pruned.push((order_id, maker_base));
            }
        }
        pruned
    }
}
