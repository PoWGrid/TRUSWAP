use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::config::Config;
use crate::relay::base_watcher::BaseWatcher;
use crate::relay::crypto::{canonical_order_message, canonical_take_message_solana};
use crate::relay::protection::ConnectionGuard;
use crate::relay::protocol::{
    RelayBroadcastEvent, RelayOrderSide, SignedOrderPayload, TakeOrderPayload,
};
use crate::relay::server::types::RelayServerContext;
use crate::relay::server::{handle_submit_order, handle_take_order};
use crate::relay::solana_watcher::SolanaWatcher;
use crate::relay::state::HotOrderbookState;
use crate::relay::utxo_guard::UtxoGuard;
use crate::tru_p2p::BlockScanner;

#[tokio::test]
async fn test_submit_order_validates_base_address() {
    let cfg = Config::default();
    let orderbook = HotOrderbookState::new();
    let guard = ConnectionGuard::new(100);
    let utxo_guard = UtxoGuard::new();
    let base_watcher = BaseWatcher::new(&cfg);
    let solana_watcher = SolanaWatcher::new(&cfg);
    let p2p = Arc::new(crate::tru_p2p::client::TruP2PNode::new_with_data_dir(vec![], None));
    let block_scanner = Arc::new(BlockScanner::new(p2p, Arc::new(crate::swap::Orderbook::new())));

    let ctx = RelayServerContext {
        orderbook: orderbook.clone(),
        guard,
        utxo_guard,
        base_watcher,
        solana_watcher,
        mode_str: "Test".to_string(),
        block_scanner,
    };

    let now_sec = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    let invalid_payload = SignedOrderPayload {
        order_id: "order_inv_1".to_string(),
        side: RelayOrderSide::SellTru,
        amount_tru: 1.0,
        amount_usdc: 5.0,
        hash160_hex: "0102030405060708090a0b0c0d0e0f1011121314".to_string(),
        timelock: (now_sec + 7200) as u32,
        maker_tru_address: "TLXm111111111111111111111111111111".to_string(),
        maker_tru_pubkey: None,
        maker_base_address: "0xinvalid_short".to_string(),
        maker_solana_address: None,
        chain: "base".to_string(),
        signature_base: String::new(),
        signature_solana: None,
        signature_tru: Some("fake_sig".to_string()),
        created_at: None,
    };

    let res = handle_submit_order(&ctx, invalid_payload).await.map_err(|e| *e);
    match res {
        Err(RelayBroadcastEvent::Error { code, .. }) => {
            assert_eq!(code, "INVALID_BASE_ADDRESS");
        }
        _ => panic!("Expected INVALID_BASE_ADDRESS error"),
    }

    let excessive_payload = SignedOrderPayload {
        order_id: "order_exc_1".to_string(),
        side: RelayOrderSide::SellTru,
        amount_tru: 100_000_001.0,
        amount_usdc: 5.0,
        hash160_hex: "0102030405060708090a0b0c0d0e0f1011121314".to_string(),
        timelock: (now_sec + 7200) as u32,
        maker_tru_address: "TLXm111111111111111111111111111111".to_string(),
        maker_tru_pubkey: None,
        maker_base_address: "0x1111111111111111111111111111111111111111".to_string(),
        maker_solana_address: None,
        chain: "base".to_string(),
        signature_base: String::new(),
        signature_solana: None,
        signature_tru: Some("fake_sig".to_string()),
        created_at: None,
    };
    let res_exc = handle_submit_order(&ctx, excessive_payload).await.map_err(|e| *e);
    match res_exc {
        Err(RelayBroadcastEvent::Error { code, .. }) => {
            assert_eq!(code, "INVALID_AMOUNT");
        }
        _ => panic!("Expected INVALID_AMOUNT error for excessive amount"),
    }
}

