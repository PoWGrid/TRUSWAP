use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::config::Config;
use crate::relay::base_watcher::BaseWatcher;
use crate::relay::crypto::{
    canonical_order_message, canonical_take_message, canonical_take_message_solana,
    pubkey_to_eth_address, sign_personal_message, sign_solana_message, sign_tru_message,
};
use crate::relay::protection::ConnectionGuard;
use crate::relay::protocol::{
    RelayBroadcastEvent, RelayOrder, RelayOrderSide, SignedOrderPayload, TakeOrderPayload,
};
use crate::relay::server::submit::{handle_submit_order, handle_submit_order_with_auth};
use crate::relay::server::take::handle_take_order;
use crate::relay::server::types::RelayServerContext;
use crate::relay::solana_watcher::SolanaWatcher;
use crate::relay::state::HotOrderbookState;
use crate::relay::utxo_guard::UtxoGuard;
use crate::tru_p2p::BlockScanner;

async fn spawn_mock_eth_balance_rpc() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        while let Ok((mut sock, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let body = if req.contains("eth_gasPrice") {
                    r#"{"jsonrpc":"2.0","id":9,"result":"0x3b9aca00"}"#
                } else {
                    r#"{"jsonrpc":"2.0","id":1,"result":"0x2386f26fc10000"}"#
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(), body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });
    format!("http://{}", addr)
}

fn ctx_with_rpc(base_rpc_url: Option<String>) -> RelayServerContext {
    let mut cfg = Config::default();
    if let Some(url) = base_rpc_url { cfg.base_rpc_url = url; }
    let p2p = Arc::new(crate::tru_p2p::client::TruP2PNode::new_with_data_dir(vec![], None));
    RelayServerContext {
        orderbook: HotOrderbookState::new(),
        guard: ConnectionGuard::new(100),
        utxo_guard: UtxoGuard::new(),
        base_watcher: BaseWatcher::new(&cfg),
        solana_watcher: SolanaWatcher::new(&cfg),
        mode_str: "Test".to_string(),
        block_scanner: Arc::new(BlockScanner::new(p2p, Arc::new(crate::swap::Orderbook::new()))),
    }
}

fn eth_addr(b: u8) -> ([u8; 32], String) {
    let secp = secp256k1::Secp256k1::new();
    let sk_bytes = [b; 32];
    let sk = secp256k1::SecretKey::from_slice(&sk_bytes).unwrap();
    (sk_bytes, pubkey_to_eth_address(&secp256k1::PublicKey::from_secret_key(&secp, &sk)))
}

fn sol_addr(b: u8) -> ([u8; 32], String) {
    let sk = [b; 32];
    let vk = ed25519_dalek::SigningKey::from_bytes(&sk).verifying_key();
    (sk, crate::core::keys::base58_encode(vk.as_bytes()))
}

#[allow(clippy::too_many_arguments)]
fn mk_order(
    id: &str, side: RelayOrderSide, hash: &str, tl: u32,
    tru: &str, pk: Option<String>, base: &str, sol: Option<String>,
    chain: &str, sig_b: String, sig_s: Option<String>, sig_t: Option<String>,
) -> SignedOrderPayload {
    SignedOrderPayload {
        order_id: id.into(), side, amount_tru: 5.0, amount_usdc: 25.0,
        hash160_hex: hash.into(), timelock: tl, maker_tru_address: tru.into(),
        maker_tru_pubkey: pk, maker_base_address: base.into(),
        maker_solana_address: sol, chain: chain.into(), created_at: None,
        signature_base: sig_b, signature_solana: sig_s, signature_tru: sig_t,
    }
}

#[tokio::test]
async fn test_v75_unauthenticated_submit_cannot_poison_victim_rate_limit() {
    let ctx = ctx_with_rpc(None);
    let (victim_sk, victim_base) = eth_addr(0x11);
    let victim_tru = crate::core::keys::generate_keypair();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as u32;
    ctx.base_watcher.balance_cache.write().await.insert(
        victim_base[2..].to_string(),
        (Instant::now(), 10_000_000_000_000_000u128, 500.0, 1_000_000_000_000_000u128),
    );

    let forged = mk_order(
        "forged_rl_1", RelayOrderSide::BuyTru, &"11".repeat(20), now + 3600,
        &victim_tru.address, None, &victim_base, None, "base", "00".repeat(65), None, None,
    );
    let r_forged = handle_submit_order(&ctx, forged).await.unwrap_err();
    assert!(matches!(*r_forged, RelayBroadcastEvent::Error { ref code, .. } if code == "CRYPTO_VERIFY_FAILED"));

    let dom = crate::relay::crypto::default_relay_domain(false);
    let msg = canonical_order_message("legit_rl_1", "BUY_TRU", "base", 5.0, 25.0, &"22".repeat(20), now + 3600, &victim_tru.address, &victim_base, &dom);
    let sig_b = sign_personal_message(&msg, &victim_sk).unwrap();
    let sig_t = sign_tru_message(&msg, &victim_tru.priv_key).unwrap();
    let legit = mk_order(
        "legit_rl_1", RelayOrderSide::BuyTru, &"22".repeat(20), now + 3600,
        &victim_tru.address, None, &victim_base, None, "base", sig_b, None, Some(sig_t),
    );
    let auth = handle_submit_order_with_auth(&ctx, legit).await.expect("Victim legit submit must not be RATE_LIMITED");
    assert!(auth.base && auth.tru && !auth.solana);
}

