use std::sync::Arc;
use crate::config::Config;
use crate::relay::base_watcher::BaseWatcher;
use crate::relay::crypto::{canonical_order_message, canonical_take_message, pubkey_to_eth_address, sign_personal_message};
use crate::relay::protection::ConnectionGuard;
use crate::relay::protocol::{RelayOrder, RelayOrderSide, SignedOrderPayload, TakeOrderPayload};
use crate::relay::server::{handle_submit_order, handle_take_order};
use crate::relay::server::types::RelayServerContext;
use crate::relay::solana_watcher::SolanaWatcher;
use crate::relay::state::HotOrderbookState;
use crate::relay::utxo_guard::UtxoGuard;
use crate::tru_p2p::BlockScanner;

fn test_ctx(max_per_min: usize) -> RelayServerContext {
    let cfg = Config {
        base_rpc_url: "http://127.0.0.1:9".to_string(),
        solana_rpc_url: "http://127.0.0.1:9".to_string(),
        ..Config::default()
    };
    let p2p = Arc::new(crate::tru_p2p::client::TruP2PNode::new_with_data_dir(vec![], None));
    let block_scanner = Arc::new(BlockScanner::new(p2p, Arc::new(crate::swap::Orderbook::new())));
    RelayServerContext {
        orderbook: HotOrderbookState::new(),
        guard: ConnectionGuard::new(max_per_min),
        utxo_guard: UtxoGuard::new(),
        base_watcher: BaseWatcher::new(&cfg),
        solana_watcher: SolanaWatcher::new(&cfg),
        mode_str: "Test".to_string(),
        block_scanner,
    }
}

#[tokio::test]
async fn test_try_add_order_blocks_duplicate_order_id_and_hash160() {
    let ob = HotOrderbookState::new();
    let o1 = RelayOrder {
        order_id: "order_dup_1".into(), side: RelayOrderSide::SellTru, amount_tru: 5.0, amount_usdc: 25.0,
        price: 5.0, hash160_hex: "0xAaBbCcDdEeFf0011223344556677889900112233".into(),
        timelock: 1_900_000_000, maker_tru_address: "T11111111111111111111111111111111".into(),
        maker_tru_pubkey: None, maker_base_address: "0x1111111111111111111111111111111111111111".into(),
        maker_solana_address: None, chain: "base".into(), created_at: 1_700_000_000, is_matched: false,
    };
    assert!(ob.try_add_order(o1.clone()).await.is_ok());

    let mut dup_id = o1.clone();
    dup_id.order_id = "0xORDER_DUP_1".into();
    dup_id.hash160_hex = "1122334455667788990011223344556677889900".into();
    assert!(ob.try_add_order(dup_id).await.is_err());

    let mut dup_hash = o1.clone();
    dup_hash.order_id = "order_dup_2".into();
    dup_hash.hash160_hex = "aabbccddeeff0011223344556677889900112233".into();
    assert!(ob.try_add_order(dup_hash).await.is_err());
    assert_eq!(ob.orders.read().await.len(), 1);
}

