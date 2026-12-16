use std::sync::Arc;
use std::time::Duration;

use crate::relay::protocol::{RelayOrder, RelayOrderSide};
use crate::relay::state::HotOrderbookState;
use crate::tru_p2p::BlockScanner;

#[tokio::test]
async fn test_maker_heartbeat_timeout_prunes_orders() {
    let orderbook = HotOrderbookState::new();
    let session_id = 999;
    let maker_base = "0x1111111111111111111111111111111111111111";
    let future_tl = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as u32
        + 14_400;

    let order = RelayOrder {
        order_id: "order_hb_test".to_string(),
        side: RelayOrderSide::SellTru,
        amount_tru: 10.0,
        amount_usdc: 50.0,
        price: 5.0,
        hash160_hex: "0102030405060708090a0b0c0d0e0f1011121314".to_string(),
        timelock: future_tl,
        maker_tru_address: "TLXmMaker1".to_string(),
        maker_tru_pubkey: None,
        maker_base_address: maker_base.to_string(),
        maker_solana_address: None,
        chain: "base".to_string(),
        created_at: 1728000001,
        is_matched: false,
    };
    orderbook.add_order(order).await;
    orderbook
        .register_session_order(session_id, "order_hb_test", maker_base, "TLXmMaker1")
        .await;

    // 1. Immediately, order is alive and fresh
    assert!(orderbook.orders.read().await.contains_key("order_hb_test"));
    let pruned_early = orderbook.prune_stale_orders(Duration::from_secs(60)).await;
    assert!(pruned_early.is_empty(), "Order should not be pruned when fresh");

    // 2. Touch session simulates ping every 15s
    orderbook.touch_session(session_id).await;
    let pruned_touched = orderbook.prune_stale_orders(Duration::from_secs(60)).await;
    assert!(
        pruned_touched.is_empty(),
        "Order should not be pruned after heartbeat touch"
    );

    // 3. Simulate maker disconnection: set heartbeat to 65 seconds ago
    {
        let mut heartbeats = orderbook.order_heartbeats.write().await;
        heartbeats.insert(
            "order_hb_test".to_string(),
            std::time::Instant::now() - Duration::from_secs(65),
        );
    }

    // 4. Prune checks 60s timeout: order must be pruned
    let pruned = orderbook.prune_stale_orders(Duration::from_secs(60)).await;
    assert_eq!(pruned.len(), 1);
    assert_eq!(pruned[0].0, "order_hb_test");
    assert!(
        !orderbook.orders.read().await.contains_key("order_hb_test"),
        "Order must be removed after 60s heartbeat loss"
    );

    // 5. Test TRU maker reconnection with a new session_id
    let new_session_id = 999;
    let tru_order = RelayOrder {
        order_id: "order_tru_hb".to_string(),
        side: RelayOrderSide::SellTru,
        amount_tru: 5.0,
        amount_usdc: 25.0,
        price: 5.0,
        hash160_hex: "0202030405060708090a0b0c0d0e0f1011121314".to_string(),
        timelock: future_tl,
        maker_tru_address: "TLXmTRUOnlyMaker".to_string(),
        maker_tru_pubkey: None,
        maker_base_address: "0x3333333333333333333333333333333333333333".to_string(),
        maker_solana_address: None,
        chain: "base".to_string(),
        created_at: 1728000001,
        is_matched: false,
    };
    orderbook.add_order(tru_order).await;

    orderbook
        .associate_session_maker_tru(new_session_id, "TLXmTRUOnlyMaker")
        .await;
    let pruned_tru = orderbook.prune_stale_orders(Duration::from_secs(60)).await;
    assert!(
        pruned_tru.is_empty(),
        "Order should not be pruned when associated via TRU maker address"
    );
}

