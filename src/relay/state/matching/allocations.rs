use crate::relay::protocol::RelayOrderSide;
use super::super::types::{HotOrderbookState, TakerAllocation, ORDER_RESERVATION_TTL_SECS};

fn normalize_base_key(addr: &str) -> String {
    let t = addr.trim();
    t.strip_prefix("0x")
        .or_else(|| t.strip_prefix("0X"))
        .unwrap_or(t)
        .to_lowercase()
}

impl HotOrderbookState {
    /// Returns the total USDC atomic micro-units currently committed by this taker in active in-flight swaps (excluding a specific order), TTL protected.
    pub async fn get_taker_allocated_usdc_atomic_excluding(&self, taker_base: &str, exclude_order_id: &str, ttl_secs: u64) -> u64 {
        let clean = normalize_base_key(taker_base);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let alloc_lock = self.taker_allocations_base.read().await;
        if let Some(allocs) = alloc_lock.get(&clean) {
            allocs
                .iter()
                .filter(|a| a.order_id != exclude_order_id && now.saturating_sub(a.matched_at) < ttl_secs)
                .map(|a| a.amount_usdc_atomic)
                .sum()
        } else {
            0
        }
    }

    /// Returns the total USDC atomic micro-units currently committed by this taker in active in-flight swaps (TTL protected)
    pub async fn get_taker_allocated_usdc_atomic(&self, taker_base: &str, ttl_secs: u64) -> u64 {
        self.get_taker_allocated_usdc_atomic_excluding(taker_base, "", ttl_secs).await
    }

    /// Returns the total USDC currently committed by this taker in active in-flight swaps (excluding a specific order), TTL protected.
    pub async fn get_taker_allocated_usdc_excluding(&self, taker_base: &str, exclude_order_id: &str, ttl_secs: u64) -> f64 {
        let total_atomic = self.get_taker_allocated_usdc_atomic_excluding(taker_base, exclude_order_id, ttl_secs).await;
        crate::core::units::atomic_to_usdc(total_atomic)
    }

    /// Returns the total USDC currently committed by this taker in active in-flight swaps (TTL protected)
    pub async fn get_taker_allocated_usdc(&self, taker_base: &str, ttl_secs: u64) -> f64 {
        self.get_taker_allocated_usdc_excluding(taker_base, "", ttl_secs).await
    }

    /// Returns the total TRU atoms currently committed by this taker in active in-flight swaps (excluding a specific order), TTL protected.
    pub async fn get_taker_allocated_tru_excluding(&self, taker_tru: &str, exclude_order_id: &str, ttl_secs: u64) -> u64 {
        let clean = crate::relay::crypto::normalize_to_tru_address(taker_tru.trim());
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let alloc_lock = self.taker_allocations_tru.read().await;
        if let Some(allocs) = alloc_lock.get(&clean) {
            allocs
                .iter()
                .filter(|a| a.order_id != exclude_order_id && now.saturating_sub(a.matched_at) < ttl_secs)
                .map(|a| a.amount_atoms)
                .sum()
        } else {
            0
        }
    }

    /// Returns the total TRU atoms currently committed by this taker in active in-flight swaps (TTL protected)
    pub async fn get_taker_allocated_tru(&self, taker_tru: &str, ttl_secs: u64) -> u64 {
        self.get_taker_allocated_tru_excluding(taker_tru, "", ttl_secs).await
    }

    /// Returns the total USDC atomic micro-units currently committed by this taker on Solana in active in-flight swaps (excluding a specific order), TTL protected.
    pub async fn get_taker_allocated_solana_usdc_atomic_excluding(&self, taker_solana: &str, exclude_order_id: &str, ttl_secs: u64) -> u64 {
        let clean = taker_solana.trim();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let alloc_lock = self.taker_allocations_solana.read().await;
        if let Some(allocs) = alloc_lock.get(clean) {
            allocs
                .iter()
                .filter(|a| a.order_id != exclude_order_id && now.saturating_sub(a.matched_at) < ttl_secs)
                .map(|a| a.amount_usdc_atomic)
                .sum()
        } else {
            0
        }
    }

    /// Returns the total USDC atomic micro-units currently committed by this taker on Solana in active in-flight swaps (TTL protected)
    pub async fn get_taker_allocated_solana_usdc_atomic(&self, taker_solana: &str, ttl_secs: u64) -> u64 {
        self.get_taker_allocated_solana_usdc_atomic_excluding(taker_solana, "", ttl_secs).await
    }

