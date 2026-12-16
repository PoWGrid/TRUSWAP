use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::config::Config;
use crate::relay::base_watcher::BaseWatcher;
use crate::relay::crypto::{
    canonical_cancel_message, sign_personal_message, sign_solana_message, sign_tru_message,
};
use crate::relay::protection::ConnectionGuard;
use crate::relay::protocol::{
    RelayBroadcastEvent, RelayOrder, RelayOrderSide, SignedCancelPayload, SignedOrderPayload,
};
use crate::relay::server::types::RelayServerContext;
use crate::relay::server::{handle_cancel_order, handle_submit_order};
use crate::relay::solana_watcher::SolanaWatcher;
use crate::relay::state::session::MAX_SESSION_MAKERS;
use crate::relay::state::HotOrderbookState;
use crate::relay::utxo_guard::UtxoGuard;
use crate::tru_p2p::BlockScanner;

fn create_test_server_context() -> RelayServerContext {
    let cfg = Config::default();
    let orderbook = HotOrderbookState::new();
    let guard = ConnectionGuard::new(100);
    let utxo_guard = UtxoGuard::new();
    let base_watcher = BaseWatcher::new(&cfg);
    let solana_watcher = SolanaWatcher::new(&cfg);
    let p2p = Arc::new(crate::tru_p2p::client::TruP2PNode::new_with_data_dir(vec![], None));
    let block_scanner = Arc::new(BlockScanner::new(p2p, Arc::new(crate::swap::Orderbook::new())));

    RelayServerContext {
        orderbook,
        guard,
        utxo_guard,
        base_watcher,
        solana_watcher,
        mode_str: "Test".to_string(),
        block_scanner,
    }
}

#[tokio::test]
async fn test_unauthorized_solana_cancel_rejected_for_base_order() {
    let ctx = create_test_server_context();
    let now_sec = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    let victim_order_id = "victim_base_order_123".to_string();
    let victim_base = "0x1111111111111111111111111111111111111111".to_string();
    let victim_tru = crate::core::keys::pkh_to_tru_address(&[33u8; 20]);

    let order = RelayOrder {
        order_id: victim_order_id.clone(),
        side: RelayOrderSide::BuyTru,
        amount_tru: 10.0,
        amount_usdc: 50.0,
        price: 5.0,
        hash160_hex: "0102030405060708090a0b0c0d0e0f1011121314".to_string(),
        timelock: (now_sec + 7200) as u32,
        maker_tru_address: victim_tru.clone(),
        maker_tru_pubkey: None,
        maker_base_address: victim_base.clone(),
        maker_solana_address: None,
        chain: "base".to_string(),
        created_at: now_sec,
        is_matched: false,
    };
    ctx.orderbook.add_order(order).await;

    let attacker_sol_priv = [99u8; 32];
    let attacker_signing_key = ed25519_dalek::SigningKey::from_bytes(&attacker_sol_priv);
    let attacker_pubkey_bytes = attacker_signing_key.verifying_key().to_bytes();
    let attacker_sol_addr = crate::core::keys::base58_encode(&attacker_pubkey_bytes);

    let canon_msg = canonical_cancel_message(&victim_order_id, &attacker_sol_addr, &crate::relay::crypto::default_relay_domain(false));
    let attacker_sig = sign_solana_message(&canon_msg, &attacker_sol_priv).unwrap();

    let attack_payload = SignedCancelPayload {
        order_id: victim_order_id.clone(),
        maker_base_address: String::new(),
        maker_solana_address: Some(attacker_sol_addr),
        chain: "solana".to_string(),
        signature_base: String::new(),
        signature_solana: Some(attacker_sig),
        maker_tru_address: None,
        signature_tru: None,
    };

    let cancel_res = handle_cancel_order(&ctx, attack_payload).await.map_err(|e| *e);
    assert!(
        matches!(cancel_res, Err(RelayBroadcastEvent::Error { ref code, .. }) if code == "UNAUTHORIZED"),
        "Attacker Solana cancellation must be rejected with UNAUTHORIZED"
    );

    let orders = ctx.orderbook.orders.read().await;
    assert!(orders.contains_key(&victim_order_id), "Victim order must remain in orderbook");
}

