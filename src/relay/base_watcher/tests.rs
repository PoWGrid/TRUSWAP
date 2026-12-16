#[cfg(test)]
#[allow(clippy::module_inception)]
mod tests {
    use std::collections::HashMap;

    use serde_json::json;

    use super::super::htlc_confirm::{
        extract_swap_id_for_matching_log, verify_base_htlc_words, PendingBaseTarget,
    };
    use crate::chains::evm::types::TOPIC_SWAP_CREATED;

    fn pad_addr(addr_hex: &str) -> String {
        let clean = addr_hex.trim_start_matches("0x").to_lowercase();
        format!("000000000000000000000000{}", clean)
    }

    fn pad_u64(v: u64) -> String {
        format!("{:064x}", v)
    }

    fn pad_bytes20(h160_hex: &str) -> String {
        format!("{}{}", h160_hex.to_lowercase(), "0".repeat(24))
    }

    #[test]
    fn test_extract_and_verify_base_htlc_confirmation() {
        let htlc = "0x1111111111111111111111111111111111111111";
        let usdc = "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913";
        let buyer = "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let seller = "0xbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let h160 = "0102030405060708090a0b0c0d0e0f1011121314";
        let swap_id = "cc".repeat(32);

        let mut targets = HashMap::new();
        targets.insert(
            h160.to_string(),
            PendingBaseTarget {
                expected_usdc_atomic: 25_000_000,
                expected_buyer: buyer.to_string(),
                expected_seller: seller.to_string(),
            },
        );

        let valid_data = format!(
            "0x{}{}{}{}",
            pad_addr(usdc),
            pad_u64(25_000_000),
            pad_bytes20(h160),
            pad_u64(1_900_000_000),
        );
        let valid_log = json!({
            "removed": false,
            "address": htlc,
            "topics": [
                TOPIC_SWAP_CREATED,
                format!("0x{}", swap_id),
                format!("0x{}", pad_addr(buyer)),
                format!("0x{}", pad_addr(seller)),
            ],
            "data": valid_data
        });

        assert_eq!(
            extract_swap_id_for_matching_log(&valid_log, htlc, usdc, &targets),
            Some((swap_id.clone(), h160.to_string()))
        );

        // Reject removed logs, wrong HTLC address, and wrong USDC contract
        let mut removed_log = valid_log.clone();
        removed_log["removed"] = json!(true);
        assert!(extract_swap_id_for_matching_log(&removed_log, htlc, usdc, &targets).is_none());

        let mut wrong_htlc_log = valid_log.clone();
        wrong_htlc_log["address"] = json!("0x9999999999999999999999999999999999999999");
        assert!(extract_swap_id_for_matching_log(&wrong_htlc_log, htlc, usdc, &targets).is_none());

        let fake_usdc_log = json!({
            "removed": false,
            "address": htlc,
            "topics": valid_log["topics"],
            "data": format!(
                "0x{}{}{}{}",
                pad_addr("0x2222222222222222222222222222222222222222"),
                pad_u64(25_000_000),
                pad_bytes20(h160),
                pad_u64(1_900_000_000),
            )
        });
        assert!(extract_swap_id_for_matching_log(&fake_usdc_log, htlc, usdc, &targets).is_none());

        let target = targets.get(h160).unwrap();
        let build_words = |amt: u64, ben: &str, refunded: u64| -> String {
            format!(
                "0x{}{}{}{}{}{}{}{}",
                pad_addr(buyer),
                pad_addr(ben),
                pad_addr(usdc),
                pad_u64(amt),
                pad_bytes20(h160),
                pad_u64(1_900_000_000),
                pad_u64(0),
                pad_u64(refunded),
            )
        };

        assert!(verify_base_htlc_words(&build_words(25_000_000, seller, 0), usdc, h160, target));
        assert!(!verify_base_htlc_words(&build_words(25_000_000, seller, 1), usdc, h160, target));
        assert!(!verify_base_htlc_words(&build_words(24_000_000, seller, 0), usdc, h160, target));
        assert!(!verify_base_htlc_words(
            &build_words(25_000_000, "0xdddddddddddddddddddddddddddddddddddddddd", 0),
            usdc,
            h160,
            target
        ));
    }