#[tokio::test]
async fn test_griefing_defense_timeout_and_penalty() {
    let orderbook = HotOrderbookState::new();
    let taker_base = "0x2222222222222222222222222222222222222222";
    let taker_tru = "TLXmTakerGrief";
    let now_sec = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    let order = RelayOrder {
        order_id: "order_grief_1".to_string(),
        side: RelayOrderSide::BuyTru,
        amount_tru: 10.0,
        amount_usdc: 50.0,
        price: 5.0,
        hash160_hex: "0102030405060708090a0b0c0d0e0f1011121314".to_string(),
        timelock: (now_sec + 7200) as u32,
        maker_tru_address: "TLXmMaker1".to_string(),
        maker_tru_pubkey: None,
        maker_base_address: "0x1111111111111111111111111111111111111111".to_string(),
        maker_solana_address: None,
        chain: "base".to_string(),
        created_at: now_sec,
        is_matched: false,
    };
    orderbook.add_order(order).await;

    let matched = orderbook
        .match_order("order_grief_1", taker_base, None, "base", taker_tru, None, None, None, None)
        .await
        .unwrap();
    assert!(matched.is_matched);
    orderbook
        .record_verified_taker_penalty_scope("order_grief_1", (true, false, true))
        .await;

    assert!(orderbook.is_taker_penalized(taker_base, None, taker_tru).await.is_none());

    orderbook
        .reap_expired_reservations(Duration::from_millis(0), Duration::from_secs(3600))
        .await;

    let orders = orderbook.orders.read().await;
    let restored_order = orders.get("order_grief_1").unwrap();
    assert!(
        !restored_order.is_matched,
        "Order should be un-matched and available for others"
    );

    assert!(orderbook.is_taker_penalized(taker_base, None, taker_tru).await.is_some());
    assert!(orderbook
        .is_taker_penalized("0x3333333333333333333333333333333333333333", None, "TLXmInnocent")
        .await
        .is_none());
}

#[tokio::test]
async fn test_confirmed_onchain_swap_not_penalized() {
    let orderbook = HotOrderbookState::new();
    let p2p = Arc::new(crate::tru_p2p::client::TruP2PNode::new_with_data_dir(vec![], None));
    let scanner = Arc::new(BlockScanner::new(p2p, Arc::new(crate::swap::Orderbook::new())));

    let h160 = "aabbccddeeff00112233445566778899aabbccdd".to_string();
    let swap = crate::tru_p2p::scanner::DiscoveredTruSwap {
        txid: "tx123".to_string(),
        vout: 0,
        block_height: 100,
        confirmations: 6,
        is_safe: true,
        amount_atoms: 100_000_000,
        amount_tru: 1.0,
        hash160_hex: h160.clone(),
        timelock: 1728000000,
        hours_remaining: 10.0,
        is_spent: false,
        spent_by_txid: None,
        status: crate::tru_p2p::scanner::SwapStatus::Active,
        secret_hex: None,
        raw_script: String::new(),
    };
    scanner.insert_discovered_swap(swap).await;
    orderbook.set_block_scanner(scanner).await;

    let taker_base = "0x2222222222222222222222222222222222222222";
    let taker_tru = "TLXmTakerLegit";

    let order = RelayOrder {
        order_id: "order_legit_1".to_string(),
        side: RelayOrderSide::BuyTru,
        amount_tru: 1.0,
        amount_usdc: 1.0,
        price: 1.0,
        hash160_hex: h160,
        timelock: 1728000000,
        maker_tru_address: "TLXmMaker1".to_string(),
        maker_tru_pubkey: None,
        maker_base_address: "0x1111111111111111111111111111111111111111".to_string(),
        maker_solana_address: None,
        chain: "base".to_string(),
        created_at: 1728000001,
        is_matched: false,
    };
    orderbook.add_order(order).await;
    orderbook
        .match_order("order_legit_1", taker_base, None, "base", taker_tru, None, None, None, None)
        .await
        .unwrap();

    orderbook
        .reap_expired_reservations(Duration::from_millis(0), Duration::from_secs(3600))
        .await;

    assert!(orderbook.is_taker_penalized(taker_base, None, taker_tru).await.is_none());
    let orders = orderbook.orders.read().await;
    assert!(
        !orders.contains_key("order_legit_1"),
        "Confirmed order should be removed, not resurrected"
    );
}

