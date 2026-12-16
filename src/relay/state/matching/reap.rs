use std::collections::{HashMap, HashSet};

use crate::relay::protocol::{RelayBroadcastEvent, RelayOrderSide};
use super::super::types::HotOrderbookState;

impl HotOrderbookState {
    /// Records which taker addresses were cryptographically verified for `order_id`
    pub async fn record_verified_taker_penalty_scope(&self, order_id: &str, scope: (bool, bool, bool)) {
        self.verified_taker_penalty_scope
            .write()
            .await
            .insert(order_id.to_string(), scope);
    }

    /// Associates a non-loopback client IP (IPv6 /64 normalized) with `order_id` so rotating burner pubkeys or /128 IIDs cannot bypass griefing penalties.
    pub async fn record_reservation_ip(&self, order_id: &str, client_ip: Option<std::net::IpAddr>) {
        if let Some(ip) = client_ip
            .map(crate::relay::protection::normalize_rate_limit_ip)
            .filter(|ip| !ip.is_loopback())
        {
            self.reservation_client_ips
                .write()
                .await
                .insert(order_id.to_string(), ip);
        }
    }

    /// Reaps expired reservations where taker failed to lock on-chain,
    /// checks block_scanner to ensure genuine on-chain trades are not penalized or resurrected,
    /// reverts is_matched back to false, restores unfulfilled order to public orderbook,
    /// and assigns an anti-griefing penalty to the offending taker address.
    pub async fn reap_expired_reservations(
        &self,
        reservation_ttl: std::time::Duration,
        penalty_duration: std::time::Duration,
    ) {
        let now = std::time::Instant::now();
        let mut expired = Vec::new();
        let mut confirmed_swaps = Vec::new();

        // Prune expired penalties to prevent memory leaks
        {
            let mut penalties = self.penalized_takers.write().await;
            penalties.retain(|_, until| *until > now);
            let mut ip_penalties = self.penalized_ips.write().await;
            ip_penalties.retain(|_, until| *until > now);
        }

        let scanner_opt = self.block_scanner.read().await.clone();
        struct ReapEntry {
            order_id: String,
            clean_hash: String,
            in_onchain_set: bool,
            ttl_expired: bool,
            taker_base: String,
            taker_solana: Option<String>,
            taker_tru: String,
            side: Option<crate::relay::protocol::RelayOrderSide>,
            exp_tru_atoms: u64,
            maker_tru: String,
        }
        let candidates: Vec<ReapEntry> = {
            let onchain_set = self.confirmed_onchain_hashes.read().await;
            let res_lock = self.matched_reservations.read().await;
            let orders_read = self.orders.read().await;
            res_lock
                .iter()
                .map(|(order_id, (matched_at, taker_base, taker_solana, taker_tru))| {
                    let order_opt = orders_read.get(order_id);
                    let clean_hash = order_opt
                        .map(|o| crate::core::strip_0x_prefix(&o.hash160_hex).to_lowercase())
                        .unwrap_or_default();
                    let in_onchain_set = !clean_hash.is_empty() && onchain_set.contains(&clean_hash);
                    let ttl_expired = now.duration_since(*matched_at) >= reservation_ttl;
                    ReapEntry {
                        order_id: order_id.clone(),
                        clean_hash,
                        in_onchain_set,
                        ttl_expired,
                        taker_base: taker_base.clone(),
                        taker_solana: taker_solana.clone(),
                        taker_tru: taker_tru.clone(),
                        side: order_opt.map(|o| o.side),
                        exp_tru_atoms: order_opt
                            .and_then(|o| crate::core::units::tru_to_atoms(o.amount_tru).ok())
                            .unwrap_or(0),
                        maker_tru: order_opt
                            .map(|o| crate::relay::crypto::normalize_to_tru_address(&o.maker_tru_address))
                            .unwrap_or_default(),
                    }
                })
                .collect()
        };

        let all_tru_swaps = if let Some(ref scanner) = scanner_opt {
            Some(scanner.get_all_swaps().await)
        } else {
            None
        };

        let mut confirmed_ids = HashSet::new();
        let mut to_remove_ids = Vec::new();
        for entry in candidates {
            let scanner_confirmed = if !entry.in_onchain_set && !entry.clean_hash.is_empty() {
                if let (Some(swaps), Some(side)) = (all_tru_swaps.as_deref(), entry.side) {
                    let norm_taker_tru = crate::relay::crypto::normalize_to_tru_address(&entry.taker_tru);
                    swaps.iter().any(|s| {
                        if !s.hash160_hex.eq_ignore_ascii_case(&entry.clean_hash)
                            || entry.exp_tru_atoms == 0
                            || s.amount_atoms < entry.exp_tru_atoms
                        {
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
                                refund_addr == entry.maker_tru
                                    && (norm_taker_tru.is_empty() || claim_addr == norm_taker_tru)
                            }
                            crate::relay::protocol::RelayOrderSide::BuyTru => {
                                claim_addr == entry.maker_tru
                                    && (norm_taker_tru.is_empty() || refund_addr == norm_taker_tru)
                            }
                        }
                    })
                } else {
                    false
                }
            } else {
                false
            };
            if entry.in_onchain_set || scanner_confirmed {
                confirmed_ids.insert(entry.order_id.clone());
                confirmed_swaps.push(entry.order_id.clone());
                to_remove_ids.push(entry.order_id);
            } else if entry.ttl_expired {
                expired.push((entry.order_id.clone(), entry.taker_base, entry.taker_solana, entry.taker_tru));
                to_remove_ids.push(entry.order_id);
            }
        }

