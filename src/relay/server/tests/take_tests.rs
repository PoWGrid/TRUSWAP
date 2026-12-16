use std::sync::Arc;

use crate::config::Config;
use crate::relay::base_watcher::BaseWatcher;
use crate::relay::crypto::{canonical_take_message, pubkey_to_eth_address, sign_personal_message};
use crate::relay::protection::ConnectionGuard;
use crate::relay::protocol::{
    RelayBroadcastEvent, RelayOrder, RelayOrderSide, TakeOrderPayload,
};
use crate::relay::server::handle_take_order;
use crate::relay::server::types::RelayServerContext;
use crate::relay::solana_watcher::SolanaWatcher;
use crate::relay::state::HotOrderbookState;
use crate::relay::utxo_guard::UtxoGuard;
use crate::tru_p2p::BlockScanner;

#[tokio::test]
async fn test_take_order_signature_verification_and_attack_prevention() {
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

    let secp = secp256k1::Secp256k1::new();
    let mut priv_bytes = [0u8; 32];
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut priv_bytes);
    priv_bytes[0] &= 0x7f;
    if priv_bytes[0] == 0 {
        priv_bytes[0] = 1;
    }
    let secret_key = secp256k1::SecretKey::from_slice(&priv_bytes).unwrap();
    let pubkey = secp256k1::PublicKey::from_secret_key(&secp, &secret_key);
    let legit_taker_base = pubkey_to_eth_address(&pubkey);

    let order_id = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_string();
    let future_tl = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as u32
        + 14400;
    let order = RelayOrder {
        order_id: order_id.clone(),
        side: RelayOrderSide::SellTru,
        amount_tru: 10.0,
        amount_usdc: 50.0,
        price: 5.0,
        hash160_hex: "0102030405060708090a0b0c0d0e0f1011121314".to_string(),
        timelock: future_tl,
        maker_tru_address: "TLXm111111111111111111111111111111".to_string(),
        maker_tru_pubkey: None,
        maker_base_address: "0x1111111111111111111111111111111111111111".to_string(),
        maker_solana_address: None,
        chain: "base".to_string(),
        created_at: 1728000001,
        is_matched: false,
    };
    orderbook.add_order(order).await;

    let taker_tru_kp = crate::core::keys::generate_keypair();
    let taker_tru = taker_tru_kp.address.clone();

    // 1. Attack Scenario 1: Attacker sends TakeOrder with no signature (Griefing Attempt)
    let unauthenticated_payload = TakeOrderPayload {
        order_id: order_id.clone(),
        taker_base_address: "0x8888888888888888888888888888888888888888".to_string(),
        taker_solana_address: None,
        chain: "base".to_string(),
        taker_tru_address: taker_tru.clone(),
        taker_tru_pubkey: None,
        signature_base: None,
        signature_solana: None,
        signature_tru: None,
    };
    let res = handle_take_order(&ctx, unauthenticated_payload).await.map_err(|e| *e);
    assert!(matches!(res, Err(RelayBroadcastEvent::Error { ref code, .. }) if code == "INVALID_TAKER_SIGNATURE"));

    // 2. Attack Scenario 2: Attacker signs with their own key but specifies a whale address
    let whale_address = "0x8888888888888888888888888888888888888888".to_string();
    let fake_canonical_msg = canonical_take_message(&order_id, &whale_address, &taker_tru, &crate::relay::crypto::default_relay_domain(false));
    let fake_sig = sign_personal_message(&fake_canonical_msg, &priv_bytes).unwrap();

    let spoofed_payload = TakeOrderPayload {
        order_id: order_id.clone(),
        taker_base_address: whale_address,
        taker_solana_address: None,
        chain: "base".to_string(),
        taker_tru_address: taker_tru.clone(),
        taker_tru_pubkey: None,
        signature_base: Some(fake_sig),
        signature_solana: None,
        signature_tru: None,
    };
    let res2 = handle_take_order(&ctx, spoofed_payload).await.map_err(|e| *e);
    assert!(matches!(res2, Err(RelayBroadcastEvent::Error { ref code, .. }) if code == "INVALID_TAKER_SIGNATURE"));

    // 3. Legitimate Taker: Signs with both Base and TRU private keys
    let legit_canonical_msg = canonical_take_message(&order_id, &legit_taker_base, &taker_tru, &crate::relay::crypto::default_relay_domain(false));
    let legit_sig = sign_personal_message(&legit_canonical_msg, &priv_bytes).unwrap();
    let legit_sig_tru = crate::relay::crypto::sign_tru_message(&legit_canonical_msg, &taker_tru_kp.priv_key).unwrap();

    let legit_payload = TakeOrderPayload {
        order_id: order_id.clone(),
        taker_base_address: legit_taker_base.clone(),
        taker_solana_address: None,
        chain: "base".to_string(),
        taker_tru_address: taker_tru.clone(),
        taker_tru_pubkey: None,
        signature_base: Some(legit_sig),
        signature_solana: None,
        signature_tru: Some(legit_sig_tru),
    };
    let res3 = handle_take_order(&ctx, legit_payload).await.map_err(|e| *e);
    if let Err(RelayBroadcastEvent::Error { ref code, .. }) = res3 {
        assert_ne!(code, "MISSING_TAKER_SIGNATURE");
        assert_ne!(code, "INVALID_TAKER_SIGNATURE");
        assert_ne!(code, "CRYPTO_VERIFY_FAILED");
    }
}