#[tokio::test]
async fn test_unauthorized_base_cancel_rejected_for_solana_order() {
    let ctx = create_test_server_context();
    let now_sec = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    let victim_order_id = "victim_solana_order_456".to_string();
    let victim_sol_addr = "9tTTSqZM29Vsx8zNUWod8jpVX69SLRcQJ5FbrWdteqy3".to_string();
    let victim_tru = crate::core::keys::pkh_to_tru_address(&[44u8; 20]);
    let dummy_base = "0x2222222222222222222222222222222222222222".to_string();

    let order = RelayOrder {
        order_id: victim_order_id.clone(),
        side: RelayOrderSide::BuyTru,
        amount_tru: 10.0,
        amount_usdc: 50.0,
        price: 5.0,
        hash160_hex: "0202030405060708090a0b0c0d0e0f1011121314".to_string(),
        timelock: (now_sec + 7200) as u32,
        maker_tru_address: victim_tru,
        maker_tru_pubkey: None,
        maker_base_address: dummy_base.clone(),
        maker_solana_address: Some(victim_sol_addr),
        chain: "solana".to_string(),
        created_at: now_sec,
        is_matched: false,
    };
    ctx.orderbook.add_order(order).await;

    let evm_priv = [88u8; 32];
    let canon_msg = canonical_cancel_message(&victim_order_id, &dummy_base, &crate::relay::crypto::default_relay_domain(false));
    let evm_sig = sign_personal_message(&canon_msg, &evm_priv).unwrap();

    let cancel_payload = SignedCancelPayload {
        order_id: victim_order_id.clone(),
        maker_base_address: dummy_base,
        maker_solana_address: None,
        chain: "base".to_string(),
        signature_base: evm_sig,
        signature_solana: None,
        maker_tru_address: None,
        signature_tru: None,
    };

    let cancel_res = handle_cancel_order(&ctx, cancel_payload).await.map_err(|e| *e);
    assert!(
        matches!(cancel_res, Err(RelayBroadcastEvent::Error { ref code, .. }) if code == "UNAUTHORIZED"),
        "Base EVM cancellation must be rejected for Solana orders"
    );

    let orders = ctx.orderbook.orders.read().await;
    assert!(orders.contains_key(&victim_order_id), "Victim order must remain in orderbook");
}

#[tokio::test]
async fn test_cancel_order_with_33_byte_compressed_pubkey_normalized() {
    let ctx = create_test_server_context();
    let now_sec = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    let secp = secp256k1::Secp256k1::new();
    let mut priv_bytes = [0u8; 32];
    priv_bytes[0] = 77;
    let secret_key = secp256k1::SecretKey::from_slice(&priv_bytes).unwrap();
    let pubkey = secp256k1::PublicKey::from_secret_key(&secp, &secret_key);
    let compressed_hex = hex::encode(pubkey.serialize());
    let pkh = crate::core::keys::hash160(&pubkey.serialize());
    let expected_tru_addr = crate::core::keys::pkh_to_tru_address(&pkh);

    let order_id = "order_compressed_maker_789".to_string();
    let order = RelayOrder {
        order_id: order_id.clone(),
        side: RelayOrderSide::BuyTru,
        amount_tru: 5.0,
        amount_usdc: 25.0,
        price: 5.0,
        hash160_hex: "0302030405060708090a0b0c0d0e0f1011121314".to_string(),
        timelock: (now_sec + 7200) as u32,
        maker_tru_address: compressed_hex, // Registered with 33-byte compressed pubkey hex
        maker_tru_pubkey: None,
        maker_base_address: "0x3333333333333333333333333333333333333333".to_string(),
        maker_solana_address: None,
        chain: "base".to_string(),
        created_at: now_sec,
        is_matched: false,
    };
    ctx.orderbook.add_order(order).await;

    let canon_msg = canonical_cancel_message(&order_id, &expected_tru_addr, &crate::relay::crypto::default_relay_domain(false));
    let sig_tru = sign_tru_message(&canon_msg, &priv_bytes).unwrap();

    let cancel_payload = SignedCancelPayload {
        order_id: order_id.clone(),
        maker_base_address: String::new(),
        maker_solana_address: None,
        chain: "base".to_string(),
        signature_base: String::new(),
        signature_solana: None,
        maker_tru_address: Some(expected_tru_addr),
        signature_tru: Some(sig_tru),
    };

    let cancel_res = handle_cancel_order(&ctx, cancel_payload).await.map_err(|e| *e);
    assert!(cancel_res.is_ok(), "Cancellation with normalized 33-byte pubkey must succeed");

    let orders = ctx.orderbook.orders.read().await;
    assert!(!orders.contains_key(&order_id), "Order must be cancelled and removed");
}