#[tokio::test]
async fn test_v75_sell_tru_rejects_base_and_solana_sig_spoofing_victim_tru() {
    let ctx = ctx_with_rpc(Some(spawn_mock_eth_balance_rpc().await));
    let victim_tru = crate::core::keys::generate_keypair();
    let (att_base_sk, att_base) = eth_addr(0x21);
    let (att_sol_sk, att_sol) = sol_addr(0x22);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as u32;
    ctx.utxo_guard.balances.write().await.insert(victim_tru.address.clone(), 10_000_000_000);
    ctx.solana_watcher.balance_cache.write().await.insert(att_sol.clone(), (Instant::now(), 10_000_000, 0.0, true));

    let msg_b = canonical_order_message("spoof_sell_b", "SELL_TRU", "base", 5.0, 25.0, &"33".repeat(20), now + 3600, &victim_tru.address, &att_base, &crate::relay::crypto::default_relay_domain(false));
    let spoof_b = mk_order(
        "spoof_sell_b", RelayOrderSide::SellTru, &"33".repeat(20), now + 3600,
        &victim_tru.address, None, &att_base, None, "base", sign_personal_message(&msg_b, &att_base_sk).unwrap(), None, None,
    );
    assert!(matches!(handle_submit_order(&ctx, spoof_b).await.map_err(|e| *e), Err(RelayBroadcastEvent::Error { ref code, .. }) if code == "CRYPTO_VERIFY_FAILED"));

    let msg_s = canonical_order_message("spoof_sell_s", "SELL_TRU", "solana", 5.0, 25.0, &"44".repeat(20), now + 3600, &victim_tru.address, &att_sol, &crate::relay::crypto::default_relay_domain(false));
    let spoof_s = mk_order(
        "spoof_sell_s", RelayOrderSide::SellTru, &"44".repeat(20), now + 3600,
        &victim_tru.address, None, "", Some(att_sol.clone()), "solana", String::new(), Some(sign_solana_message(&msg_s, &att_sol_sk).unwrap()), None,
    );
    assert!(matches!(handle_submit_order(&ctx, spoof_s).await.map_err(|e| *e), Err(RelayBroadcastEvent::Error { ref code, .. }) if code == "CRYPTO_VERIFY_FAILED"));
    assert_eq!(ctx.orderbook.get_maker_allocated_tru_atoms(&victim_tru.address).await, 0);

    // SellTru WITHOUT valid payout Base signature must be rejected (AUD-01: prevent payout address hijack)
    let msg_no_payout = canonical_order_message("auth_sell_ok", "SELL_TRU", "base", 5.0, 25.0, &"45".repeat(20), now + 3600, &victim_tru.address, &att_base, &crate::relay::crypto::default_relay_domain(false));
    let no_payout_p = mk_order(
        "auth_sell_ok", RelayOrderSide::SellTru, &"45".repeat(20), now + 3600,
        &victim_tru.address, Some(hex::encode(victim_tru.pub_key)), &att_base, None,
        "base", String::new(), None, Some(sign_tru_message(&msg_no_payout, &victim_tru.priv_key).unwrap()),
    );
    assert!(
        matches!(handle_submit_order_with_auth(&ctx, no_payout_p).await.map_err(|e| *e), Err(RelayBroadcastEvent::Error { ref code, .. }) if code == "CRYPTO_VERIFY_FAILED"),
        "SellTru without payout signature must fail CRYPTO_VERIFY_FAILED"
    );

    // Valid SellTru WITH both TRU spending signature and Base payout signature succeeds
    let (maker_base_sk, maker_base) = eth_addr(0x29);
    let msg_ok = canonical_order_message("auth_sell_ok", "SELL_TRU", "base", 5.0, 25.0, &"45".repeat(20), now + 3600, &victim_tru.address, &maker_base, &crate::relay::crypto::default_relay_domain(false));
    let ok_p = mk_order(
        "auth_sell_ok", RelayOrderSide::SellTru, &"45".repeat(20), now + 3600,
        &victim_tru.address, Some(hex::encode(victim_tru.pub_key)), &maker_base, None,
        "base", sign_personal_message(&msg_ok, &maker_base_sk).unwrap(), None, Some(sign_tru_message(&msg_ok, &victim_tru.priv_key).unwrap()),
    );
    let auth = handle_submit_order_with_auth(&ctx, ok_p).await.expect("SellTru with both TRU and Base payout sigs must succeed");
    assert!(auth.tru && auth.base && !auth.solana);

    // SellTru on Solana without payout Solana signature must also be rejected
    let no_sol_payout_p = mk_order(
        "auth_sell_sol_fail", RelayOrderSide::SellTru, &"46".repeat(20), now + 3600,
        &victim_tru.address, Some(hex::encode(victim_tru.pub_key)), "", Some(att_sol.clone()),
        "solana", String::new(), None, Some(sign_tru_message(&canonical_order_message("auth_sell_sol_fail", "SELL_TRU", "solana", 5.0, 25.0, &"46".repeat(20), now + 3600, &victim_tru.address, &att_sol, &crate::relay::crypto::default_relay_domain(false)), &victim_tru.priv_key).unwrap()),
    );
    assert!(matches!(handle_submit_order_with_auth(&ctx, no_sol_payout_p).await.map_err(|e| *e), Err(RelayBroadcastEvent::Error { ref code, .. }) if code == "CRYPTO_VERIFY_FAILED"));
}