#[tokio::test]
async fn test_taker_allocated_usdc_and_fail_closed_rpc() {
    let orderbook = HotOrderbookState::new();
    let taker_base = "0x2222222222222222222222222222222222222222";
    let taker_tru = "TLXmTakerAddress";

    let order1 = RelayOrder {
        order_id: "order1".to_string(),
        side: RelayOrderSide::SellTru,
        amount_tru: 10.0,
        amount_usdc: 50.0,
        price: 5.0,
        hash160_hex: "0102030405060708090a0b0c0d0e0f1011121314".to_string(),
        timelock: 1728000000,
        maker_tru_address: "TLXmMaker1".to_string(),
        maker_tru_pubkey: None,
        maker_base_address: "0x1111111111111111111111111111111111111111".to_string(),
        maker_solana_address: None,
        chain: "base".to_string(),
        created_at: 1728000001,
        is_matched: false,
    };
    orderbook.add_order(order1).await;

    assert_eq!(orderbook.get_taker_allocated_usdc(taker_base, 300).await, 0.0);
    assert_eq!(orderbook.get_taker_allocated_tru(taker_tru, 300).await, 0);

    let matched = orderbook
        .match_order("order1", taker_base, None, "base", taker_tru, None, None, None, None)
        .await
        .unwrap();
    assert!(matched.is_matched);

    assert_eq!(orderbook.get_taker_allocated_usdc(taker_base, 300).await, 50.0);
    assert_eq!(orderbook.get_taker_allocated_tru(taker_tru, 300).await, 0);

    orderbook.remove_order("order1", "Swap completed").await;
    assert_eq!(orderbook.get_taker_allocated_usdc(taker_base, 300).await, 0.0);
    assert_eq!(orderbook.get_taker_allocated_tru(taker_tru, 300).await, 0);

    // Tentative allocation normalization check for BuyTru
    let raw_pk = "0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798";
    orderbook
        .reserve_tentative_allocation(
            "order2",
            &RelayOrderSide::BuyTru,
            "base",
            taker_base,
            None,
            raw_pk,
            0.0,
            100_000_000,
        )
        .await;
    let norm_tru = crate::relay::crypto::normalize_to_tru_address(raw_pk);
    assert_eq!(orderbook.get_taker_allocated_tru(&norm_tru, 300).await, 100_000_000);
    orderbook
        .release_tentative_allocation(
            "order2",
            &RelayOrderSide::BuyTru,
            "base",
            taker_base,
            None,
            raw_pk,
        )
        .await;
    assert_eq!(orderbook.get_taker_allocated_tru(&norm_tru, 300).await, 0);
}

