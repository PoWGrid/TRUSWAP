use std::collections::HashMap;
use tokio::sync::RwLock;
use crate::relay::protocol::{RelayBroadcastEvent, RelayOrder, RelayOrderSide};
use super::super::types::{HotOrderbookState, TakerAllocation, ORDER_RESERVATION_TTL_SECS};

async fn upsert_taker_allocation(
    alloc_map: &RwLock<HashMap<String, Vec<TakerAllocation>>>,
    key: String,
    order_id: &str,
    amount_usdc: f64,
    amount_usdc_atomic: u64,
    amount_atoms: u64,
    now: u64,
) {
    let mut allocs = alloc_map.write().await;
    let list = allocs.entry(key).or_default();
    list.retain(|a| now.saturating_sub(a.matched_at) < ORDER_RESERVATION_TTL_SECS);
    if let Some(existing) = list.iter_mut().find(|a| a.order_id == order_id) {
        existing.matched_at = now;
    } else {
        list.push(TakerAllocation {
            order_id: order_id.to_string(),
            amount_usdc,
            amount_usdc_atomic,
            amount_atoms,
            matched_at: now,
        });
    }
    if allocs.len() > 1000 {
        allocs.retain(|_, entries| {
            entries.retain(|a| now.saturating_sub(a.matched_at) < ORDER_RESERVATION_TTL_SECS);
            !entries.is_empty()
        });
    }
}

impl HotOrderbookState {
    /// Marks an order as matched/locked for an active atomic swap
    #[allow(clippy::too_many_arguments)]
    pub async fn match_order(
        &self,
        order_id: &str,
        taker_base: &str,
        taker_solana: Option<&str>,
        chain: &str,
        taker_tru: &str,
        taker_tru_pubkey: Option<&str>,
        signature_base: Option<&str>,
        signature_solana: Option<&str>,
        signature_tru: Option<&str>,
    ) -> Result<RelayOrder, String> {
        let trimmed_base = taker_base.trim();
        let clean_base = trimmed_base
            .strip_prefix("0x")
            .or_else(|| trimmed_base.strip_prefix("0X"))
            .unwrap_or(trimmed_base)
            .to_lowercase();
        let clean_sol = taker_solana
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string());
        let trimmed_tru = taker_tru.trim();

        let matched_order = {
            let mut orders_lock = self.orders.write().await;
            let Some(order) = orders_lock.get_mut(order_id) else {
                return Err("Order not found".into());
            };
            if order.is_matched {
                return Err("Order is already matched or pending execution".into());
            }
            match order.side {
                RelayOrderSide::SellTru if order.chain.eq_ignore_ascii_case("solana") => {
                    let Some(ref sol) = clean_sol else {
                        return Err("Missing taker Solana address for Solana swap match".into());
                    };
                    let decoded = crate::core::keys::base58_decode(sol);
                    if sol.len() < 32
                        || sol.len() > 44
                        || !decoded.as_ref().map(|b| b.len() == 32 && !b.iter().all(|&x| x == 0)).unwrap_or(false)
                    {
                        return Err("Invalid taker Solana address for Solana swap match".into());
                    }
                }
                RelayOrderSide::SellTru => {
                    if clean_base.len() != 40
                        || clean_base.chars().all(|c| c == '0')
                        || !clean_base.bytes().all(|b| b.is_ascii_hexdigit())
                    {
                        return Err("Invalid taker Base address for Base swap match".into());
                    }
                }
                RelayOrderSide::BuyTru => {
                    if trimmed_tru.is_empty() {
                        return Err("Missing taker TRU address for BuyTru swap match".into());
                    }
                }
            }
            order.is_matched = true;
            order.clone()
        };

        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        // Record active taker commitments to prevent reuse in parallel takes
        let amount_atoms = crate::core::units::tru_to_atoms(matched_order.amount_tru).unwrap_or(0);
        let amount_usdc_atomic = crate::core::units::usdc_to_atomic(matched_order.amount_usdc).unwrap_or(0);

        match matched_order.side {
            RelayOrderSide::SellTru if matched_order.chain.eq_ignore_ascii_case("solana") => {
                if let Some(ref sol_key) = clean_sol {
                    upsert_taker_allocation(
                        &self.taker_allocations_solana,
                        sol_key.clone(),
                        order_id,
                        matched_order.amount_usdc,
                        amount_usdc_atomic,
                        0,
                        now,
                    )
                    .await;
                }
            }
            RelayOrderSide::SellTru => {
                upsert_taker_allocation(
                    &self.taker_allocations_base,
                    clean_base.clone(),
                    order_id,
                    matched_order.amount_usdc,
                    amount_usdc_atomic,
                    0,
                    now,
                )
                .await;
            }
            RelayOrderSide::BuyTru => {
                let clean_tru = crate::relay::crypto::normalize_to_tru_address(trimmed_tru);
                upsert_taker_allocation(
                    &self.taker_allocations_tru,
                    clean_tru,
                    order_id,
                    0.0,
                    0,
                    amount_atoms,
                    now,
                )
                .await;
            }
        }

        let broadcast_taker_base = if !matched_order.chain.eq_ignore_ascii_case("solana") {
            format!("0x{}", clean_base)
        } else {
            taker_base.trim().to_string()
        };

        {
            let mut res_lock = self.matched_reservations.write().await;
            res_lock.insert(
                order_id.to_string(),
                (
                    std::time::Instant::now(),
                    clean_base,
                    clean_sol.clone(),
                    trimmed_tru.to_string(),
                ),
            );
        }

        let _ = self.broadcast_tx.send(RelayBroadcastEvent::OrderMatched {
            order_id: order_id.to_string(),
            taker_base: broadcast_taker_base,
            taker_solana: clean_sol,
            chain: chain.to_string(),
            taker_tru: trimmed_tru.to_string(),
            taker_tru_pubkey: taker_tru_pubkey.map(|s| s.to_string()),
            signature_base: signature_base.map(|s| s.to_string()),
            signature_solana: signature_solana.map(|s| s.to_string()),
            signature_tru: signature_tru.map(|s| s.to_string()),
        });

        Ok(matched_order)
    }
}

