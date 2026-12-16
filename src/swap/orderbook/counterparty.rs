use super::types::{OrderSide, Orderbook};

fn order_matches_clean_key(o: &super::types::UnifiedOrder, clean: &str) -> bool {
    let oh = crate::core::strip_0x_prefix(&o.hash160_hex);
    let oi = crate::core::strip_0x_prefix(&o.id);
    oh.eq_ignore_ascii_case(clean) || oi.eq_ignore_ascii_case(clean)
}

impl Orderbook {
    pub async fn set_taker_base(&self, hash160_or_id: &str, base_addr: &str) {
        let clean = crate::core::strip_0x_prefix(hash160_or_id).to_lowercase();
        self.taker_base_addresses.write().await.insert(clean.clone(), base_addr.to_string());
        let mut lock = self.orders.write().await;
        for o in lock.values_mut() {
            if order_matches_clean_key(o, &clean) {
                o.taker_base_address = Some(base_addr.to_string());
                o.is_matched = true;
            }
        }
    }

    pub async fn get_taker_base(&self, hash160_or_id: &str) -> Option<String> {
        let clean = crate::core::strip_0x_prefix(hash160_or_id).to_lowercase();
        if let Some(addr) = self.taker_base_addresses.read().await.get(&clean).cloned() {
            return Some(addr);
        }
        let lock = self.orders.read().await;
        for o in lock.values() {
            if order_matches_clean_key(o, &clean) {
                if let Some(ref addr) = o.taker_base_address {
                    return Some(addr.clone());
                }
            }
        }
        None
    }

    pub async fn set_taker_solana(&self, hash160_or_id: &str, sol_addr: &str) {
        let clean = crate::core::strip_0x_prefix(hash160_or_id).to_lowercase();
        self.taker_solana_addresses.write().await.insert(clean.clone(), sol_addr.to_string());
        let mut lock = self.orders.write().await;
        for o in lock.values_mut() {
            if order_matches_clean_key(o, &clean) {
                o.taker_solana_address = Some(sol_addr.to_string());
                o.is_matched = true;
            }
        }
    }

    pub async fn get_taker_solana(&self, hash160_or_id: &str) -> Option<String> {
        let clean = crate::core::strip_0x_prefix(hash160_or_id).to_lowercase();
        if let Some(addr) = self.taker_solana_addresses.read().await.get(&clean).cloned() {
            return Some(addr);
        }
        let lock = self.orders.read().await;
        for o in lock.values() {
            if order_matches_clean_key(o, &clean) {
                if let Some(ref addr) = o.taker_solana_address {
                    return Some(addr.clone());
                }
            }
        }
        None
    }

    pub async fn set_maker_solana(&self, hash160_or_id: &str, sol_addr: &str) {
        let clean = crate::core::strip_0x_prefix(hash160_or_id).to_lowercase();
        self.maker_solana_addresses.write().await.insert(clean.clone(), sol_addr.to_string());
        let mut lock = self.orders.write().await;
        for o in lock.values_mut() {
            if order_matches_clean_key(o, &clean) {
                o.maker_solana_address = Some(sol_addr.to_string());
            }
        }
    }

    pub async fn get_maker_solana(&self, hash160_or_id: &str) -> Option<String> {
        let clean = crate::core::strip_0x_prefix(hash160_or_id).to_lowercase();
        if let Some(addr) = self.maker_solana_addresses.read().await.get(&clean).cloned() {
            return Some(addr);
        }
        let lock = self.orders.read().await;
        for o in lock.values() {
            if order_matches_clean_key(o, &clean) {
                if let Some(ref addr) = o.maker_solana_address {
                    return Some(addr.clone());
                }
            }
        }
        None
    }

    pub async fn resolve_pubkey(&self, input: &str) -> Option<String> {
        let clean = input.trim();
        if let Some(valid) = crate::core::keys::validate_compressed_tru_pubkey_hex(clean, None) {
            return Some(valid);
        }
        if let Some(pk) = self.address_to_pubkey.read().await.get(clean).cloned() {
            return crate::core::keys::validate_compressed_tru_pubkey_hex(&pk, None);
        }
        None
    }

    pub async fn register_pubkey(&self, pubkey_hex: &str) {
        if let Some(clean) = crate::core::keys::validate_compressed_tru_pubkey_hex(pubkey_hex, None) {
            if let Ok(bytes) = hex::decode(&clean) {
                let mut arr = [0u8; 33];
                arr.copy_from_slice(&bytes);
                let pkh = crate::core::keys::hash160(&arr);
                let addr = crate::core::keys::pkh_to_tru_address(&pkh);
                self.address_to_pubkey.write().await.insert(addr, clean);
            }
        }
    }