        if !to_remove_ids.is_empty() {
            let mut res_lock = self.matched_reservations.write().await;
            for id in &to_remove_ids {
                if confirmed_ids.contains(id) {
                    res_lock.remove(id);
                } else if let Some((matched_at, _, _, _)) = res_lock.get(id) {
                    if now.duration_since(*matched_at) >= reservation_ttl {
                        res_lock.remove(id);
                    } else {
                        expired.retain(|(eid, _, _, _)| eid != id);
                    }
                } else {
                    // Reservation was already cleared/confirmed concurrently; do not penalize taker.
                    expired.retain(|(eid, _, _, _)| eid != id);
                }
            }
        }

        // Clean up confirmed on-chain swaps so they never leak, get re-matched, or get penalized
        {
            let mut res_ips = self.reservation_client_ips.write().await;
            for order_id in &confirmed_swaps {
                res_ips.remove(order_id);
            }
        }
        for order_id in confirmed_swaps {
            tracing::info!(
                "[RELAY-SWAP-CONFIRMED] Order {} confirmed active or settled on-chain. Removing from reservations.",
                order_id
            );
            self.verified_taker_penalty_scope.write().await.remove(&order_id);
            self.remove_order(&order_id, "Swap locked or settled on-chain").await;
        }

        if !expired.is_empty() {
            let expired_ids: HashSet<String> = expired.iter().map(|(id, _, _, _)| id.clone()).collect();
            let mut expired_ips: HashMap<String, std::net::IpAddr> = HashMap::new();
            {
                let mut res_ips = self.reservation_client_ips.write().await;
                for oid in &expired_ids {
                    if let Some(ip) = res_ips.remove(oid) {
                        expired_ips.insert(oid.clone(), ip);
                    }
                }
            }
            {
                let mut base_allocs = self.taker_allocations_base.write().await;
                for list in base_allocs.values_mut() {
                    list.retain(|a| !expired_ids.contains(&a.order_id));
                }
                base_allocs.retain(|_, list| !list.is_empty());

                let mut sol_allocs = self.taker_allocations_solana.write().await;
                for list in sol_allocs.values_mut() {
                    list.retain(|a| !expired_ids.contains(&a.order_id));
                }
                sol_allocs.retain(|_, list| !list.is_empty());

                let mut tru_allocs = self.taker_allocations_tru.write().await;
                for list in tru_allocs.values_mut() {
                    list.retain(|a| !expired_ids.contains(&a.order_id));
                }
                tru_allocs.retain(|_, list| !list.is_empty());
            }

            let now_unix_sec = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            let mut stale_expired_orders: Vec<(String, &'static str)> = Vec::new();
            let mut scope_lock = self.verified_taker_penalty_scope.write().await;
            let mut penalties = self.penalized_takers.write().await;
            let penalty_until = now + penalty_duration;

            for (order_id, taker_base, taker_solana, taker_tru) in expired {
                // Fail closed if verified penalty scope was already removed/missing
                let (pen_base, pen_sol, pen_tru) = scope_lock
                    .remove(&order_id)
                    .unwrap_or((false, false, false));
                let mut should_penalize_taker = true;
                let mut excuse_taker_for_stale_maker = false;
                let last_hb = self.order_heartbeats.read().await.get(&order_id).copied();
                let order_side = {
                    let mut orders_lock = self.orders.write().await;
                    if let Some(order) = orders_lock.get_mut(&order_id) {
                        if !order.is_matched {
                            None
                        } else {
                            let side = order.side;
                            let is_solana_order = order.chain.eq_ignore_ascii_case("solana");
                            let maker_hb_stale = last_hb
                                .map(|t| now.duration_since(t) >= std::time::Duration::from_secs(60))
                                .unwrap_or_else(|| now_unix_sec.saturating_sub(order.created_at) >= 60);
                            let timelock_insufficient =
                                order.timelock > 0 && (order.timelock as u64) < now_unix_sec.saturating_add(900);
                            if maker_hb_stale {
                                excuse_taker_for_stale_maker = true;
                                stale_expired_orders.push((
                                    order_id.clone(),
                                    "Reservation expired and maker disconnected (stale heartbeat)",
                                ));
                            } else {
                                if timelock_insufficient {
                                    stale_expired_orders.push((
                                        order_id.clone(),
                                        "Reservation expired with insufficient remaining timelock",
                                    ));
                                } else {
                                    order.is_matched = false;
                                }
                                if order.side == RelayOrderSide::SellTru {
                                    // On Solana swaps `taker_base_address` is unverified; key strictly by verified Solana/TRU identity.
                                    let taker_key = if !is_solana_order && pen_base && !taker_base.is_empty() {
                                        taker_base.to_lowercase()
                                    } else if is_solana_order && pen_sol {
                                        taker_solana
                                            .as_deref()
                                            .map(str::trim)
                                            .filter(|s| !s.is_empty())
                                            .map(str::to_string)
                                            .unwrap_or_else(|| crate::relay::crypto::normalize_to_tru_address(taker_tru.trim()))
                                    } else if let Some(sol) = taker_solana
                                        .as_deref()
                                        .map(str::trim)
                                        .filter(|s| !s.is_empty() && !is_solana_order)
                                    {
                                        sol.to_string()
                                    } else {
                                        crate::relay::crypto::normalize_to_tru_address(taker_tru.trim())
                                    };
                                    let mut counts = self.sell_tru_abandonments.write().await;
                                    let abandonment_ttl = std::time::Duration::from_secs(3600);
                                    let entry = counts.entry(taker_key.clone()).or_insert((0, now));
                                    if now.saturating_duration_since(entry.1) >= abandonment_ttl {
                                        *entry = (1, now);
                                    } else {
                                        entry.0 += 1;
                                        entry.1 = now;
                                    }
                                    let current_count = entry.0;
                                    if current_count >= 3 {
                                        tracing::warn!(
                                            "[RELAY-GRIEF-GUARD] Taker {} reached {} consecutive SellTru reservation timeouts. Penalizing to prevent griefing.",
                                            taker_key, current_count
                                        );
                                        should_penalize_taker = true;
                                        counts.remove(&taker_key);
                                    } else {
                                        should_penalize_taker = false;
                                    }
                                }
                                if !timelock_insufficient {
                                    tracing::warn!(
                                        "[RELAY-GRIEF-GUARD] Order {} reservation expired after timeout without on-chain lock. Restoring order to active orderbook. Penalize taker: {}",
                                        order_id, should_penalize_taker
                                    );
                                    let _ = self.broadcast_tx.send(RelayBroadcastEvent::OrderAdded(order.clone()));
                                }
                            }
                            Some(side)
                        }
                    } else {
                        None
                    }
                };
                // Skip all penalties if the order was already removed/unmatched or if the maker disappeared
                if order_side.is_none() || excuse_taker_for_stale_maker {
                    should_penalize_taker = false;
                }
                if order_side.is_some() && !excuse_taker_for_stale_maker {
                    if let Some(ip) = expired_ips.get(&order_id) {
                        if !ip.is_loopback() {
                            let abandonment_ttl = std::time::Duration::from_secs(3600);
                            let mut ip_counts = self.ip_abandonments.write().await;
                            let entry = ip_counts.entry(*ip).or_insert((0, now));
                            if now.saturating_duration_since(entry.1) >= abandonment_ttl {
                                *entry = (1, now);
                            } else {
                                entry.0 += 1;
                                entry.1 = now;
                            }
                            let threshold = if matches!(order_side, Some(RelayOrderSide::SellTru)) {
                                3
                            } else {
                                2
                            };
                            if entry.0 >= threshold {
                                let mult = (entry.0 - threshold + 1).min(8);
                                let ip_until = now + penalty_duration.saturating_mul(mult);
                                self.penalized_ips.write().await.insert(*ip, ip_until);
                                tracing::warn!(
                                    "[RELAY-GRIEF-GUARD] Non-loopback IP {} reached {} abandoned reservations within 1h. Applied {}x IP cooldown.",
                                    ip, entry.0, mult
                                );
                            }
                        }
                    }
                }
                if should_penalize_taker {
                    if pen_base && !taker_base.is_empty() {
                        penalties.insert(taker_base.to_lowercase(), penalty_until);
                    }
                    if pen_sol {
                        if let Some(ref sol) = taker_solana {
                            if !sol.trim().is_empty() {
                                penalties.insert(sol.trim().to_string(), penalty_until);
                            }
                        }
                    }
                    if pen_tru && !taker_tru.trim().is_empty() {
                        let clean_tru = crate::relay::crypto::normalize_to_tru_address(taker_tru.trim());
                        penalties.insert(clean_tru, penalty_until);
                    }
                }
            }
            drop(penalties);
            drop(scope_lock);
            for (stale_id, stale_reason) in stale_expired_orders {
                tracing::warn!(
                    "[RELAY-GRIEF-GUARD] Removing matched order {} on reservation expiry: {}",
                    stale_id, stale_reason
                );
                self.remove_order(&stale_id, stale_reason).await;
            }
        }

        // Clean up expired penalties
        {
            let mut penalties = self.penalized_takers.write().await;
            penalties.retain(|_, expires_at| *expires_at > now);
            let mut ip_penalties = self.penalized_ips.write().await;
            ip_penalties.retain(|_, expires_at| *expires_at > now);
        }

        // Clean up stale abandonment tracking counters (1h TTL)
        let abandonment_ttl = std::time::Duration::from_secs(3600);
        {
            let mut abandonments = self.sell_tru_abandonments.write().await;
            abandonments.retain(|_, (_, last_seen)| now.saturating_duration_since(*last_seen) < abandonment_ttl);
        }
        {
            let mut ip_counts = self.ip_abandonments.write().await;
            ip_counts.retain(|_, (_, last_seen)| now.saturating_duration_since(*last_seen) < abandonment_ttl);
        }
    }
}