#[tokio::test]
async fn test_solana_submit_rate_limit_ignores_spoofed_maker_base_address() {
    let ctx = test_ctx(5);
    let keypair_64 = [7u8; 64];
    let priv_32: [u8; 32] = keypair_64[0..32].try_into().unwrap();
    let signing_key = ed25519_dalek::SigningKey::from_bytes(&priv_32);
    let sol_addr = crate::core::keys::base58_encode(&signing_key.verifying_key().to_bytes());
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as u32;
    let h = "1212121212121212121212121212121212121212";
    ctx.solana_watcher.balance_cache.write().await.insert(sol_addr.clone(), (std::time::Instant::now(), 0, 0.0, false));

    let dummy_tru_kp = crate::core::keys::generate_keypair();
    let dummy_tru = dummy_tru_kp.address.clone();
    let dom = crate::relay::crypto::default_relay_domain(false);
    let msg0 = canonical_order_message("sol_rl_0", "BUY_TRU", "solana", 10.0, 50.0, h, now + 3600, &dummy_tru, &sol_addr, &dom);
    let sig0 = crate::relay::crypto::sign_solana_message(&msg0, &keypair_64).unwrap();
    let sig0_tru = crate::relay::crypto::sign_tru_message(&msg0, &dummy_tru_kp.priv_key).unwrap();
    let first = SignedOrderPayload {
        order_id: "sol_rl_0".into(), side: RelayOrderSide::BuyTru, amount_tru: 10.0, amount_usdc: 50.0,
        hash160_hex: h.into(), timelock: now + 3600,
        maker_tru_address: dummy_tru.clone(), maker_tru_pubkey: None,
        maker_base_address: format!("0x{:040x}", 1), maker_solana_address: Some(sol_addr.clone()),
        chain: "solana".into(), created_at: None, signature_base: String::new(),
        signature_solana: Some(sig0), signature_tru: Some(sig0_tru),
    };
    if let crate::relay::protocol::RelayBroadcastEvent::Error { code, .. } = *handle_submit_order(&ctx, first).await.unwrap_err() {
        assert_ne!(code, "RATE_LIMITED");
    }

    let second_msg = canonical_order_message("sol_rl_1", "BUY_TRU", "solana", 10.0, 50.0, h, now + 3600, &dummy_tru, &sol_addr, &dom);
    let second_sig = crate::relay::crypto::sign_solana_message(&second_msg, &keypair_64).unwrap();
    let second_sig_tru = crate::relay::crypto::sign_tru_message(&second_msg, &dummy_tru_kp.priv_key).unwrap();
    let second = SignedOrderPayload {
        order_id: "sol_rl_1".into(), side: RelayOrderSide::BuyTru, amount_tru: 10.0, amount_usdc: 50.0,
        hash160_hex: h.into(), timelock: now + 3600,
        maker_tru_address: dummy_tru, maker_tru_pubkey: None,
        maker_base_address: format!("0x{:040x}", 99), maker_solana_address: Some(sol_addr),
        chain: "solana".into(), created_at: None, signature_base: String::new(),
        signature_solana: Some(second_sig), signature_tru: Some(second_sig_tru),
    };
    match *handle_submit_order(&ctx, second).await.unwrap_err() {
        crate::relay::protocol::RelayBroadcastEvent::Error { code, .. } => assert_eq!(code, "RATE_LIMITED"),
        other => panic!("Expected RATE_LIMITED, got {:?}", other),
    }
}