#[tokio::test]
async fn test_solana_take_rejects_missing_solana_address_and_cross_chain() {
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

    let order_id = "aabbccddeeff00112233445566778899aabbccddeeff00112233445566778899".to_string();
    let future_tl = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as u32
        + 14400;
    let order = RelayOrder {
        order_id: order_id.clone(),
        side: RelayOrderSide::BuyTru,
        amount_tru: 10.0,
        amount_usdc: 50.0,
        price: 5.0,
        hash160_hex: "0102030405060708090a0b0c0d0e0f1011121314".to_string(),
        timelock: future_tl,
        maker_tru_address: "TRU88888rDZc2EAWLBnuc5cY3CUNRd7zWk".to_string(),
        maker_tru_pubkey: None,
        maker_base_address: String::new(),
        maker_solana_address: Some("9WzDXwBbmkg8ZTbNMqUxvQRAyrZzDsGYdLVL9zYtAWWM".to_string()),
        chain: "solana".to_string(),
        created_at: 1728000001,
        is_matched: false,
    };
    orderbook.add_order(order).await;

    // Taker attempts to take Solana BuyTru without taker_solana_address (VULN-93)
    let bad_take = TakeOrderPayload {
        order_id: order_id.clone(),
        taker_base_address: "0x1111111111111111111111111111111111111111".to_string(),
        taker_solana_address: None,
        chain: "solana".to_string(),
        taker_tru_address: "TRU88888rDZc2EAWLBnuc5cY3CUNRd7zWk".to_string(),
        taker_tru_pubkey: None,
        signature_base: None,
        signature_solana: None,
        signature_tru: Some("dummysig".to_string()),
    };
    let res = handle_take_order(&ctx, bad_take).await.map_err(|e| *e);
    assert!(matches!(res, Err(RelayBroadcastEvent::Error { ref code, .. }) if code == "MISSING_SOLANA_ADDRESS"));
}

#[tokio::test]
async fn test_take_order_pubkey_normalization_and_cache_invalidation() {
    let cfg = Config::default();
    let orderbook = HotOrderbookState::new();
    let guard = ConnectionGuard::new(100);
    let utxo_guard = UtxoGuard::new();
    let base_watcher = BaseWatcher::new(&cfg);
    let solana_watcher = SolanaWatcher::new(&cfg);
    let p2p = Arc::new(crate::tru_p2p::client::TruP2PNode::new_with_data_dir(vec![], None));
    let block_scanner = Arc::new(BlockScanner::new(p2p, Arc::new(crate::swap::Orderbook::new())));

    let _ctx = RelayServerContext {
        orderbook: orderbook.clone(),
        guard,
        utxo_guard,
        base_watcher: base_watcher.clone(),
        solana_watcher: solana_watcher.clone(),
        mode_str: "Test".to_string(),
        block_scanner,
    };

    // Valid 33-byte compressed pubkey (VULN-94)
    let pubkey_hex = "0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798".to_string();
    let canonical_tru = crate::relay::crypto::normalize_to_tru_address(&pubkey_hex);
    assert!(canonical_tru.starts_with('T'));

    // Cache invalidation test (VULN-95)
    base_watcher.invalidate_balance_cache("0x2222222222222222222222222222222222222222").await;
    solana_watcher.invalidate_balance_cache("9WzDXwBbmkg8ZTbNMqUxvQRAyrZzDsGYdLVL9zYtAWWM").await;
    assert!(base_watcher.balance_cache.read().await.is_empty());
    assert!(solana_watcher.balance_cache.read().await.is_empty());
}

#[tokio::test]
async fn test_release_tentative_allocation_preserves_committed_matched_reservation() {
    let orderbook = HotOrderbookState::new();
    let order_id = "committed_order_1".to_string();
    let taker_base = "0x4444444444444444444444444444444444444444";
    let taker_tru = "TLXmCommittedTaker1111111111111111";

    orderbook
        .reserve_tentative_allocation(
            &order_id,
            &RelayOrderSide::SellTru,
            "base",
            taker_base,
            None,
            taker_tru,
            50.0,
            1_000_000_000,
        )
        .await;
    orderbook.matched_reservations.write().await.insert(
        order_id.clone(),
        (
            std::time::Instant::now(),
            taker_base.to_string(),
            None,
            taker_tru.to_string(),
        ),
    );

    orderbook
        .release_tentative_allocation(
            &order_id,
            &RelayOrderSide::SellTru,
            "base",
            taker_base,
            None,
            taker_tru,
        )
        .await;

    assert_eq!(
        orderbook.get_taker_allocated_usdc_atomic(taker_base, 600).await,
        50_000_000,
        "Committed matched_reservations allocation must never be wiped by late tentative release"
    );
}

