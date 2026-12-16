use std::collections::HashSet;
use crate::chains::evm::BaseSwapOrder;
use super::types::{OrderSide, Orderbook, UnifiedOrder};

impl Orderbook {
    pub async fn get_order_by_hash(&self, hash160_or_id: &str) -> Option<UnifiedOrder> {
        let clean = hash160_or_id.strip_prefix("0x").unwrap_or(hash160_or_id).to_lowercase();
        let lock = self.orders.read().await;
        if let Some(o) = lock.get(&clean) {
            return Some(o.clone());
        }
        lock.values().find(|o| {
            o.hash160_hex.to_lowercase() == clean
                || o.id.strip_prefix("0x").unwrap_or(&o.id).to_lowercase() == clean
        }).cloned()
    }

    /// Inserts or updates an order coming from BaseHTLC.
    pub async fn upsert_base_order(&self, order: BaseSwapOrder) {
        let hash160_hex = hex::encode(order.hash160).to_lowercase();
        let id = order.swap_id.clone();
        let is_active = !order.claimed && !order.refunded;
        let mut lock = self.orders.write().await;

        // 1. Check if paired with an existing Base TRU sell order (Taker counterparty funding)
        if let Some(existing) = lock.values_mut().find(|o| {
            o.hash160_hex == hash160_hex && o.side == OrderSide::SellTruForBaseUsdc
        }) {
            let is_base_order = !existing.source_chain.to_ascii_lowercase().contains("solana")
                && !existing.chain.as_deref().unwrap_or("").eq_ignore_ascii_case("solana")
                && !existing.counter_chain.as_deref().unwrap_or("").eq_ignore_ascii_case("solana");
            if !is_base_order {
                return;
            }
            let got_atomic = crate::core::units::usdc_to_atomic(order.amount_usdc).unwrap_or(0);
            let exp_atomic = crate::core::units::usdc_to_atomic(existing.amount_usdc).unwrap_or(u64::MAX);
            if exp_atomic == 0 || got_atomic < exp_atomic {
                return;
            }
            // Require known non-empty maker_base_address matching beneficiary so BaseHTLC events
            // cannot delist Solana orders or poison base_swap_ids via decoy locks to attacker addresses.
            let beneficiary_matches = existing
                .maker_base_address
                .as_deref()
                .is_some_and(|mb| !mb.is_empty() && mb.eq_ignore_ascii_case(&order.beneficiary));
            if !beneficiary_matches {
                return;
            }
            existing.is_active = false;
            drop(lock);
            self.record_base_swap_id(&hash160_hex, &id).await;
            if let Some(ref tx_h) = order.tx_hash {
                self.record_base_lock_tx(&hash160_hex, tx_h).await;
                self.record_base_lock_tx(&id, tx_h).await;
            }
            return;
        }
        drop(lock);

        let mut lock = self.orders.write().await;

        // 2. Check if order already exists in orderbook (e.g. from Relay or local API).
        // Do NOT blindly overwrite `base_swap_ids` or existing order terms (`amount_usdc`/`timelock`/`is_active`)
        // from unverified on-chain BaseHTLC events (defeats 1-wei decoy swap ID poisoning across Base & Solana).
        if let Some(existing) = lock.values_mut().find(|o| {
            o.hash160_hex.eq_ignore_ascii_case(&hash160_hex)
                || o.id.strip_prefix("0x").unwrap_or(&o.id).eq_ignore_ascii_case(id.strip_prefix("0x").unwrap_or(&id))
        }) {
            let is_base_order = !existing.source_chain.to_ascii_lowercase().contains("solana")
                && !existing.chain.as_deref().unwrap_or("").eq_ignore_ascii_case("solana")
                && !existing.counter_chain.as_deref().unwrap_or("").eq_ignore_ascii_case("solana");
            let got_atomic = crate::core::units::usdc_to_atomic(order.amount_usdc).unwrap_or(0);
            let exp_atomic = crate::core::units::usdc_to_atomic(existing.amount_usdc).unwrap_or(u64::MAX);
            let sender_matches = existing
                .maker_base_address
                .as_deref()
                .map(|m| m.eq_ignore_ascii_case(&order.sender))
                .unwrap_or(false);
            if is_base_order && exp_atomic > 0 && got_atomic >= exp_atomic && sender_matches {
                if !is_active {
                    existing.is_active = false;
                }
                drop(lock);
                self.record_base_swap_id(&hash160_hex, &id).await;
                if let Some(ref tx_h) = order.tx_hash {
                    self.record_base_lock_tx(&hash160_hex, tx_h).await;
                    self.record_base_lock_tx(&id, tx_h).await;
                }
            }
            return;
        }

        // 3. If on-chain lock is targeted to a specific beneficiary (already matched trade), do not publish as open order
        let is_targeted = !order.beneficiary.is_empty()
            && !order.beneficiary.trim_start_matches("0x").chars().all(|c| c == '0');
        if is_targeted {
            return;
        }

        let resolved_maker_pk = self.resolve_pubkey(&order.sender).await;
        // 4. Standalone Buy order placed directly on Base Sepolia
        let unified = UnifiedOrder {
            id: id.clone(),
            side: OrderSide::BuyTruWithBaseUsdc,
            amount_tru: 0.0,
            amount_usdc: order.amount_usdc,
            hash160_hex,
            timelock: order.timelock,
            source_chain: "Base".to_string(),
            is_active,
            is_matched: false,
            maker_base_address: Some(order.sender.clone()), // Maker is depositor/sender, NOT beneficiary
            maker_solana_address: None,
            maker_tru_pubkey: resolved_maker_pk,
            taker_tru_pubkey: None,
            taker_base_address: None,
            taker_solana_address: None,
            counter_chain: Some("base".to_string()),
            chain: Some("base".to_string()),
        };

        lock.insert(id, unified);
    }