#[tokio::test]
async fn test_solana_order_lifecycle_and_take() {
    let cfg = Config::default();
    let orderbook = HotOrderbookState::new();
    let guard = ConnectionGuard::new(100);
    let utxo_guard = UtxoGuard::new();
    let base_watcher = BaseWatcher::new(&cfg);
    let solana_watcher = SolanaWatcher::new(&cfg);
    let p2p = Arc::new(crate::tru_p2p::client::TruP2PNode::new_with_data_dir(vec![], None));
    let block_scanner = Arc::new(BlockScanner::new(p2p, Arc::new(crate::swap::Orderbook::new())));

    let ctx = RelayServerContext {
        orderbook: orderbook.clone(),
        guard,
        utxo_guard,
        base_watcher,
        solana_watcher,
        mode_str: "Test".to_string(),
        block_scanner,
    };

    let now_sec = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    // 1. Invalid Solana address format rejection
    let invalid_sol_payload = SignedOrderPayload {
        order_id: "order_sol_inv".to_string(),
        side: RelayOrderSide::SellTru,
        amount_tru: 1.0,
        amount_usdc: 5.0,
        hash160_hex: "0102030405060708090a0b0c0d0e0f1011121314".to_string(),
        timelock: (now_sec + 7200) as u32,
        maker_tru_address: "TLXm111111111111111111111111111111".to_string(),
        maker_tru_pubkey: None,
        maker_base_address: String::new(),
        maker_solana_address: Some("invalid_solana_addr".to_string()),
        chain: "solana".to_string(),
        signature_base: String::new(),
        signature_solana: Some("fake_sig".to_string()),
        signature_tru: None,
        created_at: None,
    };
    let res_inv = handle_submit_order(&ctx, invalid_sol_payload).await.map_err(|e| *e);
    assert!(matches!(res_inv, Err(RelayBroadcastEvent::Error { ref code, .. }) if code == "INVALID_SOLANA_ADDRESS"));

    // 2. Solana maker keypair and valid Ed25519 signature
    let dummy_sol_keypair = [42u8; 64];
    let priv_bytes: [u8; 32] = dummy_sol_keypair[0..32].try_into().unwrap();
    let signing_key = ed25519_dalek::SigningKey::from_bytes(&priv_bytes);
    let sol_pubkey_bytes = signing_key.verifying_key().to_bytes();
    let sol_pubkey_b58 = crate::core::keys::base58_encode(&sol_pubkey_bytes);

    let maker_tru_kp = crate::core::keys::generate_keypair();
    let maker_tru_addr = maker_tru_kp.address.clone();
    ctx.utxo_guard.balances.write().await.insert(maker_tru_addr.clone(), 2_000_000_000);

    {
        let mut cache = ctx.solana_watcher.balance_cache.write().await;
        cache.insert(sol_pubkey_b58.clone(), (std::time::Instant::now(), 500_000_000, 1000.0, true));
    }

    let sol_order_id = "sol_order_001".to_string();
    let hash160_hex = "0102030405060708090a0b0c0d0e0f1011121314";
    let timelock = (now_sec + 7200) as u32;

    let canon_msg = canonical_order_message(
        &sol_order_id,
        "SELL_TRU",
        "solana",
        5.0,
        25.0,
        hash160_hex,
        timelock,
        &maker_tru_addr,
        &sol_pubkey_b58,
        &crate::relay::crypto::default_relay_domain(false),
    );
    let tru_sig = crate::relay::crypto::sign_tru_message(&canon_msg, &maker_tru_kp.priv_key).unwrap();
    let sol_sig = crate::relay::crypto::sign_solana_message(&canon_msg, &dummy_sol_keypair).unwrap();

    let valid_sol_payload = SignedOrderPayload {
        order_id: sol_order_id.clone(),
        side: RelayOrderSide::SellTru,
        amount_tru: 5.0,
        amount_usdc: 25.0,
        hash160_hex: hash160_hex.to_string(),
        timelock,
        maker_tru_address: maker_tru_addr.clone(),
        maker_tru_pubkey: Some(hex::encode(maker_tru_kp.pub_key)),
        maker_base_address: String::new(),
        maker_solana_address: Some(sol_pubkey_b58.clone()),
        chain: "solana".to_string(),
        signature_base: String::new(),
        signature_solana: Some(sol_sig),
        signature_tru: Some(tru_sig),
        created_at: Some(now_sec),
    };

    let submit_res = handle_submit_order(&ctx, valid_sol_payload).await;
    assert!(submit_res.is_ok(), "Solana order submission must succeed: {:?}", submit_res);

    // 3. Taker taking Solana order
    let dummy_taker_keypair = [77u8; 64];
    let taker_priv: [u8; 32] = dummy_taker_keypair[0..32].try_into().unwrap();
    let taker_signing_key = ed25519_dalek::SigningKey::from_bytes(&taker_priv);
    let taker_sol_b58 = crate::core::keys::base58_encode(&taker_signing_key.verifying_key().to_bytes());
    let taker_tru_kp = crate::core::keys::generate_keypair();
    let taker_tru = taker_tru_kp.address.clone();

    // 3a. Unauthenticated take must fail
    let unauth_take = TakeOrderPayload {
        order_id: sol_order_id.clone(),
        taker_base_address: String::new(),
        taker_solana_address: Some(taker_sol_b58.clone()),
        chain: "solana".to_string(),
        taker_tru_address: taker_tru.clone(),
        taker_tru_pubkey: None,
        signature_base: None,
        signature_solana: None,
        signature_tru: None,
    };
    let res_unauth = handle_take_order(&ctx, unauth_take).await.map_err(|e| *e);
    assert!(matches!(res_unauth, Err(RelayBroadcastEvent::Error { ref code, .. }) if code == "INVALID_TAKER_SIGNATURE"));

    // 3b. Authenticated take with valid Solana + TRU signatures succeeds
    let canon_take = canonical_take_message_solana(&sol_order_id, &taker_sol_b58, &taker_tru, &crate::relay::crypto::default_relay_domain(false));
    let taker_sig = crate::relay::crypto::sign_solana_message(&canon_take, &dummy_taker_keypair).unwrap();
    let taker_tru_sig = crate::relay::crypto::sign_tru_message(&canon_take, &taker_tru_kp.priv_key).unwrap();

    {
        let mut cache = ctx.solana_watcher.balance_cache.write().await;
        cache.insert(taker_sol_b58.clone(), (std::time::Instant::now(), 500_000_000, 1000.0, true));
    }

    // Missing TRU signature on Solana SellTru take must be rejected
    let sol_only_take = TakeOrderPayload {
        order_id: sol_order_id.clone(),
        taker_base_address: String::new(),
        taker_solana_address: Some(taker_sol_b58.clone()),
        chain: "solana".to_string(),
        taker_tru_address: taker_tru.clone(),
        taker_tru_pubkey: None,
        signature_base: None,
        signature_solana: Some(taker_sig.clone()),
        signature_tru: None,
    };
    let res_sol_only = handle_take_order(&ctx, sol_only_take).await.map_err(|e| *e);
    assert!(matches!(res_sol_only, Err(RelayBroadcastEvent::Error { ref code, .. }) if code == "INVALID_TAKER_SIGNATURE"));

    let auth_take = TakeOrderPayload {
        order_id: sol_order_id.clone(),
        taker_base_address: String::new(),
        taker_solana_address: Some(taker_sol_b58.clone()),
        chain: "solana".to_string(),
        taker_tru_address: taker_tru.clone(),
        taker_tru_pubkey: None,
        signature_base: None,
        signature_solana: Some(taker_sig),
        signature_tru: Some(taker_tru_sig),
    };
    let res_auth = handle_take_order(&ctx, auth_take).await;
    assert!(res_auth.is_ok(), "Authenticated Solana take must succeed: {:?}", res_auth);

    let orders = orderbook.orders.read().await;
    let matched_order = orders.get(&sol_order_id).unwrap();
    assert!(matched_order.is_matched);
    assert_eq!(matched_order.chain, "solana");
    assert_eq!(matched_order.maker_solana_address.as_deref(), Some(sol_pubkey_b58.as_str()));
}