#[tokio::test]
async fn test_v75_buy_tru_rejects_tru_sig_spoofing_victim_base_and_solana() {
    let ctx = ctx_with_rpc(None);
    let att_tru = crate::core::keys::generate_keypair();
    let (_, victim_base) = eth_addr(0x31);
    let (_, victim_sol) = sol_addr(0x32);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as u32;
    ctx.base_watcher.balance_cache.write().await.insert(
        victim_base[2..].to_string(),
        (Instant::now(), 10_000_000_000_000_000u128, 500.0, 1_000_000_000_000_000u128),
    );
    ctx.solana_watcher.balance_cache.write().await.insert(victim_sol.clone(), (Instant::now(), 10_000_000, 500.0, true));

    let msg_b = canonical_order_message("spoof_buy_b", "BUY_TRU", "base", 5.0, 25.0, &"55".repeat(20), now + 3600, &att_tru.address, &victim_base, &crate::relay::crypto::default_relay_domain(false));
    let spoof_b = mk_order(
        "spoof_buy_b", RelayOrderSide::BuyTru, &"55".repeat(20), now + 3600,
        &att_tru.address, None, &victim_base, None, "base", String::new(), None, Some(sign_tru_message(&msg_b, &att_tru.priv_key).unwrap()),
    );
    assert!(matches!(handle_submit_order(&ctx, spoof_b).await.map_err(|e| *e), Err(RelayBroadcastEvent::Error { ref code, .. }) if code == "CRYPTO_VERIFY_FAILED"));
    assert_eq!(ctx.orderbook.get_maker_allocated_base_usdc_atomic(&victim_base).await, 0);

    let msg_s = canonical_order_message("spoof_buy_s", "BUY_TRU", "solana", 5.0, 25.0, &"66".repeat(20), now + 3600, &att_tru.address, &victim_sol, &crate::relay::crypto::default_relay_domain(false));
    let spoof_s = mk_order(
        "spoof_buy_s", RelayOrderSide::BuyTru, &"66".repeat(20), now + 3600,
        &att_tru.address, None, "", Some(victim_sol.clone()), "solana", String::new(), None, Some(sign_tru_message(&msg_s, &att_tru.priv_key).unwrap()),
    );
    assert!(matches!(handle_submit_order(&ctx, spoof_s).await.map_err(|e| *e), Err(RelayBroadcastEvent::Error { ref code, .. }) if code == "CRYPTO_VERIFY_FAILED"));
    assert_eq!(ctx.orderbook.get_maker_allocated_solana_usdc_atomic(&victim_sol).await, 0);
}