    /// Inserts a unified order directly into the orderbook
    pub async fn upsert_unified_order(&self, order: UnifiedOrder) {
        if let Some(ref pk) = order.maker_tru_pubkey {
            self.register_pubkey(pk).await;
            self.set_maker_pubkey(&order.hash160_hex, pk).await;
            self.set_maker_pubkey(&order.id, pk).await;
        }
        let mut lock = self.orders.write().await;
        lock.retain(|_k, v| !(v.hash160_hex.eq_ignore_ascii_case(&order.hash160_hex) && v.amount_tru <= 0.0));
        lock.insert(order.id.clone(), order);
    }

    /// Retrieves all active, unmatched orders for the public orderbook.
    pub async fn get_active_orders(&self) -> Vec<UnifiedOrder> {
        let lock = self.orders.read().await;
        lock.values()
            .filter(|o| o.is_active && !o.is_matched && o.amount_tru > 0.0 && o.amount_usdc > 0.0 && !o.amount_tru.is_nan() && !o.amount_usdc.is_nan())
            .cloned()
            .collect()
    }

    /// Retrieves all known order IDs and hash160s from orderbook
    pub async fn get_all_order_keys(&self) -> HashSet<String> {
        let lock = self.orders.read().await;
        let mut set = HashSet::new();
        for o in lock.values() {
            set.insert(o.id.strip_prefix("0x").unwrap_or(&o.id).to_lowercase());
            set.insert(o.hash160_hex.strip_prefix("0x").unwrap_or(&o.hash160_hex).to_lowercase());
        }
        set
    }

    /// Marks an order as matched/in-progress
    pub async fn mark_matched(&self, hash160_or_id: &str) {
        let clean = hash160_or_id.strip_prefix("0x").unwrap_or(hash160_or_id).to_lowercase();
        let mut lock = self.orders.write().await;
        for o in lock.values_mut() {
            let oid = o.id.strip_prefix("0x").unwrap_or(&o.id).to_lowercase();
            let ohash = o.hash160_hex.strip_prefix("0x").unwrap_or(&o.hash160_hex).to_lowercase();
            if ohash == clean || oid == clean {
                o.is_matched = true;
            }
        }
    }

    /// Unmarks an order if matching/take failed or reservation expired
    pub async fn unmark_matched(&self, hash160_or_id: &str) {
        let clean = hash160_or_id.strip_prefix("0x").unwrap_or(hash160_or_id).to_lowercase();
        let mut lock = self.orders.write().await;
        for o in lock.values_mut() {
            let oid = o.id.strip_prefix("0x").unwrap_or(&o.id).to_lowercase();
            let ohash = o.hash160_hex.strip_prefix("0x").unwrap_or(&o.hash160_hex).to_lowercase();
            if ohash == clean || oid == clean {
                o.is_matched = false;
            }
        }
    }