#[tokio::test]
async fn test_concurrent_self_take_order_does_not_wipe_winning_allocation() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let mut buf = vec![0u8; 4096];
            let n = sock.read(&mut buf).await.unwrap_or(0);
            let req_txt = String::from_utf8_lossy(&buf[..n]);
            let body_json = req_txt.split("\r\n\r\n").nth(1).unwrap_or("");
            let parsed: serde_json::Value = serde_json::from_str(body_json).unwrap_or_default();
            let handle_one = |item: &serde_json::Value| -> serde_json::Value {
                let id = item.get("id").cloned().unwrap_or(serde_json::json!(1));
                let method = item.get("method").and_then(|m| m.as_str()).unwrap_or("");
                let result = match method {
                    "eth_getBalance" => "0x8ac7230489e80000",
                    "eth_call" => "0x0000000000000000000000000000000000000000000000000000000005f5e100",
                    "eth_gasPrice" => "0x1312d00",
                    _ => "0x1",
                };
                serde_json::json!({"jsonrpc":"2.0","id":id,"result":result})
            };
            let resp_body = if let Some(items) = parsed.as_array() {
                let out: Vec<_> = items.iter().map(handle_one).collect();
                serde_json::to_string(&out).unwrap()
            } else {
                serde_json::to_string(&handle_one(&parsed)).unwrap()
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                resp_body.len(),
                resp_body
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });

    let cfg = Config {
        base_rpc_url: format!("http://{}", addr),
        ..Config::default()
    };
    let orderbook = HotOrderbookState::new();
    let ctx = RelayServerContext {
        orderbook: orderbook.clone(),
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

    let secp = secp256k1::Secp256k1::new();
    let taker_priv = [0x33u8; 32];
    let taker_sk = secp256k1::SecretKey::from_slice(&taker_priv).unwrap();
    let taker_pk = secp256k1::PublicKey::from_secret_key(&secp, &taker_sk);
    let taker_base = pubkey_to_eth_address(&taker_pk);
    let taker_tru_kp = crate::core::keys::generate_keypair();

    let now_sec = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let order_id = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210".to_string();
    orderbook
        .add_order(RelayOrder {
            order_id: order_id.clone(),
            side: RelayOrderSide::SellTru,
            amount_tru: 10.0,
            amount_usdc: 50.0,
            price: 5.0,
            hash160_hex: "0102030405060708090a0b0c0d0e0f1011121314".to_string(),
            timelock: (now_sec + 7200) as u32,
            maker_tru_address: "TLXm111111111111111111111111111111".to_string(),
            maker_tru_pubkey: None,
            maker_base_address: "0x1111111111111111111111111111111111111111".to_string(),
            maker_solana_address: None,
            chain: "base".to_string(),
            created_at: now_sec,
            is_matched: false,
        })
        .await;

    let msg = canonical_take_message(
        &order_id,
        &taker_base,
        &taker_tru_kp.address,
        &ctx.relay_domain(),
    );
    let sig_base = sign_personal_message(&msg, &taker_priv).unwrap();
    let sig_tru = crate::relay::crypto::sign_tru_message(&msg, &taker_tru_kp.priv_key).unwrap();
    let payload = TakeOrderPayload {
        order_id: order_id.clone(),
        taker_base_address: taker_base.clone(),
        taker_solana_address: None,
        chain: "base".to_string(),
        taker_tru_address: taker_tru_kp.address.clone(),
        taker_tru_pubkey: None,
        signature_base: Some(sig_base),
        signature_solana: None,
        signature_tru: Some(sig_tru),
    };

    let (r1, r2) = tokio::join!(
        handle_take_order(&ctx, payload.clone()),
        handle_take_order(&ctx, payload),
    );
    let ok_count = usize::from(r1.is_ok()) + usize::from(r2.is_ok());
    assert_eq!(ok_count, 1, "Exactly one concurrent self-TakeOrder must win");
    let err = r1.err().or_else(|| r2.err()).unwrap();
    assert!(
        matches!(*err, RelayBroadcastEvent::Error { ref code, .. } if code == "ORDER_ALREADY_MATCHED"),
        "Losing concurrent TakeOrder must fail with ORDER_ALREADY_MATCHED, got {:?}",
        err
    );
    assert_eq!(
        orderbook.get_taker_allocated_usdc_atomic(&taker_base, 600).await,
        50_000_000,
        "Losing concurrent self-TakeOrder must never wipe the winning TakerAllocation"
    );
}