    #[tokio::test]
    async fn test_collect_pending_base_targets_normalizes_matched_0x_addresses() {
        use super::super::htlc_confirm::collect_pending_base_targets;
        use crate::relay::protocol::{RelayOrder, RelayOrderSide};
        use crate::relay::state::HotOrderbookState;

        let ob = HotOrderbookState::new();
        let htlc = "0x1111111111111111111111111111111111111111";
        let usdc = "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913";
        let maker_base = "0xAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        let taker_base = "0xBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";
        let h160 = "0102030405060708090a0b0c0d0e0f1011121314";
        let swap_id = "dd".repeat(32);

        ob.add_order(RelayOrder {
            order_id: "ord_norm_sell".to_string(),
            side: RelayOrderSide::SellTru,
            amount_tru: 5.0,
            amount_usdc: 25.0,
            price: 5.0,
            hash160_hex: h160.to_string(),
            timelock: 1_900_000_000,
            maker_tru_address: "TMaker11111111111111111111111111111".to_string(),
            maker_tru_pubkey: None,
            maker_base_address: maker_base.to_string(),
            maker_solana_address: None,
            chain: "base".to_string(),
            created_at: 1_700_000_000,
            is_matched: false,
        })
        .await;
        ob.match_order(
            "ord_norm_sell",
            taker_base,
            None,
            "base",
            "TTaker11111111111111111111111111111",
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap();

        let targets = collect_pending_base_targets(&ob).await;
        let t = targets.get(h160).expect("target must exist");
        assert_eq!(t.expected_buyer, taker_base.to_lowercase());
        assert_eq!(t.expected_seller, maker_base.to_lowercase());

        let log = json!({
            "removed": false,
            "address": htlc,
            "topics": [
                TOPIC_SWAP_CREATED,
                format!("0x{}", swap_id),
                format!("0x{}", pad_addr(taker_base)),
                format!("0x{}", pad_addr(maker_base)),
            ],
            "data": format!(
                "0x{}{}{}{}",
                pad_addr(usdc),
                pad_u64(25_000_000),
                pad_bytes20(h160),
                pad_u64(1_900_000_000),
            )
        });
        assert_eq!(
            extract_swap_id_for_matching_log(&log, htlc, usdc, &targets),
            Some((swap_id, h160.to_string()))
        );
    }

    #[tokio::test]
    async fn test_base_watcher_verify_maker_balances_counts_matched_and_taker_commitments() {
        use std::time::Instant;
        use crate::config::Config;
        use crate::relay::protocol::{RelayOrder, RelayOrderSide};
        use crate::relay::state::HotOrderbookState;
        use super::super::types::BaseWatcher;

        let watcher = BaseWatcher::new(&Config::default());
        let ob = HotOrderbookState::new();
        let wallet = "0x1111111111111111111111111111111111111111";

        // 1. Wallet has 70 USDC on-chain + 0.01 ETH, an unmatched BuyTru for 40 USDC,
        //    and an unconfirmed matched BuyTru for 50 USDC -> only 20 USDC free -> unmatched 40 must be pruned!
        ob.add_order(RelayOrder {
            order_id: "b_matched_1".to_string(),
            side: RelayOrderSide::BuyTru,
            amount_tru: 10.0,
            amount_usdc: 50.0,
            price: 5.0,
            hash160_hex: "11".repeat(20),
            timelock: 1_900_000_000,
            maker_tru_address: "TMaker1".to_string(),
            maker_tru_pubkey: None,
            maker_base_address: wallet.to_string(),
            maker_solana_address: None,
            chain: "base".to_string(),
            created_at: 1_700_000_000,
            is_matched: false,
        })
        .await;
        ob.match_order("b_matched_1", "0x2222222222222222222222222222222222222222", None, "base", "TTaker1", None, None, None, None)
            .await
            .unwrap();
        ob.add_order(RelayOrder {
            order_id: "b_open_40".to_string(),
            side: RelayOrderSide::BuyTru,
            amount_tru: 8.0,
            amount_usdc: 40.0,
            price: 5.0,
            hash160_hex: "22".repeat(20),
            timelock: 1_900_000_000,
            maker_tru_address: "TMaker1".to_string(),
            maker_tru_pubkey: None,
            maker_base_address: wallet.to_string(),
            maker_solana_address: None,
            chain: "base".to_string(),
            created_at: 1_700_000_000,
            is_matched: false,
        })
        .await;

        {
            let mut cache = watcher.balance_cache.write().await;
            cache.insert(
                wallet[2..].to_string(),
                (Instant::now(), 10_000_000_000_000_000u128, 70.0, 1_000_000_000_000_000u128),
            );
        }

        watcher.verify_maker_balances(&ob, wallet).await;
        let orders = ob.orders.read().await;
        assert!(orders.contains_key("b_matched_1"), "Matched order must remain intact");
        assert!(!orders.contains_key("b_open_40"), "Excess open BuyTru must be pruned when unconfirmed matched BuyTru consumes USDC");
        drop(orders);

        // 2. If matched swap IS confirmed on-chain, it must NOT double-deduct against free balance;
        //    and two-sided SellTru stays when ETH covers claim gas (< lock gas).
        ob.mark_onchain_confirmed(&"11".repeat(20)).await;
        ob.add_order(RelayOrder {
            order_id: "b_open_60".to_string(),
            side: RelayOrderSide::BuyTru,
            amount_tru: 12.0,
            amount_usdc: 60.0,
            price: 5.0,
            hash160_hex: "33".repeat(20),
            timelock: 1_900_000_000,
            maker_tru_address: "TMaker1".to_string(),
            maker_tru_pubkey: None,
            maker_base_address: wallet.to_string(),
            maker_solana_address: None,
            chain: "base".to_string(),
            created_at: 1_700_000_000,
            is_matched: false,
        })
        .await;
        ob.add_order(RelayOrder {
            order_id: "s_open_sell".to_string(),
            side: RelayOrderSide::SellTru,
            amount_tru: 5.0,
            amount_usdc: 25.0,
            price: 5.0,
            hash160_hex: "44".repeat(20),
            timelock: 1_900_000_000,
            maker_tru_address: "TMaker1".to_string(),
            maker_tru_pubkey: None,
            maker_base_address: wallet.to_string(),
            maker_solana_address: None,
            chain: "base".to_string(),
            created_at: 1_700_000_000,
            is_matched: false,
        })
        .await;
        watcher.verify_maker_balances(&ob, wallet).await;
        assert!(ob.orders.read().await.contains_key("b_open_60"));

        // Drop ETH below lock_gas (1_000_000 Gwei = 0.001 ETH) but above claim_threshold (~0.00001 ETH)
        {
            let mut cache = watcher.balance_cache.write().await;
            cache.insert(
                wallet[2..].to_string(),
                (Instant::now(), 50_000_000_000_000u128, 70.0, 1_000_000_000_000_000u128),
            );
        }
        watcher.verify_maker_balances(&ob, wallet).await;
        let final_orders = ob.orders.read().await;
        assert!(!final_orders.contains_key("b_open_60"), "BuyTru pruned below lock gas");
        assert!(final_orders.contains_key("s_open_sell"), "SellTru kept while ETH >= claim threshold");
    }
}

