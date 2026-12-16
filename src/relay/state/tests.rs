use std::time::Duration;
use super::types::HotOrderbookState;

#[tokio::test]
async fn test_reap_expired_reservations_cleans_penalties() {
    let state = HotOrderbookState::new();
    let old_time = std::time::Instant::now() - Duration::from_secs(10);
    {
        let mut pen = state.penalized_takers.write().await;
        pen.insert("expired_taker".to_string(), old_time);
        pen.insert("active_taker".to_string(), std::time::Instant::now() + Duration::from_secs(3600));
    }

    state.reap_expired_reservations(Duration::from_secs(300), Duration::from_secs(3600)).await;

    let pen = state.penalized_takers.read().await;
    assert!(!pen.contains_key("expired_taker"), "Expired penalty must be pruned to avoid memory leak");
    assert!(pen.contains_key("active_taker"), "Active penalty must be preserved");
}

#[tokio::test]
async fn test_remove_order_with_case_and_hex_prefix_fallback() {
    let state = HotOrderbookState::new();
    let order = crate::relay::protocol::RelayOrder {
        order_id: "abcdef123456".to_string(),
        side: crate::relay::protocol::RelayOrderSide::SellTru,
        amount_tru: 10.0,
        amount_usdc: 50.0,
        price: 5.0,
        hash160_hex: "0102030405060708090a0b0c0d0e0f1011121314".to_string(),
        timelock: 1000,
        maker_tru_address: "tru1dummy".to_string(),
        maker_tru_pubkey: None,
        maker_base_address: "0x1234567890abcdef1234567890abcdef12345678".to_string(),
        maker_solana_address: Some("9LcYp5JB7vpUEPVhCnYjAQjznkCgYnTY42YyWAjBVaMQ".to_string()),
        chain: "solana".to_string(),
        created_at: 1000,
        is_matched: false,
    };
    state.add_order(order).await;

    let removed = state.remove_order("0xABCDEF123456", "Test removal").await;
    assert!(removed.is_some(), "Order must be found and removed via 0x and case-insensitive fallback");
    assert_eq!(removed.unwrap().order_id, "abcdef123456");

    assert!(state.orders.read().await.is_empty());
    assert!(state.solana_maker_index.read().await.is_empty());
    assert!(state.active_solana_addresses.read().await.is_empty());
    assert!(state.order_heartbeats.read().await.is_empty());
}

#[tokio::test]
async fn test_match_order_rejects_empty_solana_and_invalid_base_addresses() {
    let state = HotOrderbookState::new();
    let mk = |id: &str, chain: &str| crate::relay::protocol::RelayOrder {
        order_id: id.into(),
        side: crate::relay::protocol::RelayOrderSide::SellTru,
        amount_tru: 5.0,
        amount_usdc: 25.0,
        price: 5.0,
        hash160_hex: "0102030405060708090a0b0c0d0e0f1011121314".into(),
        timelock: 1_800_000_000,
        maker_tru_address: "tru1dummy".into(),
        maker_tru_pubkey: None,
        maker_base_address: "0x1234567890abcdef1234567890abcdef12345678".into(),
        maker_solana_address: Some("9LcYp5JB7vpUEPVhCnYjAQjznkCgYnTY42YyWAjBVaMQ".into()),
        chain: chain.into(),
        created_at: 1000,
        is_matched: false,
    };
    state.add_order(mk("sol1", "solana")).await;
    state.add_order(mk("base1", "base")).await;

    let res_sol = state.match_order("sol1", "", Some("   "), "solana", "tru1taker", None, None, None, None).await;
    assert!(res_sol.is_err());
    assert!(!state.orders.read().await.get("sol1").unwrap().is_matched);
    assert!(state.taker_allocations_solana.read().await.is_empty());

    let res_base = state.match_order("base1", "not_hex_addr", None, "base", "tru1taker", None, None, None, None).await;
    assert!(res_base.is_err());
    assert!(!state.orders.read().await.get("base1").unwrap().is_matched);
    assert!(state.taker_allocations_base.read().await.is_empty());
}