    /// Returns the total USDC currently committed by this taker on Solana in active in-flight swaps (excluding a specific order), TTL protected.
    pub async fn get_taker_allocated_solana_usdc_excluding(&self, taker_solana: &str, exclude_order_id: &str, ttl_secs: u64) -> f64 {
        let total_atomic = self.get_taker_allocated_solana_usdc_atomic_excluding(taker_solana, exclude_order_id, ttl_secs).await;
        crate::core::units::atomic_to_usdc(total_atomic)
    }

    /// Returns the total USDC currently committed by this taker on Solana in active in-flight swaps (TTL protected)
    pub async fn get_taker_allocated_solana_usdc(&self, taker_solana: &str, ttl_secs: u64) -> f64 {
        self.get_taker_allocated_solana_usdc_excluding(taker_solana, "", ttl_secs).await
    }

    /// Tentatively reserves taker allocation before async balance check to eliminate TOCTOU race conditions.
    #[allow(clippy::too_many_arguments)]
    pub async fn reserve_tentative_allocation(
        &self,
        order_id: &str,
        side: &RelayOrderSide,
        chain: &str,
        taker_base: &str,
        taker_solana: Option<&str>,
        taker_tru: &str,
        amount_usdc: f64,
        amount_atoms: u64,
    ) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        match side {
            RelayOrderSide::SellTru => {
                let amount_usdc_atomic = crate::core::units::usdc_to_atomic(amount_usdc).unwrap_or(0);
                if chain.eq_ignore_ascii_case("solana") {
                    if let Some(sol_taker) = taker_solana {
                        let clean = sol_taker.trim().to_string();
                        let mut allocs = self.taker_allocations_solana.write().await;
                        let list = allocs.entry(clean).or_default();
                        list.retain(|a| a.order_id != order_id && now.saturating_sub(a.matched_at) < ORDER_RESERVATION_TTL_SECS);
                        list.push(TakerAllocation {
                            order_id: order_id.to_string(),
                            amount_usdc,
                            amount_usdc_atomic,
                            amount_atoms: 0,
                            matched_at: now,
                        });
                    }
                } else {
                    let clean = normalize_base_key(taker_base);
                    let mut allocs = self.taker_allocations_base.write().await;
                    let list = allocs.entry(clean).or_default();
                    list.retain(|a| a.order_id != order_id && now.saturating_sub(a.matched_at) < ORDER_RESERVATION_TTL_SECS);
                    list.push(TakerAllocation {
                        order_id: order_id.to_string(),
                        amount_usdc,
                        amount_usdc_atomic,
                        amount_atoms: 0,
                        matched_at: now,
                    });
                }
            }
            RelayOrderSide::BuyTru => {
                let clean = crate::relay::crypto::normalize_to_tru_address(taker_tru.trim());
                let mut allocs = self.taker_allocations_tru.write().await;
                let list = allocs.entry(clean).or_default();
                list.retain(|a| a.order_id != order_id && now.saturating_sub(a.matched_at) < ORDER_RESERVATION_TTL_SECS);
                list.push(TakerAllocation {
                    order_id: order_id.to_string(),
                    amount_usdc: 0.0,
                    amount_usdc_atomic: 0,
                    amount_atoms,
                    matched_at: now,
                });
            }
        }
    }

    /// Releases tentative taker allocation if balance check or matching fails.
    pub async fn release_tentative_allocation(
        &self,
        order_id: &str,
        side: &RelayOrderSide,
        chain: &str,
        taker_base: &str,
        taker_solana: Option<&str>,
        taker_tru: &str,
    ) {
        // Never erase an allocation that belongs to an already-committed active reservation for THIS taker,
        // while still releasing a losing concurrent taker's tentative allocation for the same order_id.
        if let Some((_, res_base, res_sol, res_tru)) =
            self.matched_reservations.read().await.get(order_id)
        {
            let same_taker = match side {
                RelayOrderSide::SellTru if chain.eq_ignore_ascii_case("solana") => {
                    res_sol.as_deref().map(str::trim) == taker_solana.map(str::trim)
                }
                RelayOrderSide::SellTru => {
                    normalize_base_key(res_base) == normalize_base_key(taker_base)
                }
                RelayOrderSide::BuyTru => {
                    crate::relay::crypto::normalize_to_tru_address(res_tru.trim())
                        == crate::relay::crypto::normalize_to_tru_address(taker_tru.trim())
                }
            };
            if same_taker {
                return;
            }
        }
        match side {
            RelayOrderSide::SellTru => {
                if chain.eq_ignore_ascii_case("solana") {
                    if let Some(sol_taker) = taker_solana {
                        let clean = sol_taker.trim();
                        let mut allocs = self.taker_allocations_solana.write().await;
                        if let Some(list) = allocs.get_mut(clean) {
                            list.retain(|a| a.order_id != order_id);
                            if list.is_empty() {
                                allocs.remove(clean);
                            }
                        }
                    }
                } else {
                    let clean = normalize_base_key(taker_base);
                    let mut allocs = self.taker_allocations_base.write().await;
                    if let Some(list) = allocs.get_mut(&clean) {
                        list.retain(|a| a.order_id != order_id);
                        if list.is_empty() {
                            allocs.remove(&clean);
                        }
                    }
                }
            }
            RelayOrderSide::BuyTru => {
                let clean = crate::relay::crypto::normalize_to_tru_address(taker_tru.trim());
                let mut allocs = self.taker_allocations_tru.write().await;
                if let Some(list) = allocs.get_mut(&clean) {
                    list.retain(|a| a.order_id != order_id);
                    if list.is_empty() {
                        allocs.remove(&clean);
                    }
                }
            }
        }
    }

    /// Checks if a taker is currently penalized under the anti-griefing cooldown rule
    pub async fn is_taker_penalized(
        &self,
        taker_base: &str,
        taker_solana: Option<&str>,
        taker_tru: &str,
    ) -> Option<u64> {
        let now = std::time::Instant::now();
        let penalties = self.penalized_takers.read().await;
        let b_clean = normalize_base_key(taker_base);
        let b_with_0x = format!("0x{}", b_clean);
        let t = crate::relay::crypto::normalize_to_tru_address(taker_tru.trim());
        let sol = taker_solana.map(|s| s.trim()).filter(|s| !s.is_empty());

        let mut max_remaining: Option<u64> = None;
        let mut check_key = |key: &str| {
            if let Some(until) = penalties.get(key) {
                if *until > now {
                    let rem = until.duration_since(now).as_secs();
                    max_remaining = Some(max_remaining.map_or(rem, |cur| cur.max(rem)));
                }
            }
        };
        if !b_clean.is_empty() {
            check_key(&b_clean);
            check_key(&b_with_0x);
        }
        if let Some(s) = sol {
            check_key(s);
        }
        if !t.is_empty() {
            check_key(&t);
        }
        max_remaining
    }

    /// Checks whether a non-loopback client IP (IPv6 /64 normalized) is temporarily penalized for reservation griefing.
    pub async fn is_ip_penalized(&self, client_ip: Option<std::net::IpAddr>) -> Option<u64> {
        let ip = client_ip
            .map(crate::relay::protection::normalize_rate_limit_ip)
            .filter(|ip| !ip.is_loopback())?;
        let now = std::time::Instant::now();
        let penalties = self.penalized_ips.read().await;
        penalties
            .get(&ip)
            .filter(|until| **until > now)
            .map(|until| until.duration_since(now).as_secs())
    }

    async fn sum_maker_allocated(&self, ids: &[String], side: RelayOrderSide, solana_filter: Option<bool>) -> u64 {
        if ids.is_empty() { return 0; }
        let active_res_ids: std::collections::HashSet<String> =
            self.matched_reservations.read().await.keys().cloned().collect();
        let orders_lock = self.orders.read().await;
        ids.iter().filter_map(|id| {
            orders_lock.get(id).and_then(|o| {
                let chain_ok = solana_filter.is_none_or(|sol| o.chain.eq_ignore_ascii_case("solana") == sol);
                if o.side != side || !chain_ok || (o.is_matched && !active_res_ids.contains(id)) {
                    return None;
                }
                match side {
                    RelayOrderSide::SellTru => Some(crate::core::units::tru_to_atoms(o.amount_tru).unwrap_or(0).saturating_add(crate::relay::utxo_guard::HTLC_TOTAL_FEE_BUFFER_ATOMS)),
                    RelayOrderSide::BuyTru => crate::core::units::usdc_to_atomic(o.amount_usdc).ok(),
                }
            })
        }).fold(0u64, |acc, v| acc.saturating_add(v))
    }

    /// Returns total TRU atoms (+ per-order HTLC fee buffer) locked by active maker SellTru orders.
    pub async fn get_maker_allocated_tru_atoms(&self, maker_tru: &str) -> u64 {
        let clean = crate::relay::crypto::normalize_to_tru_address(maker_tru.trim());
        let ids = self.tru_maker_index.read().await.get(&clean).cloned().unwrap_or_default();
        self.sum_maker_allocated(&ids, RelayOrderSide::SellTru, None).await
    }

    /// Returns total Base USDC atomic units locked by active maker BuyTru orders.
    pub async fn get_maker_allocated_base_usdc_atomic(&self, maker_base: &str) -> u64 {
        let norm = format!("0x{}", normalize_base_key(maker_base));
        let ids = self.get_orders_by_base_maker(&norm).await;
        self.sum_maker_allocated(&ids, RelayOrderSide::BuyTru, Some(false)).await
    }

    /// Returns total Solana SPL-USDC atomic units locked by active maker BuyTru orders.
    pub async fn get_maker_allocated_solana_usdc_atomic(&self, maker_solana: &str) -> u64 {
        let ids = self.get_orders_by_solana_maker(maker_solana).await;
        self.sum_maker_allocated(&ids, RelayOrderSide::BuyTru, Some(true)).await
    }

    /// Returns `(committed_usdc_atomic, has_unconfirmed_lock)` reserved on Base (`!is_solana`)
    /// or Solana (`is_solana`) by active in-flight swaps (`is_matched` maker `BuyTru` orders
    /// plus `taker_allocations_*` `SellTru` reservations) whose `hash160` is NOT yet confirmed
    /// on-chain (`confirmed_onchain_hashes`).
    pub async fn get_unconfirmed_usdc_commitments(
        &self,
        wallet_address: &str,
        is_solana: bool,
        ttl_secs: u64,
    ) -> (u64, bool) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        let (maker_ids, taker_entries): (Vec<String>, Vec<(String, u64)>) = if is_solana {
            let clean = wallet_address.trim();
            let ids = self.get_orders_by_solana_maker(clean).await;
            let t_entries = {
                let allocs = self.taker_allocations_solana.read().await;
                allocs
                    .get(clean)
                    .map(|list| {
                        list.iter()
                            .filter(|a| now.saturating_sub(a.matched_at) < ttl_secs)
                            .map(|a| (a.order_id.clone(), a.amount_usdc_atomic))
                            .collect()
                    })
                    .unwrap_or_default()
            };
            (ids, t_entries)
        } else {
            let clean = normalize_base_key(wallet_address);
            let norm = format!("0x{}", clean);
            let ids = self.get_orders_by_base_maker(&norm).await;
            let t_entries = {
                let allocs = self.taker_allocations_base.read().await;
                allocs
                    .get(&clean)
                    .map(|list| {
                        list.iter()
                            .filter(|a| now.saturating_sub(a.matched_at) < ttl_secs)
                            .map(|a| (a.order_id.clone(), a.amount_usdc_atomic))
                            .collect()
                    })
                    .unwrap_or_default()
            };
            (ids, t_entries)
        };

        if maker_ids.is_empty() && taker_entries.is_empty() {
            return (0, false);
        }

        let onchain = self.confirmed_onchain_hashes.read().await;
        let res_lock = self.matched_reservations.read().await;
        let orders_lock = self.orders.read().await;

        let mut committed = 0u64;
        let mut has_lock = false;
        let mut counted_orders = std::collections::HashSet::new();

        for id in maker_ids {
            if let Some(o) = orders_lock.get(&id) {
                if o.chain.eq_ignore_ascii_case("solana") == is_solana
                    && o.side == RelayOrderSide::BuyTru
                    && o.is_matched
                    && res_lock.contains_key(&id)
                {
                    let h = crate::core::strip_0x_prefix(&o.hash160_hex).trim().to_lowercase();
                    if !onchain.contains(&h) && counted_orders.insert(id) {
                        committed = committed.saturating_add(crate::core::units::usdc_to_atomic(o.amount_usdc).unwrap_or(0));
                        has_lock = true;
                    }
                }
            }
        }

        for (oid, amt_atomic) in taker_entries {
            if counted_orders.contains(&oid) {
                continue;
            }
            if let Some(o) = orders_lock.get(&oid) {
                if o.chain.eq_ignore_ascii_case("solana") == is_solana
                    && o.side == RelayOrderSide::SellTru
                    && o.is_matched
                    && res_lock.contains_key(&oid)
                {
                    let h = crate::core::strip_0x_prefix(&o.hash160_hex).trim().to_lowercase();
                    if !onchain.contains(&h) && counted_orders.insert(oid) {
                        committed = committed.saturating_add(amt_atomic);
                        has_lock = true;
                    }
                }
            }
        }

        (committed, has_lock)
    }
}