#[tokio::test]
async fn test_cancel_order_empty_or_whitespace_id() {
    let cfg = Config::default();
    let ctx = RelayServerContext {
        orderbook: HotOrderbookState::new(),
        guard: ConnectionGuard::new(100),
        utxo_guard: UtxoGuard::new(),
        base_watcher: BaseWatcher::new(&cfg),
        solana_watcher: SolanaWatcher::new(&cfg),
        mode_str: "Test".to_string(),
        block_scanner: Arc::new(BlockScanner::new(
            Arc::new(crate::tru_p2p::client::TruP2PNode::new_with_data_dir(vec![], None)),
            Arc::new(crate::swap::Orderbook::new()),
        )),
    };
    let cancel_empty = crate::relay::protocol::SignedCancelPayload {
        order_id: "   0x   ".to_string(),
        maker_base_address: String::new(),
        maker_solana_address: None,
        chain: "solana".to_string(),
        signature_base: String::new(),
        signature_solana: None,
        maker_tru_address: None,
        signature_tru: None,
    };
    let res = crate::relay::server::cancel::handle_cancel_order(&ctx, cancel_empty).await.map_err(|e| *e);
    assert!(res.is_err());
    if let Err(RelayBroadcastEvent::Error { code, .. }) = res {
        assert_eq!(code, "INVALID_ORDER_ID");
    } else {
        panic!("Expected INVALID_ORDER_ID error");
    }
}