#[tokio::test]
async fn test_solana_taker_griefing_penalty() {
    let orderbook = HotOrderbookState::new();

    let order = RelayOrder {
        order_id: "order_sol_grief_1".to_string(),
        side: RelayOrderSide::BuyTru,
        amount_tru: 100.0,
        amount_usdc: 50.0,
        price: 0.5,
        hash160_hex: "0102030405060708090a0b0c0d0e0f1011121314".to_string(),
        timelock: 1800000000,
        maker_tru_address: "TLXmMakerSolGrief".to_string(),
        maker_tru_pubkey: None,
        maker_base_address: "".to_string(),
        maker_solana_address: Some("SolMaker111111111111111111111111111111111".to_string()),
        chain: "solana".to_string(),
        created_at: 1000,
        is_matched: false,
    };
    orderbook.add_order(order).await;

    let taker_sol = "SolTakerGriefer1111111111111111111111111111";
    let taker_tru = "TLXmTakerSolGrief";

    assert!(orderbook.is_taker_penalized("", Some(taker_sol), taker_tru).await.is_none());

    let matched = orderbook
        .match_order("order_sol_grief_1", "", Some(taker_sol), "solana", taker_tru, None, None, None, None)
        .await
        .unwrap();
    assert!(matched.is_matched);
    orderbook
        .record_verified_taker_penalty_scope("order_sol_grief_1", (false, true, true))
        .await;

    // Expire immediately
    orderbook
        .reap_expired_reservations(Duration::from_millis(0), Duration::from_secs(3600))
        .await;

    // Taker Solana address must now be penalized
    assert!(orderbook.is_taker_penalized("", Some(taker_sol), taker_tru).await.is_some());
    assert!(orderbook.is_taker_penalized("", Some(taker_sol), "TLXmOther").await.is_some());
    assert!(orderbook.is_taker_penalized("", Some("SolInnocent11111111111111111111111111111111"), "TLXmOther").await.is_none());
}

#[tokio::test]
async fn test_solana_and_base_confirmed_swap_not_penalized() {
    let orderbook = HotOrderbookState::new();
    let h160 = "1122334455667788990011223344556677889900";
    orderbook.mark_onchain_confirmed(h160).await;

    let order = RelayOrder {
        order_id: "order_sol_confirmed".to_string(),
        side: RelayOrderSide::BuyTru,
        amount_tru: 50.0,
        amount_usdc: 25.0,
        price: 0.5,
        hash160_hex: h160.to_string(),
        timelock: 1800000000,
        maker_tru_address: "TLXmMakerSolConf".to_string(),
        maker_tru_pubkey: None,
        maker_base_address: "".to_string(),
        maker_solana_address: Some("SolMaker222222222222222222222222222222222".to_string()),
        chain: "solana".to_string(),
        created_at: 1000,
        is_matched: false,
    };
    orderbook.add_order(order).await;

    let taker_sol = "SolTakerLegit22222222222222222222222222222";
    let taker_tru = "TLXmTakerSolLegit";
    orderbook
        .match_order("order_sol_confirmed", "", Some(taker_sol), "solana", taker_tru, None, None, None, None)
        .await
        .unwrap();

    orderbook
        .reap_expired_reservations(Duration::from_millis(0), Duration::from_secs(3600))
        .await;

    // Must NOT be penalized because swap was confirmed on-chain
    assert!(orderbook.is_taker_penalized("", Some(taker_sol), taker_tru).await.is_none());
    assert!(!orderbook.orders.read().await.contains_key("order_sol_confirmed"));
}