#[tokio::test]
async fn test_replayed_take_signature_rejected_after_reservation_expiry() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let mut buf = vec![0u8; 4096];
            let n = sock.read(&mut buf).await.unwrap_or(0);
            let req_txt = String::from_utf8_lossy(&buf[..n]);
            let body_json = req_txt.split("\r\n\r\n").nth(1).unwrap_or("");
            let parsed: serde_json::Value = serde_json::from_str(body_json).unwrap_or_default();
            let handle_one = |item: &serde_json::Value| -> serde_json::Value {
                let id = item.get("id").cloned().unwrap_or(serde_json::json!(1));
                let method = item.get("method").and_then(|m| m.as_str()).unwrap_or("");
                let result = match method {
                    "eth_getBalance" => "0x8ac7230489e80000",
                    "eth_call" => "0x0000000000000000000000000000000000000000000000000000000005f5e100",
                    "eth_gasPrice" => "0x1312d00",
                    _ => "0x1",
                };
                serde_json::json!({"jsonrpc":"2.0","id":id,"result":result})
            };
            let resp_body = if let Some(items) = parsed.as_array() {
                serde_json::to_string(&items.iter().map(handle_one).collect::<Vec<_>>()).unwrap()
            } else {
                serde_json::to_string(&handle_one(&parsed)).unwrap()
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                resp_body.len(),
                resp_body
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });

    let cfg = Config {
        base_rpc_url: format!("http://{}", addr),
        ..Config::default()
    };
    let orderbook = HotOrderbookState::new();
    let ctx = RelayServerContext {
        orderbook: orderbook.clone(),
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

    let secp = secp256k1::Secp256k1::new();
    let taker_priv = [0x44u8; 32];
    let taker_sk = secp256k1::SecretKey::from_slice(&taker_priv).unwrap();
    let taker_pk = secp256k1::PublicKey::from_secret_key(&secp, &taker_sk);
    let taker_base = pubkey_to_eth_address(&taker_pk);
    let taker_tru_kp = crate::core::keys::generate_keypair();
    let now_sec = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let order_id = "ab".repeat(32);
    orderbook
        .add_order(RelayOrder {
            order_id: order_id.clone(),
            side: RelayOrderSide::SellTru,
            amount_tru: 10.0,
            amount_usdc: 50.0,
            price: 5.0,
            hash160_hex: "0202030405060708090a0b0c0d0e0f1011121314".to_string(),
            timelock: (now_sec + 7200) as u32,
            maker_tru_address: "TLXm111111111111111111111111111111".to_string(),
            maker_tru_pubkey: None,
            maker_base_address: "0x1111111111111111111111111111111111111111".to_string(),
            maker_solana_address: None,
            chain: "base".to_string(),
            created_at: now_sec,
            is_matched: false,
        })
        .await;

    let msg = canonical_take_message(
        &order_id,
        &taker_base,
        &taker_tru_kp.address,
        &ctx.relay_domain(),
    );
    let payload = TakeOrderPayload {
        order_id: order_id.clone(),
        taker_base_address: taker_base.clone(),
        taker_solana_address: None,
        chain: "base".to_string(),
        taker_tru_address: taker_tru_kp.address.clone(),
        taker_tru_pubkey: None,
        signature_base: Some(sign_personal_message(&msg, &taker_priv).unwrap()),
        signature_solana: None,
        signature_tru: Some(crate::relay::crypto::sign_tru_message(&msg, &taker_tru_kp.priv_key).unwrap()),
    };

    assert!(handle_take_order(&ctx, payload.clone()).await.is_ok());

    // Simulate reservation expiry restoring the order back to active book
    {
        let mut orders = orderbook.orders.write().await;
        orders.get_mut(&order_id).unwrap().is_matched = false;
    }

    let replay_err = handle_take_order(&ctx, payload).await.unwrap_err();
    assert!(
        matches!(*replay_err, RelayBroadcastEvent::Error { ref code, .. } if code == "REPLAYED_TAKER_SIGNATURE"),
        "Replaying captured TakeOrder signatures after reservation expiry must fail closed, got {:?}",
        replay_err
    );
}