#[tokio::test]
async fn test_v75_buy_tru_take_cannot_ban_victim_base_or_solana_in_penalties() {
    let ctx = ctx_with_rpc(Some(spawn_mock_eth_balance_rpc().await));
    let att_tru = crate::core::keys::generate_keypair();
    let (_, maker_base) = eth_addr(0x41);
    let (_, victim_base) = eth_addr(0x42);
    let (_, maker_sol) = sol_addr(0x43);
    let (_, victim_sol) = sol_addr(0x44);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();

    ctx.utxo_guard.balances.write().await.insert(att_tru.address.clone(), 5_000_000_000);
    ctx.solana_watcher.balance_cache.write().await.insert(victim_sol.clone(), (Instant::now(), 10_000_000, 0.0, true));
    for (oid, h, mbase, msol, ch) in [
        ("buy_base_victim_pen", "77".repeat(20), maker_base.as_str(), None, "base"),
        ("buy_sol_victim_pen", "88".repeat(20), "", Some(maker_sol), "solana"),
    ] {
        ctx.orderbook.add_order(RelayOrder {
            order_id: oid.into(), side: RelayOrderSide::BuyTru, amount_tru: 2.0, amount_usdc: 10.0,
            price: 5.0, hash160_hex: h, timelock: (now + 3600) as u32,
            maker_tru_address: format!("TLXmMaker{}", oid), maker_tru_pubkey: None,
            maker_base_address: mbase.into(), maker_solana_address: msol, chain: ch.into(),
            created_at: now, is_matched: false,
        }).await;
    }

    let msg_b = canonical_take_message("buy_base_victim_pen", &victim_base, &att_tru.address, &crate::relay::crypto::default_relay_domain(false));
    let bad_optional = TakeOrderPayload {
        order_id: "buy_base_victim_pen".into(), taker_base_address: victim_base.clone(),
        taker_solana_address: None, chain: "base".into(), taker_tru_address: att_tru.address.clone(),
        taker_tru_pubkey: None, signature_base: Some("bad_forged_sig".into()),
        signature_solana: None, signature_tru: Some(sign_tru_message(&msg_b, &att_tru.priv_key).unwrap()),
    };
    assert!(matches!(handle_take_order(&ctx, bad_optional).await.map_err(|e| *e), Err(RelayBroadcastEvent::Error { ref code, .. }) if code == "INVALID_TAKER_SIGNATURE"));

    // Security [H-9]: BuyTru MUST require counter-chain payout signature, blocking victim address spoofing upfront.
    let take_b_missing_payout = TakeOrderPayload {
        order_id: "buy_base_victim_pen".into(), taker_base_address: victim_base.clone(),
        taker_solana_address: None, chain: "base".into(), taker_tru_address: att_tru.address.clone(),
        taker_tru_pubkey: None, signature_base: None, signature_solana: None,
        signature_tru: Some(sign_tru_message(&msg_b, &att_tru.priv_key).unwrap()),
    };
    assert!(matches!(
        handle_take_order(&ctx, take_b_missing_payout).await.map_err(|e| *e),
        Err(RelayBroadcastEvent::Error { ref code, .. }) if code == "INVALID_TAKER_SIGNATURE"
    ));

    let msg_s = canonical_take_message_solana("buy_sol_victim_pen", &victim_sol, &att_tru.address, &crate::relay::crypto::default_relay_domain(false));
    let take_s_missing_payout = TakeOrderPayload {
        order_id: "buy_sol_victim_pen".into(), taker_base_address: String::new(),
        taker_solana_address: Some(victim_sol.clone()), chain: "solana".into(),
        taker_tru_address: att_tru.address.clone(), taker_tru_pubkey: None,
        signature_base: None, signature_solana: None,
        signature_tru: Some(sign_tru_message(&msg_s, &att_tru.priv_key).unwrap()),
    };
    assert!(matches!(
        handle_take_order(&ctx, take_s_missing_payout).await.map_err(|e| *e),
        Err(RelayBroadcastEvent::Error { ref code, .. }) if code == "INVALID_TAKER_SIGNATURE"
    ));

    // When taker uses their own signed payout address and later abandons reservation, victim stays untouched.
    let (att_base_sk, att_base) = eth_addr(0x49);
    let (att_sol_sk, att_sol) = sol_addr(0x4a);
    ctx.base_watcher.balance_cache.write().await.insert(
        att_base[2..].to_string(),
        (Instant::now(), 10_000_000_000_000_000u128, 0.0, 1_000_000_000_000_000u128),
    );
    ctx.solana_watcher.balance_cache.write().await.insert(att_sol.clone(), (Instant::now(), 10_000_000, 0.0, true));
    let dom = crate::relay::crypto::default_relay_domain(false);
    let msg_b_ok = canonical_take_message("buy_base_victim_pen", &att_base, &att_tru.address, &dom);
    let take_b_ok = TakeOrderPayload {
        order_id: "buy_base_victim_pen".into(), taker_base_address: att_base.clone(),
        taker_solana_address: None, chain: "base".into(), taker_tru_address: att_tru.address.clone(),
        taker_tru_pubkey: None,
        signature_base: Some(sign_personal_message(&msg_b_ok, &att_base_sk).unwrap()),
        signature_solana: None,
        signature_tru: Some(sign_tru_message(&msg_b_ok, &att_tru.priv_key).unwrap()),
    };
    assert!(handle_take_order(&ctx, take_b_ok).await.is_ok());

    let msg_s_ok = canonical_take_message_solana("buy_sol_victim_pen", &att_sol, &att_tru.address, &dom);
    let take_s_ok = TakeOrderPayload {
        order_id: "buy_sol_victim_pen".into(), taker_base_address: String::new(),
        taker_solana_address: Some(att_sol.clone()), chain: "solana".into(),
        taker_tru_address: att_tru.address.clone(), taker_tru_pubkey: None,
        signature_base: None,
        signature_solana: Some(sign_solana_message(&msg_s_ok, &att_sol_sk).unwrap()),
        signature_tru: Some(sign_tru_message(&msg_s_ok, &att_tru.priv_key).unwrap()),
    };
    assert!(handle_take_order(&ctx, take_s_ok).await.is_ok());

    ctx.orderbook.reap_expired_reservations(Duration::from_millis(0), Duration::from_secs(3600)).await;
    assert!(ctx.orderbook.is_taker_penalized("", None, &att_tru.address).await.is_some());
    assert!(ctx.orderbook.is_taker_penalized(&victim_base, None, "TLXmOther111111111111111111111").await.is_none());
    assert!(ctx.orderbook.is_taker_penalized("", Some(&victim_sol), "TLXmOther222222222222222222222").await.is_none());
}