    pub async fn set_maker_pubkey(&self, hash160_or_id: &str, pubkey_hex: &str) {
        let clean = crate::core::strip_0x_prefix(hash160_or_id).to_lowercase();
        let resolved = self.resolve_pubkey(pubkey_hex).await.unwrap_or_else(|| pubkey_hex.to_string());
        self.maker_pubkeys.write().await.insert(clean.clone(), resolved.clone());
        let mut lock = self.orders.write().await;
        for o in lock.values_mut() {
            if order_matches_clean_key(o, &clean) {
                o.maker_tru_pubkey = Some(resolved.clone());
            }
        }
    }

    pub async fn get_maker_pubkey(&self, hash160_or_id: &str) -> Option<String> {
        let clean = crate::core::strip_0x_prefix(hash160_or_id).to_lowercase();
        if let Some(pk) = self.maker_pubkeys.read().await.get(&clean).cloned() {
            if let Some(resolved) = self.resolve_pubkey(&pk).await {
                return Some(resolved);
            }
            return Some(pk);
        }
        let lock = self.orders.read().await;
        for o in lock.values() {
            if order_matches_clean_key(o, &clean) {
                if let Some(ref pk) = o.maker_tru_pubkey {
                    if let Some(resolved) = self.resolve_pubkey(pk).await {
                        return Some(resolved);
                    }
                    return Some(pk.clone());
                }
            }
        }
        None
    }

    pub async fn set_taker_pubkey(&self, hash160_or_id: &str, pubkey_hex: &str) {
        let clean = crate::core::strip_0x_prefix(hash160_or_id).to_lowercase();
        let resolved = self.resolve_pubkey(pubkey_hex).await.unwrap_or_else(|| pubkey_hex.to_string());
        self.taker_pubkeys.write().await.insert(clean.clone(), resolved.clone());
        let mut lock = self.orders.write().await;
        for o in lock.values_mut() {
            if order_matches_clean_key(o, &clean) {
                o.taker_tru_pubkey = Some(resolved.clone());
                o.is_matched = true;
            }
        }
    }

    pub async fn get_taker_pubkey(&self, hash160_hex: &str) -> Option<String> {
        let clean = crate::core::strip_0x_prefix(hash160_hex).to_lowercase();
        if let Some(pk) = self.taker_pubkeys.read().await.get(&clean).cloned() {
            if let Some(resolved) = self.resolve_pubkey(&pk).await {
                return Some(resolved);
            }
            return Some(pk);
        }
        let lock = self.orders.read().await;
        for o in lock.values() {
            if order_matches_clean_key(o, &clean) {
                if let Some(ref pk) = o.taker_tru_pubkey {
                    if let Some(resolved) = self.resolve_pubkey(pk).await {
                        return Some(resolved);
                    }
                    return Some(pk.clone());
                }
            }
        }
        None
    }

    /// Resolves the valid counterparty TRU claim pubkey for an on-chain TRU HTLC lock.
    /// In an atomic swap, TRU must always be locked to the Buyer (never to own vault).
    pub async fn get_counterparty_claim_pubkey(
        &self,
        hash160_or_id: &str,
        own_vault_pubkey: Option<&[u8; 33]>,
    ) -> Option<String> {
        let clean = hash160_or_id.strip_prefix("0x").unwrap_or(hash160_or_id).to_lowercase();
        let own_hex = own_vault_pubkey.map(|pk| hex::encode(pk).to_lowercase());

        if let Some(order) = self.get_order_by_hash(&clean).await {
            let mut candidates = Vec::new();
            let is_buy_order = order.side == OrderSide::BuyTruWithBaseUsdc;
            if is_buy_order {
                // Maker is Buyer (claims TRU), Taker is Seller (locks TRU)
                if let Some(ref pk) = order.maker_tru_pubkey {
                    candidates.push(pk.clone());
                }
                if let Some(pk) = self.get_maker_pubkey(&clean).await {
                    candidates.push(pk);
                }
                if let Some(ref addr) = order.maker_base_address {
                    if let Some(pk) = self.resolve_pubkey(addr).await {
                        candidates.push(pk);
                    }
                }
            } else {
                // Maker is Seller (locks TRU), Taker is Buyer (claims TRU)
                if let Some(ref pk) = order.taker_tru_pubkey {
                    candidates.push(pk.clone());
                }
                if let Some(ref addr) = order.taker_base_address {
                    if let Some(pk) = self.resolve_pubkey(addr).await {
                        candidates.push(pk);
                    }
                }
            }

            for cand in candidates {
                if let Some(resolved) = self.resolve_pubkey(&cand).await {
                    if let Some(ref own) = own_hex {
                        if resolved.eq_ignore_ascii_case(own) {
                            continue;
                        }
                    }
                    return Some(resolved);
                }
            }

            if is_buy_order {
                return None;
            }
        }

        if let Some(pk) = self.get_taker_pubkey(&clean).await {
            if let Some(resolved) = self.resolve_pubkey(&pk).await {
                if let Some(ref own) = own_hex {
                    if !resolved.eq_ignore_ascii_case(own) {
                        return Some(resolved);
                    }
                } else {
                    return Some(resolved);
                }
            }
        }

        if let Some(pk) = self.get_maker_pubkey(&clean).await {
            if let Some(resolved) = self.resolve_pubkey(&pk).await {
                if let Some(ref own) = own_hex {
                    if !resolved.eq_ignore_ascii_case(own) {
                        return Some(resolved);
                    }
                } else {
                    return Some(resolved);
                }
            }
        }

        None
    }
}