#[tokio::test]
async fn test_take_order_uppercase_0x_self_trade_and_allocation_release() {
    let ctx = test_ctx(50);
    let secp = secp256k1::Secp256k1::new();
    let sk_bytes = [9u8; 32];
    let sk = secp256k1::SecretKey::from_slice(&sk_bytes).unwrap();
    let maker_base = pubkey_to_eth_address(&secp256k1::PublicKey::from_secret_key(&secp, &sk));
    let upper_0x_maker = format!("0X{}", &maker_base[2..]);
    let taker_tru_kp = crate::core::keys::generate_keypair();
    let taker_tru = taker_tru_kp.address.as_str();

    ctx.orderbook.add_order(RelayOrder {
        order_id: "ord_case_0x".into(), side: RelayOrderSide::SellTru, amount_tru: 10.0, amount_usdc: 50.0,
        price: 5.0, hash160_hex: "abababababababababababababababababababab".into(),
        timelock: 1_900_000_000, maker_tru_address: "TLXm111111111111111111111111111111".into(),
        maker_tru_pubkey: None, maker_base_address: maker_base.clone(), maker_solana_address: None,
        chain: "base".into(), created_at: 1_700_000_000, is_matched: false,
    }).await;

    let msg = canonical_take_message("ord_case_0x", &upper_0x_maker, taker_tru, &crate::relay::crypto::default_relay_domain(false));
    let sig = sign_personal_message(&msg, &sk_bytes).unwrap();
    let sig_tru = crate::relay::crypto::sign_tru_message(&msg, &taker_tru_kp.priv_key).unwrap();
    let payload = TakeOrderPayload {
        order_id: "ord_case_0x".into(), taker_base_address: upper_0x_maker.clone(),
        taker_solana_address: None, chain: "base".into(), taker_tru_address: taker_tru.into(),
        taker_tru_pubkey: None, signature_base: Some(sig), signature_solana: None, signature_tru: Some(sig_tru),
    };
    match *handle_take_order(&ctx, payload).await.unwrap_err() {
        crate::relay::protocol::RelayBroadcastEvent::Error { code, .. } => assert_eq!(code, "SELF_TRADE_PROHIBITED"),
        other => panic!("Expected SELF_TRADE_PROHIBITED, got {:?}", other),
    }

    ctx.orderbook.reserve_tentative_allocation(
        "ord_alloc_0x", &RelayOrderSide::SellTru, "base", &upper_0x_maker, None, taker_tru, 40.0, 0,
    ).await;
    assert_eq!(ctx.orderbook.get_taker_allocated_usdc_atomic(&maker_base, 300).await, 40_000_000);
    ctx.orderbook.release_tentative_allocation(
        "ord_alloc_0x", &RelayOrderSide::SellTru, "base", &maker_base[2..], None, taker_tru,
    ).await;
    assert_eq!(ctx.orderbook.get_taker_allocated_usdc_atomic(&upper_0x_maker, 300).await, 0);

    {
        let mut penalties = ctx.orderbook.penalized_takers.write().await;
        penalties.insert(maker_base[2..].to_lowercase(), std::time::Instant::now() + std::time::Duration::from_secs(600));
    }
    assert!(ctx.orderbook.is_taker_penalized(&maker_base, None, "TUnused111111111111111111111111111").await.is_some());
    assert!(ctx.orderbook.is_taker_penalized(&upper_0x_maker, None, "TUnused111111111111111111111111111").await.is_some());
}

#[tokio::test]
async fn test_submit_balance_check_counts_matched_inflight_and_normalizes_base() {
    let ctx = test_ctx(50);
    let maker_base = "0x2222222222222222222222222222222222222222";
    let maker_tru = crate::core::keys::pkh_to_tru_address(&[22u8; 20]);
    {
        let mut bal = ctx.base_watcher.balance_cache.write().await;
        bal.insert(maker_base[2..].to_string(), (std::time::Instant::now(), 10_000_000_000_000_000u128, 60.0, 1_000_000_000_000_000u128));
    }
    ctx.orderbook.add_order(RelayOrder {
        order_id: "inflight_buy_1".into(), side: RelayOrderSide::BuyTru, amount_tru: 10.0, amount_usdc: 50.0,
        price: 5.0, hash160_hex: "3333333333333333333333333333333333333333".into(),
        timelock: 1_900_000_000, maker_tru_address: maker_tru.clone(),
        maker_tru_pubkey: None, maker_base_address: maker_base.to_string(), maker_solana_address: None,
        chain: "base".into(), created_at: 1_700_000_000, is_matched: true,
    }).await;
    ctx.orderbook.matched_reservations.write().await.insert(
        "inflight_buy_1".into(),
        (std::time::Instant::now(), "9999999999999999999999999999999999999999".into(), None, "TTaker".into()),
    );

    let p = SignedOrderPayload {
        order_id: "new_buy_2".into(), side: RelayOrderSide::BuyTru, amount_tru: 4.0, amount_usdc: 20.0,
        hash160_hex: "4444444444444444444444444444444444444444".into(), timelock: 1_900_000_000,
        maker_tru_address: maker_tru, maker_tru_pubkey: None,
        maker_base_address: format!(" 0X{} ", &maker_base[2..]), maker_solana_address: None,
        chain: "base".into(), created_at: None, signature_base: String::new(),
        signature_solana: None, signature_tru: None,
    };
    match *crate::relay::server::submit::balance_check::validate_maker_balances(&ctx, &p, false).await.unwrap_err() {
        crate::relay::protocol::RelayBroadcastEvent::Error { code, .. } => assert_eq!(code, "INSUFFICIENT_USDC_BALANCE"),
        other => panic!("Expected INSUFFICIENT_USDC_BALANCE, got {:?}", other),
    }
}