#[tokio::test]
async fn test_v75_unauthenticated_take_ws_cannot_poison_victim_rate_limit() {
    use crate::relay::server::take::handle_take_order_ws;
    use std::net::{IpAddr, Ipv4Addr};

    let ctx = ctx_with_rpc(None);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as u32;
    let (_maker_sk, maker_base) = eth_addr(0x61);
    let maker_tru = crate::core::keys::generate_keypair();
    let (victim_sk, victim_base) = eth_addr(0x62);
    let victim_tru = crate::core::keys::generate_keypair();

    ctx.base_watcher.balance_cache.write().await.insert(
        victim_base[2..].to_string(),
        (Instant::now(), 10_000_000_000_000_000u128, 100.0, 1_000_000_000_000_000u128),
    );
    ctx.orderbook
        .add_order(RelayOrder {
            order_id: "ord_take_rl".into(),
            side: RelayOrderSide::SellTru,
            amount_tru: 5.0,
            amount_usdc: 25.0,
            price: 5.0,
            hash160_hex: "61".repeat(20),
            timelock: now + 3600,
            maker_tru_address: maker_tru.address.clone(),
            maker_tru_pubkey: None,
            maker_base_address: maker_base,
            maker_solana_address: None,
            chain: "base".into(),
            created_at: now as u64,
            is_matched: false,
        })
        .await;

    // Attacker spams forged TakeOrder targeting victim wallet over WS path.
    let forged = TakeOrderPayload {
        order_id: "ord_take_rl".into(),
        taker_base_address: victim_base.clone(),
        taker_solana_address: None,
        chain: "base".into(),
        taker_tru_address: victim_tru.address.clone(),
        taker_tru_pubkey: None,
        signature_base: Some("00".repeat(65)),
        signature_solana: None,
        signature_tru: None,
    };
    let attacker_ip = Some(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 9)));
    let err = *handle_take_order_ws(&ctx, forged, attacker_ip).await.unwrap_err();
    assert!(matches!(err, RelayBroadcastEvent::Error { ref code, .. } if code == "INVALID_TAKER_SIGNATURE"));

    // Victim's genuine signed TakeOrder immediately afterwards MUST succeed (not RATE_LIMIT_EXCEEDED).
    let dom = ctx.relay_domain();
    let msg = canonical_take_message("ord_take_rl", &victim_base, &victim_tru.address, &dom);
    let legit = TakeOrderPayload {
        order_id: "ord_take_rl".into(),
        taker_base_address: victim_base,
        taker_solana_address: None,
        chain: "base".into(),
        taker_tru_address: victim_tru.address.clone(),
        taker_tru_pubkey: None,
        signature_base: Some(sign_personal_message(&msg, &victim_sk).unwrap()),
        signature_solana: None,
        signature_tru: Some(sign_tru_message(&msg, &victim_tru.priv_key).unwrap()),
    };
    assert!(handle_take_order_ws(&ctx, legit, Some(IpAddr::V4(Ipv4Addr::LOCALHOST))).await.is_ok());
}