#[tokio::test]
async fn test_reap_expired_reservations_evicts_old_sell_tru_abandonments() {
    let state = HotOrderbookState::new();
    let now = std::time::Instant::now();
    {
        let mut counts = state.sell_tru_abandonments.write().await;
        counts.insert("stale_taker".to_string(), (2, now - Duration::from_secs(3605)));
        counts.insert("recent_taker".to_string(), (1, now - Duration::from_secs(60)));
    }

    state.reap_expired_reservations(Duration::from_secs(300), Duration::from_secs(3600)).await;

    let counts = state.sell_tru_abandonments.read().await;
    assert!(
        !counts.contains_key("stale_taker"),
        "SellTru abandonment counter past 1h TTL must be evicted"
    );
    assert_eq!(counts.get("recent_taker").map(|(c, _)| *c), Some(1));
}

#[tokio::test]
async fn test_taker_allocation_uses_shared_reservation_ttl_window() {
    use super::types::{TakerAllocation, ORDER_RESERVATION_TTL_SECS};
    assert_eq!(ORDER_RESERVATION_TTL_SECS, 600);

    let state = HotOrderbookState::new();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    {
        let mut allocs = state.taker_allocations_base.write().await;
        allocs.insert(
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string(),
            vec![
                TakerAllocation {
                    order_id: "active_450s".into(),
                    amount_usdc: 12.5,
                    amount_usdc_atomic: 12_500_000,
                    amount_atoms: 0,
                    matched_at: now.saturating_sub(450),
                },
                TakerAllocation {
                    order_id: "expired_605s".into(),
                    amount_usdc: 20.0,
                    amount_usdc_atomic: 20_000_000,
                    amount_atoms: 0,
                    matched_at: now.saturating_sub(ORDER_RESERVATION_TTL_SECS + 5),
                },
            ],
        );
    }

    let allocated = state
        .get_taker_allocated_usdc_atomic("0xAaAaAaAaAaAaAaAaAaAaAaAaAaAaAaAaAaAaAaAa", ORDER_RESERVATION_TTL_SECS)
        .await;
    assert_eq!(
        allocated, 12_500_000,
        "Allocations inside the unified {}s reservation window must remain accounted",
        ORDER_RESERVATION_TTL_SECS
    );
}

#[tokio::test]
async fn test_reap_expired_reservations_drops_orders_near_or_past_timelock() {
    let state = HotOrderbookState::new();
    let now_unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let order = crate::relay::protocol::RelayOrder {
        order_id: "near_expiry_order".into(),
        side: crate::relay::protocol::RelayOrderSide::SellTru,
        amount_tru: 5.0,
        amount_usdc: 25.0,
        price: 5.0,
        hash160_hex: "0102030405060708090a0b0c0d0e0f1011121314".into(),
        timelock: (now_unix + 300) as u32, // < 900s buffer: must be evicted instead of relisted
        maker_tru_address: "tru1dummy".into(),
        maker_tru_pubkey: None,
        maker_base_address: "0x1234567890abcdef1234567890abcdef12345678".into(),
        maker_solana_address: None,
        chain: "base".into(),
        created_at: now_unix,
        is_matched: true,
    };
    state.add_order(order).await;
    state.matched_reservations.write().await.insert(
        "near_expiry_order".to_string(),
        (
            std::time::Instant::now() - Duration::from_secs(605),
            "0x9999999999999999999999999999999999999999".to_string(),
            None,
            "tru1taker".to_string(),
        ),
    );

    state
        .reap_expired_reservations(Duration::from_secs(600), Duration::from_secs(300))
        .await;

    assert!(
        state.orders.read().await.get("near_expiry_order").is_none(),
        "Expired reservation whose timelock has <900s remaining must be removed, not relisted"
    );
}


