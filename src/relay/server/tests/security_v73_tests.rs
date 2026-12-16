use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::config::Config;
use crate::relay::base_watcher::BaseWatcher;
use crate::relay::crypto::{
    canonical_heartbeat_message, canonical_order_message, canonical_take_message,
    pubkey_to_eth_address, sign_personal_message, sign_solana_message, sign_tru_message,
};
use crate::relay::protection::ConnectionGuard;
use crate::relay::protocol::{
    HeartbeatPayload, RelayBroadcastEvent, RelayOrder, RelayOrderSide, SignedOrderPayload,
    TakeOrderPayload,
};
use crate::relay::server::handle_submit_order;
use crate::relay::server::heartbeat::handle_heartbeat;
use crate::relay::server::take::balance_check::verify_taker_balance;
use crate::relay::server::types::RelayServerContext;
use crate::relay::solana_watcher::SolanaWatcher;
use crate::relay::state::matching::maker_lock::{maker_submit_lock_key, taker_asset_lock_key};
use crate::relay::state::HotOrderbookState;
use crate::relay::utxo_guard::UtxoGuard;
use crate::tru_p2p::BlockScanner;

fn v73_test_ctx() -> RelayServerContext {
    let cfg = Config::default();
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

#[tokio::test]
async fn test_heartbeat_auth_rejects_spoofed_expired_partial_and_accepts_signed() {
    let ctx = v73_test_ctx();
    let secp = secp256k1::Secp256k1::new();

    let base_sk = [0x12u8; 32];
    let sk = secp256k1::SecretKey::from_slice(&base_sk).unwrap();
    let base_addr = pubkey_to_eth_address(&secp256k1::PublicKey::from_secret_key(&secp, &sk));

    let sol_sk = [0x34u8; 32];
    let sol_vk = ed25519_dalek::SigningKey::from_bytes(&sol_sk).verifying_key();
    let sol_addr = crate::core::keys::base58_encode(sol_vk.as_bytes());

    let tru_kp = crate::core::keys::generate_keypair();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();

    // 1. Unsigned spoof must fail without associating any address
    let spoof = HeartbeatPayload {
        maker_base_address: Some(base_addr.clone()),
        maker_solana_address: Some(sol_addr.clone()),
        maker_tru_address: Some(tru_kp.address.clone()),
        timestamp: Some(now),
        signature_base: None,
        signature_solana: None,
        signature_tru: None,
    };
    let r_unsig = handle_heartbeat(&ctx, 101, &spoof).await.map_err(|e| *e);
    assert!(matches!(r_unsig, Err(RelayBroadcastEvent::Error { ref code, .. }) if code == "HEARTBEAT_AUTH_FAILED"));
    assert!(ctx.orderbook.session_makers.read().await.get(&101).is_none());
    assert!(ctx.orderbook.session_solana_makers.read().await.get(&101).is_none());
    assert!(ctx.orderbook.session_tru_makers.read().await.get(&101).is_none());

    // 2. Partial spoof: valid Base & TRU, wrong Solana key -> must atomically reject ALL 3
    let msg_now = canonical_heartbeat_message(now, Some(&base_addr), Some(&sol_addr), Some(&tru_kp.address), &crate::relay::crypto::default_relay_domain(false));
    let sig_b = sign_personal_message(&msg_now, &base_sk).unwrap();
    let sig_t = sign_tru_message(&msg_now, &tru_kp.priv_key).unwrap();
    let bad_sol_sig = sign_solana_message(&msg_now, &[0x99u8; 32]).unwrap();
    let partial = HeartbeatPayload {
        maker_base_address: Some(base_addr.clone()),
        maker_solana_address: Some(sol_addr.clone()),
        maker_tru_address: Some(tru_kp.address.clone()),
        timestamp: Some(now),
        signature_base: Some(sig_b.clone()),
        signature_solana: Some(bad_sol_sig),
        signature_tru: Some(sig_t.clone()),
    };
    assert!(handle_heartbeat(&ctx, 102, &partial).await.is_err());
    assert!(ctx.orderbook.session_makers.read().await.get(&102).is_none());
    assert!(ctx.orderbook.session_tru_makers.read().await.get(&102).is_none());

    // 3. Expired timestamp (> 60s skew) must fail even with valid signatures
    let old_ts = now.saturating_sub(120);
    let msg_old = canonical_heartbeat_message(old_ts, Some(&base_addr), None, None, &crate::relay::crypto::default_relay_domain(false));
    let expired = HeartbeatPayload {
        maker_base_address: Some(base_addr.clone()),
        timestamp: Some(old_ts),
        signature_base: Some(sign_personal_message(&msg_old, &base_sk).unwrap()),
        ..Default::default()
    };
    assert!(handle_heartbeat(&ctx, 103, &expired).await.is_err());

    // 4. Empty keepalive heartbeat succeeds without adding associations
    assert!(handle_heartbeat(&ctx, 104, &HeartbeatPayload::default()).await.is_ok());

    // 5. Valid signed multi-chain heartbeat associates all 3 addresses
    let sig_s = sign_solana_message(&msg_now, &sol_sk).unwrap();
    let valid = HeartbeatPayload {
        maker_base_address: Some(base_addr.clone()),
        maker_solana_address: Some(sol_addr.clone()),
        maker_tru_address: Some(tru_kp.address.clone()),
        timestamp: Some(now),
        signature_base: Some(sig_b),
        signature_solana: Some(sig_s),
        signature_tru: Some(sig_t),
    };
    assert!(handle_heartbeat(&ctx, 105, &valid).await.is_ok());
    assert!(ctx.orderbook.session_makers.read().await.get(&105).unwrap().contains(&base_addr));
    assert!(ctx.orderbook.session_solana_makers.read().await.get(&105).unwrap().contains(&sol_addr));
    assert!(ctx.orderbook.session_tru_makers.read().await.get(&105).unwrap().contains(&tru_kp.address));
}

#[tokio::test]
async fn test_cross_role_maker_taker_tru_allocation_blocks_double_spend_and_serializes() {
    let ctx = v73_test_ctx();
    let secp = secp256k1::Secp256k1::new();
    let base_sk = [0x51u8; 32];
    let sk = secp256k1::SecretKey::from_slice(&base_sk).unwrap();
    let wallet_base = pubkey_to_eth_address(&secp256k1::PublicKey::from_secret_key(&secp, &sk));
    let wallet_tru_kp = crate::core::keys::generate_keypair();
    let wallet_tru = wallet_tru_kp.address.clone();
    let wallet_tru_pk = hex::encode(wallet_tru_kp.pub_key);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as u32;

    // Seed 10.0 TRU (= 1_000_000_000 atoms) for wallet_tru
    ctx.utxo_guard.balances.write().await.insert(wallet_tru.clone(), 1_000_000_000);

    // Part A: Taker reserves 6.0 TRU -> Maker Submit of 5.0 TRU (total 11.0 > 10.0) must be rejected
    ctx.orderbook
        .reserve_tentative_allocation(
            "ext_buy_order",
            &RelayOrderSide::BuyTru,
            "base",
            &wallet_base,
            None,
            &wallet_tru,
            30.0,
            600_000_000,
        )
        .await;

    let h_sell = "1111111111111111111111111111111111111111";
    let msg_sell = canonical_order_message(
        "v73_sell_1",
        RelayOrderSide::SellTru.as_str(),
        "base",
        5.0,
        25.0,
        h_sell,
        now + 3600,
        &wallet_tru,
        &wallet_base,
        &crate::relay::crypto::default_relay_domain(false),
    );
    let sig_sell_tru = sign_tru_message(&msg_sell, &wallet_tru_kp.priv_key).unwrap();
    let sig_sell_base = sign_personal_message(&msg_sell, &base_sk).unwrap();
    let sell_payload = SignedOrderPayload {
        order_id: "v73_sell_1".into(),
        side: RelayOrderSide::SellTru,
        amount_tru: 5.0,
        amount_usdc: 25.0,
        hash160_hex: h_sell.into(),
        timelock: now + 3600,
        maker_tru_address: wallet_tru.clone(),
        maker_tru_pubkey: Some(wallet_tru_pk.clone()),
        maker_base_address: wallet_base.clone(),
        maker_solana_address: None,
        chain: "base".into(),
        created_at: None,
        signature_base: sig_sell_base,
        signature_solana: None,
        signature_tru: Some(sig_sell_tru),
    };
    let r_submit = handle_submit_order(&ctx, sell_payload.clone()).await.map_err(|e| *e);
    assert!(
        matches!(r_submit, Err(RelayBroadcastEvent::Error { ref code, .. }) if code == "INSUFFICIENT_TRU_BALANCE"),
        "Expected INSUFFICIENT_TRU_BALANCE when 6 TRU taker allocation already active, got {:?}",
        r_submit
    );

    // Part B: Release taker allocation, add maker SellTru (6.0 TRU), then Taker BuyTru (5.0 TRU) must fail
    ctx.orderbook
        .release_tentative_allocation("ext_buy_order", &RelayOrderSide::BuyTru, "base", &wallet_base, None, &wallet_tru)
        .await;
    ctx.orderbook
        .add_order(RelayOrder {
            order_id: "maker_sell_6".into(),
            side: RelayOrderSide::SellTru,
            amount_tru: 6.0,
            amount_usdc: 30.0,
            price: 5.0,
            hash160_hex: h_sell.into(),
            timelock: now + 3600,
            maker_tru_address: wallet_tru.clone(),
            maker_tru_pubkey: Some(wallet_tru_pk.clone()),
            maker_base_address: wallet_base.clone(),
            maker_solana_address: None,
            chain: "base".into(),
            created_at: now as u64,
            is_matched: false,
        })
        .await;

    let buy_order = RelayOrder {
        order_id: "ext_buy_5".into(),
        side: RelayOrderSide::BuyTru,
        amount_tru: 5.0,
        amount_usdc: 25.0,
        price: 5.0,
        hash160_hex: "2222222222222222222222222222222222222222".into(),
        timelock: now + 3600,
        maker_tru_address: "T999OtherMaker".into(),
        maker_tru_pubkey: None,
        maker_base_address: "0x9999999999999999999999999999999999999999".into(),
        maker_solana_address: None,
        chain: "base".into(),
        created_at: now as u64,
        is_matched: false,
    };
    let take_msg = canonical_take_message(&buy_order.order_id, &wallet_base, &wallet_tru, &crate::relay::crypto::default_relay_domain(false));
    let take_payload = TakeOrderPayload {
        order_id: buy_order.order_id.clone(),
        taker_base_address: wallet_base.clone(),
        taker_solana_address: None,
        chain: "base".into(),
        taker_tru_address: wallet_tru.clone(),
        taker_tru_pubkey: Some(wallet_tru_pk),
        signature_base: Some(sign_personal_message(&take_msg, &base_sk).unwrap()),
        signature_solana: None,
        signature_tru: None,
    };
    let r_take = verify_taker_balance(&ctx, &buy_order, &take_payload, &wallet_tru).await.map_err(|e| *e);
    assert!(
        matches!(r_take, Err(RelayBroadcastEvent::Error { ref code, .. }) if code == "TAKER_INSUFFICIENT_TRU_BALANCE"),
        "Expected TAKER_INSUFFICIENT_TRU_BALANCE when 6 TRU maker sell is active, got {:?}",
        r_take
    );

    // Part C: Chain-isolated maker USDC allocations + lock namespace equality across Submit & Take
    ctx.orderbook
        .add_order(RelayOrder {
            order_id: "maker_buy_base_15".into(),
            side: RelayOrderSide::BuyTru,
            amount_tru: 3.0,
            amount_usdc: 15.0,
            price: 5.0,
            hash160_hex: "3333333333333333333333333333333333333333".into(),
            timelock: now + 3600,
            maker_tru_address: wallet_tru.clone(),
            maker_tru_pubkey: None,
            maker_base_address: wallet_base.clone(),
            maker_solana_address: Some("SolWallet1111111111111111111111111111111111".into()),
            chain: "base".into(),
            created_at: now as u64,
            is_matched: false,
        })
        .await;
    assert_eq!(ctx.orderbook.get_maker_allocated_base_usdc_atomic(&wallet_base).await, 15_000_000);
    assert_eq!(ctx.orderbook.get_maker_allocated_solana_usdc_atomic("SolWallet1111111111111111111111111111111111").await, 0);

    let k_maker = maker_submit_lock_key(&RelayOrderSide::SellTru, false, &wallet_tru, &wallet_base, None);
    let k_taker = taker_asset_lock_key(&RelayOrderSide::BuyTru, false, &wallet_tru, &wallet_base, None);
    assert_eq!(k_maker, k_taker);
    assert_eq!(
        maker_submit_lock_key(&RelayOrderSide::BuyTru, true, &wallet_tru, &wallet_base, Some("SolA")),
        taker_asset_lock_key(&RelayOrderSide::SellTru, true, &wallet_tru, &wallet_base, Some("SolA"))
    );

    tokio::time::sleep(Duration::from_millis(520)).await;
    let guard = ctx.orderbook.acquire_maker_submit_lock(&k_taker).await;
    let ctx_bg = ctx.clone();
    let mut handle = tokio::spawn(async move { handle_submit_order(&ctx_bg, sell_payload).await });
    tokio::time::sleep(Duration::from_millis(25)).await;
    assert!(!handle.is_finished(), "handle_submit_order must serialize behind taker asset lock");
    drop(guard);
    let _ = (&mut handle).await.unwrap();
}