    /// Cancels / removes an order by ID or hash160.
    pub async fn cancel_order(&self, id_or_hash160: &str) -> bool {
        let clean = id_or_hash160.strip_prefix("0x").unwrap_or(id_or_hash160).to_lowercase();
        let mut lock = self.orders.write().await;
        let before_len = lock.len();
        lock.retain(|k, v| {
            let clean_k = k.strip_prefix("0x").unwrap_or(k).to_lowercase();
            let clean_v_id = v.id.strip_prefix("0x").unwrap_or(&v.id).to_lowercase();
            let clean_v_hash = v.hash160_hex.strip_prefix("0x").unwrap_or(&v.hash160_hex).to_lowercase();
            !(clean_k == clean || clean_v_id == clean || clean_v_hash == clean)
        });
        lock.len() < before_len
    }

    /// Reconciles local orders from TRUSwap-Relay (both Base and Solana) with a fresh snapshot from the Relay mesh.
    /// Any order whose `source_chain` originates from TRUSwap-Relay and is absent from the snapshot is removed.
    pub async fn reconcile_relay_snapshot(&self, active_orders: &[crate::relay::protocol::RelayOrder]) {
        let active_set: HashSet<String> = active_orders
            .iter()
            .flat_map(|o| {
                let clean_id = o.order_id.strip_prefix("0x").unwrap_or(&o.order_id).to_lowercase();
                let clean_hash = o.hash160_hex.strip_prefix("0x").unwrap_or(&o.hash160_hex).to_lowercase();
                vec![clean_id, clean_hash]
            })
            .collect();

        let mut lock = self.orders.write().await;
        lock.retain(|k, v| {
            // Keep local on-chain orders or orders not originating from TRUSwap-Relay
            if !v.source_chain.starts_with("TRUSwap-Relay") {
                return true;
            }
            // Keep matched orders (they are actively in progress in atomic swap execution)
            if v.is_matched {
                return true;
            }
            let clean_k = k.strip_prefix("0x").unwrap_or(k).to_lowercase();
            let clean_id = v.id.strip_prefix("0x").unwrap_or(&v.id).to_lowercase();
            let clean_hash = v.hash160_hex.strip_prefix("0x").unwrap_or(&v.hash160_hex).to_lowercase();
            active_set.contains(&clean_k) || active_set.contains(&clean_id) || active_set.contains(&clean_hash)
        });
    }
}

#[cfg(test)]
mod tests {
    use crate::swap::orderbook::{OrderSide, Orderbook, UnifiedOrder};

    #[tokio::test]
    async fn test_reconcile_relay_snapshot_prunes_stale_solana_and_base_relay_orders() {
        let ob = Orderbook::new();
        for (id, src, chain) in [
            ("ord_base_stale", "TRUSwap-Relay", "base"),
            ("ord_sol_stale", "TRUSwap-Relay-Solana", "solana"),
            ("ord_local_keep", "Base", "base"),
        ] {
            ob.upsert_unified_order(UnifiedOrder {
                id: id.into(),
                side: OrderSide::SellTruForBaseUsdc,
                amount_tru: 5.0,
                amount_usdc: 25.0,
                hash160_hex: format!("{:0<40}", id),
                timelock: 1_900_000_000,
                source_chain: src.into(),
                is_active: true,
                is_matched: false,
                maker_base_address: Some("0x1111111111111111111111111111111111111111".into()),
                maker_solana_address: None,
                maker_tru_pubkey: None,
                taker_tru_pubkey: None,
                taker_base_address: None,
                taker_solana_address: None,
                counter_chain: Some(chain.into()),
                chain: Some(chain.into()),
            })
            .await;
        }

        // Empty relay snapshot must prune both Base and Solana relay-originated orders while keeping local Base order
        ob.reconcile_relay_snapshot(&[]).await;
        let remaining = ob.get_active_orders().await;
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, "ord_local_keep");
    }
}