#[cfg(test)]
mod tests {
    use super::super::{OrderSide, Orderbook, UnifiedOrder};
    use crate::core::keys::keypair_from_bytes;

    #[tokio::test]
    async fn test_get_counterparty_claim_pubkey_never_falls_back_to_seller_role() {
        let ob = Orderbook::new();
        let seller_pk = hex::encode(keypair_from_bytes(&[0x33u8; 32]).unwrap().pub_key);
        let buyer_pk = hex::encode(keypair_from_bytes(&[0x44u8; 32]).unwrap().pub_key);
        let h_buy = "11".repeat(20);
        let h_sell = "22".repeat(20);
        ob.orders.write().await.insert(h_buy.clone(), UnifiedOrder {
            id: h_buy.clone(), side: OrderSide::BuyTruWithBaseUsdc, amount_tru: 1.0, amount_usdc: 1.0,
            hash160_hex: h_buy.clone(), timelock: 1_800_000_000, source_chain: "Base".into(),
            is_active: true, is_matched: true, maker_base_address: None, maker_solana_address: None,
            maker_tru_pubkey: None, taker_tru_pubkey: Some(seller_pk.clone()),
            taker_base_address: None, taker_solana_address: None, counter_chain: None, chain: None,
        });
        assert!(ob.get_counterparty_claim_pubkey(&h_buy, None).await.is_none());

        ob.orders.write().await.insert(h_sell.clone(), UnifiedOrder {
            id: h_sell.clone(), side: OrderSide::SellTruForBaseUsdc, amount_tru: 1.0, amount_usdc: 1.0,
            hash160_hex: h_sell.clone(), timelock: 1_800_000_000, source_chain: "TRU".into(),
            is_active: true, is_matched: true, maker_base_address: None, maker_solana_address: None,
            maker_tru_pubkey: Some(seller_pk), taker_tru_pubkey: Some(buyer_pk.clone()),
            taker_base_address: None, taker_solana_address: None, counter_chain: None, chain: None,
        });
        assert_eq!(ob.get_counterparty_claim_pubkey(&h_sell, None).await, Some(buyer_pk));
    }

    #[tokio::test]
    async fn test_get_counterparty_claim_pubkey_survives_order_removal_for_buy_order() {
        let ob = Orderbook::new();
        let seller_kp = keypair_from_bytes(&[0x33u8; 32]).unwrap();
        let buyer_kp = keypair_from_bytes(&[0x44u8; 32]).unwrap();
        let seller_pk = hex::encode(seller_kp.pub_key);
        let buyer_pk = hex::encode(buyer_kp.pub_key);
        let order_id = "aa".repeat(32);
        let hash_hex = "bb".repeat(20);

        ob.upsert_unified_order(UnifiedOrder {
            id: order_id.clone(),
            side: OrderSide::BuyTruWithBaseUsdc,
            amount_tru: 5.0,
            amount_usdc: 25.0,
            hash160_hex: hash_hex.clone(),
            timelock: 1_800_000_000,
            source_chain: "Solana".into(),
            is_active: true,
            is_matched: false,
            maker_base_address: None,
            maker_solana_address: Some("MakerSolAddr".into()),
            maker_tru_pubkey: Some(buyer_pk.clone()),
            taker_tru_pubkey: None,
            taker_base_address: None,
            taker_solana_address: None,
            counter_chain: Some("solana".into()),
            chain: Some("solana".into()),
        })
        .await;

        ob.set_maker_pubkey(&hash_hex, &buyer_pk).await;
        ob.set_maker_pubkey(&order_id, &buyer_pk).await;
        ob.set_taker_pubkey(&hash_hex, &seller_pk).await;
        ob.set_taker_pubkey(&order_id, &seller_pk).await;

        assert!(ob.cancel_order(&order_id).await);
        assert!(ob.get_order_by_hash(&hash_hex).await.is_none());

        assert_eq!(
            ob.get_counterparty_claim_pubkey(&hash_hex, Some(&seller_kp.pub_key)).await,
            Some(buyer_pk)
        );
    }
}