#[tokio::test]
async fn test_submit_solana_order_requires_maker_solana_address() {
    let ctx = create_test_server_context();
    let now_sec = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    let invalid_sol_payload = SignedOrderPayload {
        order_id: "order_sol_missing".to_string(),
        side: RelayOrderSide::BuyTru,
        amount_tru: 1.0,
        amount_usdc: 5.0,
        hash160_hex: "0102030405060708090a0b0c0d0e0f1011121314".to_string(),
        timelock: (now_sec + 7200) as u32,
        maker_tru_address: crate::core::keys::pkh_to_tru_address(&[10u8; 20]),
        maker_tru_pubkey: None,
        maker_base_address: String::new(),
        maker_solana_address: None,
        chain: "solana".to_string(),
        signature_base: String::new(),
        signature_solana: Some("dummy_sig".to_string()),
        signature_tru: None,
        created_at: None,
    };

    let res = handle_submit_order(&ctx, invalid_sol_payload).await.map_err(|e| *e);
    assert!(
        matches!(res, Err(RelayBroadcastEvent::Error { ref code, .. }) if code == "MISSING_SOLANA_ADDRESS"),
        "Solana order missing maker_solana_address must be rejected"
    );
}

#[tokio::test]
async fn test_session_maker_limits_and_validation() {
    let orderbook = HotOrderbookState::new();
    let session_id = 9999u64;

    // 1. Invalid hex Base address rejected
    orderbook.associate_session_maker(session_id, "0xinvalid_not_hex").await;
    {
        let makers = orderbook.session_makers.read().await;
        assert!(!makers.contains_key(&session_id) || makers.get(&session_id).unwrap().is_empty());
    }

    // 2. Insert more than MAX_SESSION_MAKERS Base addresses
    for i in 0..25 {
        let valid_base = format!("0x{:040x}", i + 1);
        orderbook.associate_session_maker(session_id, &valid_base).await;
    }
    {
        let makers = orderbook.session_makers.read().await;
        let count = makers.get(&session_id).map(|s| s.len()).unwrap_or(0);
        assert_eq!(count, MAX_SESSION_MAKERS, "Base makers per session must be capped at MAX_SESSION_MAKERS");
    }

    // 3. Invalid Solana address rejected
    orderbook.associate_session_maker_solana(session_id, "short_invalid").await;
    {
        let sol = orderbook.session_solana_makers.read().await;
        assert!(!sol.contains_key(&session_id) || sol.get(&session_id).unwrap().is_empty());
    }

    // 4. Insert more than MAX_SESSION_MAKERS Solana addresses
    for i in 0..25 {
        let dummy_sol_key = [i as u8; 32];
        let sol_addr = crate::core::keys::base58_encode(&dummy_sol_key);
        orderbook.associate_session_maker_solana(session_id, &sol_addr).await;
    }
    {
        let sol = orderbook.session_solana_makers.read().await;
        let count = sol.get(&session_id).map(|s| s.len()).unwrap_or(0);
        assert_eq!(count, MAX_SESSION_MAKERS, "Solana makers per session must be capped at MAX_SESSION_MAKERS");
    }
}

#[tokio::test]
async fn test_submit_order_rejects_usdc_below_min_order_limit() {
    let ctx = create_test_server_context();
    let now_sec = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as u32;
    let payload = SignedOrderPayload {
        order_id: "dust_usdc_order_001".to_string(),
        side: crate::relay::protocol::RelayOrderSide::SellTru,
        amount_tru: 1.0,
        amount_usdc: 0.009, // < MIN_ORDER_USDC (0.01)
        hash160_hex: "0102030405060708090a0b0c0d0e0f1011121314".to_string(),
        timelock: now_sec + 7200,
        maker_tru_address: crate::core::keys::pkh_to_tru_address(&[11u8; 20]),
        maker_tru_pubkey: None,
        maker_base_address: "0x1111111111111111111111111111111111111111".to_string(),
        maker_solana_address: None,
        chain: "base".to_string(),
        created_at: None,
        signature_base: "0x00".to_string(),
        signature_solana: None,
        signature_tru: None,
    };

    let res_dust = handle_submit_order(&ctx, payload.clone()).await.map_err(|e| *e);
    assert!(
        matches!(res_dust, Err(RelayBroadcastEvent::Error { ref code, .. }) if code == "DUST_AMOUNT"),
        "Sub-0.01 USDC order must be rejected as DUST_AMOUNT, got: {:?}",
        res_dust
    );

    let mut min_valid = payload;
    min_valid.amount_usdc = 0.01;
    let res_min = handle_submit_order(&ctx, min_valid).await.map_err(|e| *e);
    assert!(
        !matches!(res_min, Err(RelayBroadcastEvent::Error { ref code, .. }) if code == "DUST_AMOUNT"),
        "0.01 USDC order must pass MIN_ORDER_USDC_ATOMIC check, got: {:?}",
        res_min
    );
}