#[tokio::test]
async fn test_v75_try_cancel_order_rejects_matched_and_remove_cleans_ip() {
    use std::net::{IpAddr, Ipv4Addr};

    let ctx = ctx_with_rpc(None);
    ctx.orderbook
        .add_order(RelayOrder {
            order_id: "ord_cancel_race".into(),
            side: RelayOrderSide::BuyTru,
            amount_tru: 5.0,
            amount_usdc: 25.0,
            price: 5.0,
            hash160_hex: "77".repeat(20),
            timelock: 1_900_000_000,
            maker_tru_address: "TMakerCancel".into(),
            maker_tru_pubkey: None,
            maker_base_address: "0x1111111111111111111111111111111111111111".into(),
            maker_solana_address: None,
            chain: "base".into(),
            created_at: 1_700_000_000,
            is_matched: false,
        })
        .await;
    ctx.orderbook
        .match_order(
            "ord_cancel_race",
            "0x2222222222222222222222222222222222222222",
            None,
            "base",
            "TTakerCancel",
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap();
    ctx.orderbook
        .record_reservation_ip("ord_cancel_race", Some(IpAddr::V4(Ipv4Addr::new(198, 51, 100, 12))))
        .await;

    let err = ctx
        .orderbook
        .try_cancel_order("ord_cancel_race", "Cancelled by maker")
        .await
        .unwrap_err();
    assert_eq!(err.0, "ORDER_MATCHED");

    // remove_order also purges reservation_client_ips so no leak remains.
    assert!(ctx.orderbook.remove_order("ord_cancel_race", "Swap locked").await.is_some());
    assert!(!ctx.orderbook.reservation_client_ips.read().await.contains_key("ord_cancel_race"));
}

#[tokio::test]
async fn test_concurrent_taker_release_frees_loser_and_take_rejects_expired_order() {
    let ctx = ctx_with_rpc(None);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as u32;
    let (_, winner_base) = eth_addr(0x71);
    let (_, loser_base) = eth_addr(0x72);
    let winner_tru = crate::core::keys::generate_keypair();
    let loser_tru = crate::core::keys::generate_keypair();

    // 1. Concurrent taker allocation release: when order is committed to winner_base,
    // releasing loser_base's tentative allocation must free loser_base while keeping winner_base intact.
    ctx.orderbook.matched_reservations.write().await.insert(
        "ord_race_alloc".to_string(),
        (Instant::now(), winner_base.clone(), None, winner_tru.address.clone()),
    );
    ctx.orderbook.reserve_tentative_allocation(
        "ord_race_alloc", &RelayOrderSide::SellTru, "base", &winner_base, None, &winner_tru.address, 50.0, 0,
    ).await;
    ctx.orderbook.reserve_tentative_allocation(
        "ord_race_alloc", &RelayOrderSide::SellTru, "base", &loser_base, None, &loser_tru.address, 50.0, 0,
    ).await;

    ctx.orderbook.release_tentative_allocation(
        "ord_race_alloc", &RelayOrderSide::SellTru, "base", &loser_base, None, &loser_tru.address,
    ).await;
    assert_eq!(ctx.orderbook.get_taker_allocated_usdc_atomic(&loser_base, 300).await, 0);
    assert_eq!(ctx.orderbook.get_taker_allocated_usdc_atomic(&winner_base, 300).await, 50_000_000);

    // Releasing winner must still be blocked while reservation is active
    ctx.orderbook.release_tentative_allocation(
        "ord_race_alloc", &RelayOrderSide::SellTru, "base", &winner_base, None, &winner_tru.address,
    ).await;
    assert_eq!(ctx.orderbook.get_taker_allocated_usdc_atomic(&winner_base, 300).await, 50_000_000);

    // 2. Taking an order whose timelock has already expired must fail with ORDER_EXPIRED
    ctx.orderbook.add_order(RelayOrder {
        order_id: "ord_expired_tl".into(),
        side: RelayOrderSide::SellTru,
        amount_tru: 5.0,
        amount_usdc: 25.0,
        price: 5.0,
        hash160_hex: "99".repeat(20),
        timelock: now.saturating_sub(10),
        maker_tru_address: crate::core::keys::generate_keypair().address.clone(),
        maker_tru_pubkey: None,
        maker_base_address: eth_addr(0x73).1,
        maker_solana_address: None,
        chain: "base".into(),
        created_at: now.saturating_sub(3600) as u64,
        is_matched: false,
    }).await;
    let take_exp = TakeOrderPayload {
        order_id: "ord_expired_tl".into(),
        taker_base_address: loser_base,
        taker_solana_address: None,
        chain: "base".into(),
        taker_tru_address: loser_tru.address.clone(),
        taker_tru_pubkey: None,
        signature_base: None,
        signature_solana: None,
        signature_tru: None,
    };
    let res = handle_take_order(&ctx, take_exp).await.map_err(|e| *e);
    assert!(
        matches!(res, Err(RelayBroadcastEvent::Error { ref code, .. }) if code == "ORDER_EXPIRED"),
        "Expired order must be rejected with ORDER_EXPIRED, got: {:?}",
        res
    );
}

#[tokio::test]
async fn test_v130_relay_security_hardening_suite() {
    use std::net::{IpAddr, Ipv4Addr};
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
    use crate::relay::crypto::{canonical_backup_fetch_message, sign_tru_message};
    use crate::relay::protocol::FetchSwapBackupsPayload;
    use crate::relay::server::{handle_fetch_swap_backups, handle_upsert_swap_backup};
    use crate::relay::state::orderbook::MAX_ORDERS_PER_MAKER;

    let ctx = ctx_with_rpc(None);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();

    // 1. Unsigned / forged FetchSwapBackups & UpsertSwapBackup must NOT poison victim owner's rate limit
    let victim_kp = crate::core::keys::generate_keypair();
    let attacker_ip = IpAddr::V4(Ipv4Addr::new(198, 51, 100, 44));
    let dom = ctx.relay_domain();
    for i in 0..40u64 {
        let forged_fetch = FetchSwapBackupsPayload {
            owner_address: victim_kp.address.clone(),
            timestamp: now,
            domain: dom.clone(),
            signature_tru: format!("deadbeef{:02x}", i),
        };
        let _ = handle_fetch_swap_backups(&ctx, attacker_ip, forged_fetch).await;
    }
    // Victim's genuine signed fetch from a different IP must succeed (owner bucket untouched!)
    let victim_ip = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 77));
    let fetch_msg = canonical_backup_fetch_message(&victim_kp.address, now, &dom);
    let victim_sig = sign_tru_message(&fetch_msg, &victim_kp.priv_key).unwrap();
    let legit_fetch = FetchSwapBackupsPayload {
        owner_address: victim_kp.address.clone(),
        timestamp: now,
        domain: dom.clone(),
        signature_tru: victim_sig,
    };
    let fetch_res = handle_fetch_swap_backups(&ctx, victim_ip, legit_fetch).await;
    assert!(
        matches!(fetch_res, RelayBroadcastEvent::SwapBackupsSnapshot { .. }),
        "Victim owner backup fetch must not be rate-limited by attacker forged requests: {:?}",
        fetch_res
    );

    // Oversized backup ciphertext (> 4096 base64 chars) rejected cleanly
    let oversized_entry = crate::relay::protocol::SwapBackupEntry {
        owner_address: victim_kp.address.clone(),
        record_id: "aa".repeat(20),
        domain: dom.clone(),
        nonce_b64: "AAAAAAAAAAAAAAAA".into(),
        ciphertext_b64: "A".repeat(4097),
        updated_at: now,
        terminal: false,
        signature_tru: "00".repeat(65),
    };
    let oversize_res = handle_upsert_swap_backup(&ctx, victim_ip, oversized_entry).await;
    assert!(
        matches!(oversize_res, RelayBroadcastEvent::Error { .. }),
        "Oversized backup entry must be rejected: {:?}",
        oversize_res
    );

    // 2. Per-IP SubmitOrder Sybil throttle blocks floods from non-loopback IP
    let sybil_ip = IpAddr::V4(Ipv4Addr::new(198, 51, 100, 99));
    for _ in 0..crate::relay::protection::SUBMIT_IP_MAX_PER_WINDOW {
        assert!(ctx.guard.check_submit_ip_rate(sybil_ip).is_ok());
    }
    assert!(
        ctx.guard.check_submit_ip_rate(sybil_ip).is_err(),
        "SubmitOrder exceeding SUBMIT_IP_MAX_PER_WINDOW from same non-loopback IP must be rate limited"
    );

    // 3. remove_order_if_unmatched preserves matched orders (TOCTOU fix) and removes unmatched ones
    let matched_ord = RelayOrder {
        order_id: "ord_toctou_matched".into(),
        side: RelayOrderSide::SellTru,
        amount_tru: 5.0,
        amount_usdc: 25.0,
        price: 5.0,
        hash160_hex: "12".repeat(20),
        timelock: (now + 7200) as u32,
        maker_tru_address: victim_kp.address.clone(),
        maker_tru_pubkey: None,
        maker_base_address: eth_addr(0x81).1,
        maker_solana_address: None,
        chain: "base".into(),
        created_at: now,
        is_matched: true,
    };
    ctx.orderbook.add_order(matched_ord).await;
    assert!(
        ctx.orderbook.remove_order_if_unmatched("ord_toctou_matched", "pruner").await.is_none(),
        "remove_order_if_unmatched must refuse to delete a matched order"
    );
    assert!(ctx.orderbook.orders.read().await.contains_key("ord_toctou_matched"));

    // 4. release_tentative_allocation removes empty map keys (no memory leak)
    ctx.orderbook
        .reserve_tentative_allocation(
            "ord_alloc_clean",
            &RelayOrderSide::SellTru,
            "base",
            "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            None,
            &victim_kp.address,
            10.0,
            0,
        )
        .await;
    ctx.orderbook
        .release_tentative_allocation(
            "ord_alloc_clean",
            &RelayOrderSide::SellTru,
            "base",
            "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            None,
            &victim_kp.address,
        )
        .await;
    assert!(
        !ctx.orderbook
            .taker_allocations_base
            .read()
            .await
            .contains_key("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
        "Empty taker allocation key must be evicted on release"
    );

    // 5. reap_expired_reservations prunes matched order when maker heartbeat is stale instead of resurrecting it
    let stale_id = "ord_stale_reap";
    ctx.orderbook
        .add_order(RelayOrder {
            order_id: stale_id.into(),
            side: RelayOrderSide::BuyTru,
            amount_tru: 2.0,
            amount_usdc: 10.0,
            price: 5.0,
            hash160_hex: "34".repeat(20),
            timelock: (now + 7200) as u32,
            maker_tru_address: crate::core::keys::generate_keypair().address.clone(),
            maker_tru_pubkey: None,
            maker_base_address: eth_addr(0x82).1,
            maker_solana_address: None,
            chain: "base".into(),
            created_at: now.saturating_sub(300),
            is_matched: true,
        })
        .await;
    if let (Some(old_hb), Some(old_res)) = (
        Instant::now().checked_sub(Duration::from_secs(120)),
        Instant::now().checked_sub(Duration::from_secs(700)),
    ) {
        ctx.orderbook.order_heartbeats.write().await.insert(stale_id.into(), old_hb);
        ctx.orderbook.matched_reservations.write().await.insert(
            stale_id.into(),
            (old_res, eth_addr(0x83).1, None, crate::core::keys::generate_keypair().address.clone()),
        );
        ctx.orderbook
            .reap_expired_reservations(Duration::from_secs(600), Duration::from_secs(120))
            .await;
        assert!(
            !ctx.orderbook.orders.read().await.contains_key(stale_id),
            "Expired reservation for offline maker (stale heartbeat) must be removed instead of resurrected"
        );
    }

    // 6. try_add_order enforces MAX_ORDERS_PER_MAKER cap
    let cap_ob = HotOrderbookState::new();
    let spam_maker = crate::core::keys::generate_keypair().address.clone();
    let spam_base = eth_addr(0x84).1;
    for i in 0..MAX_ORDERS_PER_MAKER {
        let ord = RelayOrder {
            order_id: format!("cap_ord_{}", i),
            side: RelayOrderSide::SellTru,
            amount_tru: 1.0,
            amount_usdc: 5.0,
            price: 5.0,
            hash160_hex: format!("{:040x}", i + 1),
            timelock: (now + 7200) as u32,
            maker_tru_address: spam_maker.clone(),
            maker_tru_pubkey: None,
            maker_base_address: spam_base.clone(),
            maker_solana_address: None,
            chain: "base".into(),
            created_at: now,
            is_matched: false,
        };
        assert!(cap_ob.try_add_order(ord).await.is_ok());
    }
    let overflow_ord = RelayOrder {
        order_id: "cap_ord_overflow".into(),
        side: RelayOrderSide::SellTru,
        amount_tru: 1.0,
        amount_usdc: 5.0,
        price: 5.0,
        hash160_hex: format!("{:040x}", MAX_ORDERS_PER_MAKER + 99),
        timelock: (now + 7200) as u32,
        maker_tru_address: spam_maker,
        maker_tru_pubkey: None,
        maker_base_address: spam_base,
        maker_solana_address: None,
        chain: "base".into(),
        created_at: now,
        is_matched: false,
    };
    assert!(
        cap_ob.try_add_order(overflow_ord).await.is_err(),
        "Maker must not exceed MAX_ORDERS_PER_MAKER active orders"
    );
}
