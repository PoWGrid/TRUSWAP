use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use tokio::sync::{broadcast, RwLock};

use crate::relay::protocol::{RelayBroadcastEvent, RelayOrder};
use super::types::HotOrderbookState;

pub const MAX_GLOBAL_ORDERS: usize = 5_000;
pub const MAX_ORDERS_PER_MAKER: usize = 64;

fn norm_hex_id(s: &str) -> String {
    let t = s.trim();
    t.strip_prefix("0x")
        .or_else(|| t.strip_prefix("0X"))
        .unwrap_or(t)
        .to_lowercase()
}

impl HotOrderbookState {
    pub fn new() -> Arc<Self> {
        let (broadcast_tx, _) = broadcast::channel(4096);
        let state = Arc::new(Self {
            orders: RwLock::new(HashMap::new()),
            base_maker_index: RwLock::new(HashMap::new()),
            solana_maker_index: RwLock::new(HashMap::new()),
            tru_maker_index: RwLock::new(HashMap::new()),
            active_evm_addresses: RwLock::new(HashSet::new()),
            active_solana_addresses: RwLock::new(HashSet::new()),
            taker_allocations_base: RwLock::new(HashMap::new()),
            taker_allocations_solana: RwLock::new(HashMap::new()),
            taker_allocations_tru: RwLock::new(HashMap::new()),
            broadcast_tx,
            order_heartbeats: RwLock::new(HashMap::new()),
            session_orders: RwLock::new(HashMap::new()),
            session_makers: RwLock::new(HashMap::new()),
            session_solana_makers: RwLock::new(HashMap::new()),
            session_tru_makers: RwLock::new(HashMap::new()),
            matched_reservations: RwLock::new(HashMap::new()),
            verified_taker_penalty_scope: RwLock::new(HashMap::new()),
            penalized_takers: RwLock::new(HashMap::new()),
            sell_tru_abandonments: RwLock::new(HashMap::new()),
            reservation_client_ips: RwLock::new(HashMap::new()),
            penalized_ips: RwLock::new(HashMap::new()),
            ip_abandonments: RwLock::new(HashMap::new()),
            block_scanner: RwLock::new(None),
            confirmed_onchain_hashes: RwLock::new(HashSet::new()),
            confirmed_onchain_order: RwLock::new(VecDeque::new()),
            consumed_take_sigs: RwLock::new(HashSet::new()),
            consumed_take_sigs_order: RwLock::new(VecDeque::new()),
            maker_submit_locks: tokio::sync::Mutex::new(HashMap::new()),
            backup_store: super::backups::SwapBackupStore::new(),
        });

        // Spawn background heartbeat reaper: if no connection from maker for 60s, prune all their orders
        let reaper_weak = Arc::downgrade(&state);
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(2));
            loop {
                interval.tick().await;
                if let Some(strong) = reaper_weak.upgrade() {
                    let pruned = strong.prune_stale_orders(std::time::Duration::from_secs(60)).await;
                    if !pruned.is_empty() {
                        tracing::info!(
                            "[RELAY-HEARTBEAT] Pruned {} stale order(s) due to 60s maker heartbeat timeout: {:?}",
                            pruned.len(),
                            pruned
                        );
                    }
                } else {
                    break;
                }
            }
        });

        // Spawn background griefing defense reaper: 10-minute timeout on unfulfilled take reservations, 2-minute cooldown
        let grief_reaper_weak = Arc::downgrade(&state);
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(std::time::Duration::from_secs(5));
            loop {
                interval.tick().await;
                if let Some(strong) = grief_reaper_weak.upgrade() {
                    strong.reap_expired_reservations(
                        std::time::Duration::from_secs(super::types::ORDER_RESERVATION_TTL_SECS), // Unified 10-minute reservation TTL
                        std::time::Duration::from_secs(120), // 2-minute cooldown
                    ).await;
                } else {
                    break;
                }
            }
        });

        state
    }

    /// Returns true if this TakeOrder signature set was already consumed on a prior match.
    pub async fn is_take_sig_consumed(&self, fp: &[u8; 32]) -> bool {
        self.consumed_take_sigs.read().await.contains(fp)
    }

    /// Records a consumed TakeOrder signature fingerprint with bounded FIFO retention (10,000 entries).
    pub async fn record_consumed_take_sig(&self, fp: [u8; 32]) {
        const MAX_CONSUMED_SIGS: usize = 10_000;
        let mut set = self.consumed_take_sigs.write().await;
        if set.insert(fp) {
            let mut order = self.consumed_take_sigs_order.write().await;
            order.push_back(fp);
            while order.len() > MAX_CONSUMED_SIGS {
                if let Some(evicted) = order.pop_front() {
                    set.remove(&evicted);
                }
            }
        }
    }

    /// Returns true if an active order already uses the same order_id or hash160_hex (case/0x normalized)
    pub async fn has_order_or_hash(&self, order_id: &str, hash160_hex: &str) -> bool {
        let oid = norm_hex_id(order_id);
        let h = norm_hex_id(hash160_hex);
        let orders_lock = self.orders.read().await;
        orders_lock
            .values()
            .any(|o| norm_hex_id(&o.order_id) == oid || norm_hex_id(&o.hash160_hex) == h)
    }

    /// Atomically checks orderbook capacity, per-maker limits, and order_id/hash160_hex collisions before inserting a verified order
    pub async fn try_add_order(&self, order: RelayOrder) -> Result<(), &'static str> {
        let oid = norm_hex_id(&order.order_id);
        let h = norm_hex_id(&order.hash160_hex);
        let maker_tru = crate::relay::crypto::normalize_to_tru_address(&order.maker_tru_address);
        let maker_base = order.maker_base_address.trim().to_lowercase();
        let maker_sol = order
            .maker_solana_address
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        {
            // Preserve canonical lock order: confirmed_onchain_hashes -> orders.
            let onchain = self.confirmed_onchain_hashes.read().await;
            if onchain.contains(&oid) || onchain.contains(&h) {
                return Err("Order ID or hash160 is already confirmed on-chain");
            }
            let mut orders_lock = self.orders.write().await;
            if orders_lock
                .values()
                .any(|o| norm_hex_id(&o.order_id) == oid || norm_hex_id(&o.hash160_hex) == h)
            {
                return Err("Order ID or hash160 is already active in the orderbook");
            }
            if orders_lock.len() >= MAX_GLOBAL_ORDERS {
                return Err("Orderbook global capacity limit reached");
            }
            let maker_count = orders_lock
                .values()
                .filter(|o| {
                    (!maker_tru.is_empty()
                        && crate::relay::crypto::normalize_to_tru_address(&o.maker_tru_address) == maker_tru)
                        || (!maker_base.is_empty()
                            && o.maker_base_address.trim().eq_ignore_ascii_case(&maker_base))
                        || maker_sol.is_some_and(|s| {
                            o.maker_solana_address
                                .as_deref()
                                .map(str::trim)
                                == Some(s)
                        })
                })
                .count();
            if maker_count >= MAX_ORDERS_PER_MAKER {
                return Err("Maker active order limit reached");
            }
            orders_lock.insert(order.order_id.clone(), order.clone());
        }
        self.finish_add_order(order).await;
        Ok(())
    }

    /// Adds a verified order into the in-memory orderbook and updates all indices
    pub async fn add_order(&self, order: RelayOrder) {
        self.orders.write().await.insert(order.order_id.clone(), order.clone());
        self.finish_add_order(order).await;
    }

    async fn finish_add_order(&self, order: RelayOrder) {
        let order_id = order.order_id.clone();
        if !self.orders.read().await.contains_key(&order_id) {
            return;
        }
        let base_maker = order.maker_base_address.trim().to_lowercase();
        let tru_maker = crate::relay::crypto::normalize_to_tru_address(&order.maker_tru_address);

        if !base_maker.is_empty() {
            let mut base_idx = self.base_maker_index.write().await;
            let vec = base_idx.entry(base_maker.clone()).or_default();
            if !vec.contains(&order_id) { vec.push(order_id.clone()); }
        }
        {
            let mut tru_idx = self.tru_maker_index.write().await;
            let vec = tru_idx.entry(tru_maker).or_default();
            if !vec.contains(&order_id) { vec.push(order_id.clone()); }
        }
        if let Some(clean_sol) = order.maker_solana_address.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let mut sol_idx = self.solana_maker_index.write().await;
            let vec = sol_idx.entry(clean_sol.to_string()).or_default();
            if !vec.contains(&order_id) { vec.push(order_id.clone()); }
            self.active_solana_addresses.write().await.insert(clean_sol.to_string());
        }
        if !base_maker.is_empty() {
            self.active_evm_addresses.write().await.insert(base_maker);
        }
        self.order_heartbeats
            .write()
            .await
            .insert(order_id.clone(), std::time::Instant::now());
        // Hold `orders` read lock across the broadcast check so a concurrent remove_order cannot
        // emit OrderRemoved before our OrderAdded broadcast.
        let still_present = {
            let orders_read = self.orders.read().await;
            if orders_read.contains_key(&order_id) {
                let _ = self.broadcast_tx.send(RelayBroadcastEvent::OrderAdded(order.clone()));
                true
            } else {
                false
            }
        };
        if !still_present {
            self.cleanup_removed_order(&order, &order_id, "Cancelled before index completion").await;
        }
    }

    async fn cleanup_removed_order(&self, order: &RelayOrder, order_id: &str, reason: &str) {
        let canonical_id = &order.order_id;
        let base_maker = order.maker_base_address.trim().to_lowercase();
        let tru_maker = crate::relay::crypto::normalize_to_tru_address(&order.maker_tru_address);

        // Prune from session_orders BEFORE heartbeats so touch_session never resurrects dead order IDs
        {
            let mut session_orders = self.session_orders.write().await;
            for set in session_orders.values_mut() {
                set.remove(canonical_id);
                set.remove(order_id);
            }
            session_orders.retain(|_, set| !set.is_empty());
        }

        // Prune from heartbeats
        {
            let mut heartbeats = self.order_heartbeats.write().await;
            heartbeats.remove(canonical_id);
            heartbeats.remove(order_id);
        }

        // Prune from base index
        if !base_maker.is_empty() {
            let mut base_index_lock = self.base_maker_index.write().await;
            if let Some(list) = base_index_lock.get_mut(&base_maker) {
                list.retain(|id| id != canonical_id && id != order_id);
                if list.is_empty() {
                    base_index_lock.remove(&base_maker);
                    let mut evm_set_lock = self.active_evm_addresses.write().await;
                    evm_set_lock.remove(&base_maker);
                }
            }
        }

        // Prune from TRU index
        {
            let mut tru_index_lock = self.tru_maker_index.write().await;
            if let Some(list) = tru_index_lock.get_mut(&tru_maker) {
                list.retain(|id| id != canonical_id && id != order_id);
                if list.is_empty() {
                    tru_index_lock.remove(&tru_maker);
                }
            }
        }

        // Prune from Solana index
        if let Some(ref sol_maker) = order.maker_solana_address {
            let clean_sol = sol_maker.trim();
            let mut sol_index_lock = self.solana_maker_index.write().await;
            if let Some(list) = sol_index_lock.get_mut(clean_sol) {
                list.retain(|id| id != canonical_id && id != order_id);
                if list.is_empty() {
                    sol_index_lock.remove(clean_sol);
                    let mut sol_active = self.active_solana_addresses.write().await;
                    sol_active.remove(clean_sol);
                }
            }
        }

        // Prune from Taker allocation indices & reservation metadata
        {
            let mut base_allocs = self.taker_allocations_base.write().await;
            for list in base_allocs.values_mut() {
                list.retain(|a| a.order_id != *canonical_id && a.order_id != order_id);
            }
            base_allocs.retain(|_, list| !list.is_empty());

            let mut sol_allocs = self.taker_allocations_solana.write().await;
            for list in sol_allocs.values_mut() {
                list.retain(|a| a.order_id != *canonical_id && a.order_id != order_id);
            }
            sol_allocs.retain(|_, list| !list.is_empty());

            let mut tru_allocs = self.taker_allocations_tru.write().await;
            for list in tru_allocs.values_mut() {
                list.retain(|a| a.order_id != *canonical_id && a.order_id != order_id);
            }
            tru_allocs.retain(|_, list| !list.is_empty());

            let mut res_lock = self.matched_reservations.write().await;
            res_lock.remove(canonical_id);
            res_lock.remove(order_id);

            let mut res_ips = self.reservation_client_ips.write().await;
            res_ips.remove(canonical_id);
            res_ips.remove(order_id);

            let mut scope_lock = self.verified_taker_penalty_scope.write().await;
            scope_lock.remove(canonical_id);
            scope_lock.remove(order_id);
        }

        // Notify all subscribers
        let _ = self.broadcast_tx.send(RelayBroadcastEvent::OrderRemoved {
            order_id: canonical_id.clone(),
            reason: reason.to_string(),
        });
    }

    /// Atomically verifies an order is unmatched/unconfirmed (or has an expired reservation) and removes it.
    pub async fn try_cancel_order(
        &self,
        target_order_id: &str,
        reason: &str,
    ) -> Result<RelayOrder, (&'static str, &'static str)> {
        let clean_target = norm_hex_id(target_order_id);
        // Check BlockScanner for an already-locked/settled TRU HTLC before allowing cancel.
        let scanner_opt = self.block_scanner.read().await.clone();
        if let Some(scanner) = scanner_opt {
            // Only treat a TRU HTLC on-chain as blocking cancellation when the order is MATCHED
            // and the scanned TRU HTLC actually matches the order's expected amount and participant address.
            let maybe_matched = {
                let res_lock = self.matched_reservations.read().await;
                let orders_read = self.orders.read().await;
                orders_read
                    .get(target_order_id)
                    .or_else(|| {
                        orders_read.values().find(|o| {
                            norm_hex_id(&o.order_id) == clean_target
                                || norm_hex_id(&o.hash160_hex) == clean_target
                        })
                    })
                    .filter(|o| o.is_matched)
                    .map(|o| {
                        let taker_tru = res_lock
                            .get(&o.order_id)
                            .map(|(_, _, _, t)| crate::relay::crypto::normalize_to_tru_address(t))
                            .unwrap_or_default();
                        (
                            norm_hex_id(&o.hash160_hex),
                            o.side,
                            crate::core::units::tru_to_atoms(o.amount_tru).unwrap_or(u64::MAX),
                            crate::relay::crypto::normalize_to_tru_address(&o.maker_tru_address),
                            taker_tru,
                        )
                    })
            };
            if let Some((h160_hex, side, exp_atoms, maker_tru, taker_tru)) = maybe_matched {
                let confirmed_real = scanner.get_all_swaps().await.iter().any(|s| {
                    if !s.hash160_hex.eq_ignore_ascii_case(&h160_hex) || exp_atoms == 0 || s.amount_atoms < exp_atoms {
                        return false;
                    }
                    let Ok(raw) = hex::decode(s.raw_script.trim()) else {
                        return false;
                    };
                    let Some(htlc) = crate::core::script::inspect_canonical_htlc_script(&raw) else {
                        return false;
                    };
                    let claim_addr = crate::core::keys::pkh_to_tru_address(&crate::core::keys::hash160(&htlc.claim_pubkey));
                    let refund_addr = crate::core::keys::pkh_to_tru_address(&crate::core::keys::hash160(&htlc.refund_pubkey));
                    match side {
                        crate::relay::protocol::RelayOrderSide::SellTru => {
                            refund_addr == maker_tru && (taker_tru.is_empty() || claim_addr == taker_tru)
                        }
                        crate::relay::protocol::RelayOrderSide::BuyTru => {
                            claim_addr == maker_tru && (taker_tru.is_empty() || refund_addr == taker_tru)
                        }
                    }
                });
                if confirmed_real {
                    self.mark_onchain_confirmed(&h160_hex).await;
                    return Err((
                        "ORDER_CONFIRMED_ONCHAIN",
                        "Cannot cancel an order whose HTLC swap is already confirmed on-chain",
                    ));
                }
            }
        }
        let removed = {
            // Preserve global lock acquisition order: confirmed_onchain_hashes -> matched_reservations -> orders.
            let onchain = self.confirmed_onchain_hashes.read().await;
            let res_lock = self.matched_reservations.read().await;
            let mut orders_lock = self.orders.write().await;

            let canonical_key = if orders_lock.contains_key(target_order_id) {
                target_order_id.to_string()
            } else if let Some(k) = orders_lock
                .values()
                .find(|o| norm_hex_id(&o.order_id) == clean_target || norm_hex_id(&o.hash160_hex) == clean_target)
                .map(|o| o.order_id.clone())
            {
                k
            } else {
                return Err((
                    "ORDER_NOT_FOUND",
                    "Order does not exist or has already been filled/removed",
                ));
            };

            let Some(current) = orders_lock.get(&canonical_key) else {
                return Err((
                    "ORDER_NOT_FOUND",
                    "Order does not exist or has already been filled/removed",
                ));
            };
            // Only protect MATCHED orders from cancellation via confirmed_onchain_hashes.
            if current.is_matched
                && (onchain.contains(&norm_hex_id(&current.hash160_hex))
                    || onchain.contains(&norm_hex_id(&current.order_id)))
            {
                return Err((
                    "ORDER_CONFIRMED_ONCHAIN",
                    "Cannot cancel an order whose HTLC swap is already confirmed on-chain",
                ));
            }
            if current.is_matched {
                let is_expired_res = res_lock
                    .get(&current.order_id)
                    .map(|(matched_at, _, _, _)| {
                        std::time::Instant::now().duration_since(*matched_at)
                            >= std::time::Duration::from_secs(super::types::ORDER_RESERVATION_TTL_SECS)
                    })
                    .unwrap_or(false);
                if !is_expired_res {
                    return Err((
                        "ORDER_MATCHED",
                        "Cannot cancel an order that is currently matched and executing a trade reservation",
                    ));
                }
            }

            orders_lock.remove(&canonical_key)
        };

        let Some(order) = removed else {
            return Err((
                "ORDER_NOT_FOUND",
                "Order does not exist or has already been filled/removed",
            ));
        };
        self.cleanup_removed_order(&order, target_order_id, reason).await;
        Ok(order)
    }

    /// Atomically removes an order ONLY if it is still unmatched (prevents TOCTOU pruning of matched trades
    /// while ensuring unmatched resting orders can never become permanent zombies).
    pub async fn remove_order_if_unmatched(&self, order_id: &str, reason: &str) -> Option<RelayOrder> {
        let removed = {
            let mut orders_lock = self.orders.write().await;
            let canonical_key = if orders_lock.contains_key(order_id) {
                Some(order_id.to_string())
            } else {
                let clean = norm_hex_id(order_id);
                orders_lock.keys().find(|k| norm_hex_id(k) == clean).cloned()
            };
            let key = canonical_key?;
            let can_remove = orders_lock.get(&key).is_some_and(|o| !o.is_matched);
            if can_remove {
                orders_lock.remove(&key)
            } else {
                None
            }
        };

        if let Some(ref order) = removed {
            self.cleanup_removed_order(order, order_id, reason).await;
        }

        removed
    }

    /// Removes an order by ID and purges it from all index structures
    pub async fn remove_order(&self, order_id: &str, reason: &str) -> Option<RelayOrder> {
        let removed = {
            let mut orders_lock = self.orders.write().await;
            if let Some(o) = orders_lock.remove(order_id) {
                Some(o)
            } else {
                let clean = norm_hex_id(order_id);
                let found_key = orders_lock.keys().find(|k| norm_hex_id(k) == clean).cloned();
                found_key.and_then(|k| orders_lock.remove(&k))
            }
        };

        if let Some(ref order) = removed {
            self.cleanup_removed_order(order, order_id, reason).await;
        }

        removed
    }

    /// Returns all active, unmatched orders currently held in memory
    pub async fn get_snapshot(&self) -> Vec<RelayOrder> {
        let orders_lock = self.orders.read().await;
        orders_lock.values().filter(|o| !o.is_matched).cloned().collect()
    }

    /// Retrieves all active order IDs associated with a specific EVM maker address
    pub async fn get_orders_by_base_maker(&self, base_address: &str) -> Vec<String> {
        let base_index_lock = self.base_maker_index.read().await;
        base_index_lock
            .get(&base_address.to_lowercase())
            .cloned()
            .unwrap_or_default()
    }

    /// Retrieves all active order IDs associated with a specific Solana maker address
    pub async fn get_orders_by_solana_maker(&self, solana_address: &str) -> Vec<String> {
        let sol_index_lock = self.solana_maker_index.read().await;
        sol_index_lock
            .get(solana_address.trim())
            .cloned()
            .unwrap_or_default()
    }

    /// Associates a block scanner instance for on-chain lock verifications
    pub async fn set_block_scanner(&self, scanner: Arc<crate::tru_p2p::BlockScanner>) {
        let mut lock = self.block_scanner.write().await;
        *lock = Some(scanner);
    }

    /// Marks an on-chain hash160 as actively confirmed on Base, Solana, or TRU (FIFO-bounded at 50k).
    pub async fn mark_onchain_confirmed(&self, hash160_hex: &str) {
        let clean = norm_hex_id(hash160_hex);
        let mut set = self.confirmed_onchain_hashes.write().await;
        if set.contains(&clean) {
            return;
        }
        let mut order = self.confirmed_onchain_order.write().await;
        while set.len() >= 50_000 {
            if let Some(oldest) = order.pop_front() {
                set.remove(&oldest);
            } else {
                set.clear();
                break;
            }
        }
        if set.insert(clean.clone()) {
            order.push_back(clean);
        }
    }

    /// Checks if a given hash160 has been marked as confirmed on-chain
    pub async fn is_onchain_confirmed(&self, hash160_hex: &str) -> bool {
        let clean = norm_hex_id(hash160_hex);
        let set = self.confirmed_onchain_hashes.read().await;
        set.contains(&clean)
    }
}