#[tokio::test]
async fn test_non_loopback_ip_rotating_pubkey_griefing_penalized_loopback_exempt() {
    use std::net::{IpAddr, Ipv4Addr};

    let orderbook = HotOrderbookState::new();
    let attacker_ip = Some(IpAddr::V4(Ipv4Addr::new(198, 51, 100, 44)));
    let loopback_ip = Some(IpAddr::V4(Ipv4Addr::LOCALHOST));

    for idx in 0..2 {
        let oid = format!("order_ip_grief_{}", idx);
        let order = RelayOrder {
            order_id: oid.clone(),
            side: RelayOrderSide::BuyTru,
            amount_tru: 5.0,
            amount_usdc: 2.5,
            price: 0.5,
            hash160_hex: format!("{:040x}", idx + 10),
            timelock: 1800000000,
            maker_tru_address: format!("TLXmMaker{}", idx),
            maker_tru_pubkey: None,
            maker_base_address: format!("0x{:040x}", idx + 100),
            maker_solana_address: None,
            chain: "base".to_string(),
            created_at: 1000,
            is_matched: false,
        };
        orderbook.add_order(order).await;
        // Attacker rotates EVM + TRU keys each time while keeping the same non-loopback IP
        let rot_base = format!("0x{:040x}", idx + 900);
        let rot_tru = format!("TLXmRot{}", idx);
        orderbook
            .match_order(&oid, &rot_base, None, "base", &rot_tru, None, None, None, None)
            .await
            .unwrap();
        orderbook.record_reservation_ip(&oid, attacker_ip).await;
        orderbook
            .reap_expired_reservations(Duration::from_millis(0), Duration::from_secs(120))
            .await;
    }

    assert!(
        orderbook.is_ip_penalized(attacker_ip).await.is_some(),
        "Non-loopback IP abandoning 2 BuyTru reservations with rotated keys must be penalized"
    );
    assert!(
        orderbook.is_ip_penalized(loopback_ip).await.is_none(),
        "Loopback IP must remain exempt for local node workflows"
    );
}

#[tokio::test]
async fn test_solana_sell_tru_abandonment_ignores_spoofed_taker_base_address() {
    let orderbook = HotOrderbookState::new();
    let now_sec = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let victim_sol = crate::core::keys::base58_encode(&[0x44u8; 32]);
    let victim_tru = "TLXmSolTakerReal1111111111111111111";

    orderbook
        .add_order(RelayOrder {
            order_id: "sol_sell_grief_bypass".to_string(),
            side: RelayOrderSide::SellTru,
            amount_tru: 10.0,
            amount_usdc: 25.0,
            price: 2.5,
            hash160_hex: "ef".repeat(20),
            timelock: (now_sec + 7200) as u32,
            maker_tru_address: "TMakerSolSell111111111111111111111".to_string(),
            maker_tru_pubkey: None,
            maker_base_address: String::new(),
            maker_solana_address: Some("SolMakerSell111111111111111111111111111111".to_string()),
            chain: "solana".to_string(),
            created_at: now_sec,
            is_matched: false,
        })
        .await;

    for i in 0..3 {
        let spoofed_base = format!("0x{:040x}", i + 5000);
        orderbook
            .match_order(
                "sol_sell_grief_bypass",
                &spoofed_base,
                Some(&victim_sol),
                "solana",
                victim_tru,
                None,
                None,
                None,
                None,
            )
            .await
            .unwrap();
        orderbook
            .record_verified_taker_penalty_scope("sol_sell_grief_bypass", (false, true, true))
            .await;
        orderbook
            .reap_expired_reservations(Duration::from_millis(0), Duration::from_secs(120))
            .await;
    }

    assert!(
        orderbook.is_taker_penalized("", Some(&victim_sol), victim_tru).await.is_some(),
        "3rd Solana SellTru abandonment must penalize verified Solana/TRU identity even with rotating taker_base_address"
    );
}

