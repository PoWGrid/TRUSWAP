use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::config::Config;
use crate::relay::base_watcher::BaseWatcher;
use crate::relay::crypto::{
    canonical_cancel_message, canonical_order_message, pubkey_to_eth_address, sign_personal_message,
};
use crate::relay::protection::ConnectionGuard;
use crate::relay::protocol::{
    RelayBroadcastEvent, RelayOrder, RelayOrderSide, SignedCancelPayload, SignedOrderPayload,
};
use crate::relay::server::types::RelayServerContext;
use crate::relay::server::{handle_cancel_order, handle_submit_order};
use crate::relay::solana_watcher::SolanaWatcher;
use crate::relay::state::matching::maker_lock::maker_submit_lock_key;
use crate::relay::state::HotOrderbookState;
use crate::relay::utxo_guard::UtxoGuard;
use crate::tru_p2p::BlockScanner;

fn v69_test_ctx() -> RelayServerContext {
    let cfg = Config {
        base_rpc_url: "http://127.0.0.1:9".to_string(),
        solana_rpc_url: "http://127.0.0.1:9".to_string(),
        ..Config::default()
    };
    let p2p = Arc::new(crate::tru_p2p::client::TruP2PNode::new_with_data_dir(vec![], None));
    let block_scanner = Arc::new(BlockScanner::new(p2p, Arc::new(crate::swap::Orderbook::new())));
    RelayServerContext {
        orderbook: HotOrderbookState::new(),
        guard: ConnectionGuard::new(100),
        utxo_guard: UtxoGuard::new(),
        base_watcher: BaseWatcher::new(&cfg),
        solana_watcher: SolanaWatcher::new(&cfg),
        mode_str: "Test".to_string(),
        block_scanner,
    }
}

#[tokio::test]
async fn test_maker_submit_lock_key_normalizes_and_serializes_concurrent_submits() {
    let ctx = Arc::new(v69_test_ctx());
    let secp = secp256k1::Secp256k1::new();
    let sk_bytes = [17u8; 32];
    let sk = secp256k1::SecretKey::from_slice(&sk_bytes).unwrap();
    let pk = secp256k1::PublicKey::from_secret_key(&secp, &sk);
    let maker_base = pubkey_to_eth_address(&pk);
    let upper_0x_maker = format!("0X{}", maker_base[2..].to_uppercase());
    let maker_tru = crate::core::keys::pkh_to_tru_address(&[31u8; 20]);

    let k1 = maker_submit_lock_key(&RelayOrderSide::BuyTru, false, &maker_tru, &maker_base, None);
    let k2 = maker_submit_lock_key(
        &RelayOrderSide::BuyTru,
        false,
        &maker_tru,
        &format!(" {} ", upper_0x_maker),
        None,
    );
    assert_eq!(k1, k2);

    {
        let mut cache = ctx.base_watcher.balance_cache.write().await;
        cache.insert(
            maker_base[2..].to_string(),
            (Instant::now(), 10_000_000_000_000_000u128, 60.0, 1_000_000_000_000_000u128),
        );
    }

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as u32;
    let h1 = "aaaa1111aaaa1111aaaa1111aaaa1111aaaa1111";
    let h2 = "bbbb2222bbbb2222bbbb2222bbbb2222bbbb2222";

    let maker_tru_kp = crate::core::keys::generate_keypair();
    let maker_tru_addr = maker_tru_kp.address.clone();
    let dom = crate::relay::crypto::default_relay_domain(false);
    let msg1 = canonical_order_message("v69_race_1", "BUY_TRU", "base", 8.0, 40.0, h1, now + 3600, &maker_tru_addr, &maker_base, &dom);
    let sig1 = sign_personal_message(&msg1, &sk_bytes).unwrap();
    let sig1_tru = crate::relay::crypto::sign_tru_message(&msg1, &maker_tru_kp.priv_key).unwrap();
    let p1 = SignedOrderPayload {
        order_id: "v69_race_1".into(),
        side: RelayOrderSide::BuyTru,
        amount_tru: 8.0,
        amount_usdc: 40.0,
        hash160_hex: h1.into(),
        timelock: now + 3600,
        maker_tru_address: maker_tru_addr.clone(),
        maker_tru_pubkey: None,
        maker_base_address: maker_base.clone(),
        maker_solana_address: None,
        chain: "base".into(),
        created_at: None,
        signature_base: sig1,
        signature_solana: None,
        signature_tru: Some(sig1_tru),
    };

    let msg2 = canonical_order_message(
        "v69_race_2",
        "BUY_TRU",
        "base",
        8.0,
        40.0,
        h2,
        now + 3600,
        &maker_tru_addr,
        &upper_0x_maker,
        &dom,
    );
    let sig2 = sign_personal_message(&msg2, &sk_bytes).unwrap();
    let sig2_tru = crate::relay::crypto::sign_tru_message(&msg2, &maker_tru_kp.priv_key).unwrap();
    let p2 = SignedOrderPayload {
        order_id: "v69_race_2".into(),
        side: RelayOrderSide::BuyTru,
        amount_tru: 8.0,
        amount_usdc: 40.0,
        hash160_hex: h2.into(),
        timelock: now + 3600,
        maker_tru_address: maker_tru_addr,
        maker_tru_pubkey: None,
        maker_base_address: upper_0x_maker,
        maker_solana_address: None,
        chain: "base".into(),
        created_at: None,
        signature_base: sig2,
        signature_solana: None,
        signature_tru: Some(sig2_tru),
    };
    let _ = maker_tru;

    let r1 = handle_submit_order(&ctx, p1).await;
    assert!(r1.is_ok(), "First 40 USDC order should pass 60 USDC balance: {:?}", r1);

    // Hold the normalized maker submit lock (`base:0x...`) across a spawned submit using uppercase `0X`
    // after the 500ms anti-spam cooldown so we prove BOTH serialization on the lock AND cumulative check.
    tokio::time::sleep(Duration::from_millis(520)).await;
    let lock_guard = ctx.orderbook.acquire_maker_submit_lock(&k1).await;
    let ctx_bg = ctx.clone();
    let mut handle = tokio::spawn(async move { handle_submit_order(&ctx_bg, p2).await });
    tokio::time::sleep(Duration::from_millis(25)).await;
    let finished_while_locked = handle.is_finished();
    assert!(!finished_while_locked, "handle_submit_order must block on acquire_maker_submit_lock");
    drop(lock_guard);
    let r2 = (&mut handle).await.unwrap().map_err(|e| *e);
    assert!(
        matches!(r2, Err(RelayBroadcastEvent::Error { ref code, .. }) if code == "INSUFFICIENT_USDC_BALANCE"),
        "Second 40 USDC order with 0X uppercase must fail cumulative balance check: {:?}",
        r2
    );
}

#[tokio::test]
async fn test_cancel_order_enforces_600s_ttl_onchain_guard_and_0x_norm() {
    let ctx = v69_test_ctx();
    let secp = secp256k1::Secp256k1::new();
    let sk_bytes = [29u8; 32];
    let sk = secp256k1::SecretKey::from_slice(&sk_bytes).unwrap();
    let pk = secp256k1::PublicKey::from_secret_key(&secp, &sk);
    let maker_base = pubkey_to_eth_address(&pk);
    let upper_0x_maker = format!(" 0X{} ", maker_base[2..].to_uppercase());
    let maker_tru = crate::core::keys::pkh_to_tru_address(&[33u8; 20]);
    let now_sec = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();

    let order_id = "ord_ttl_600s_v69";
    ctx.orderbook
        .add_order(RelayOrder {
            order_id: order_id.into(),
            side: RelayOrderSide::BuyTru,
            amount_tru: 5.0,
            amount_usdc: 25.0,
            price: 5.0,
            hash160_hex: "cccc3333cccc3333cccc3333cccc3333cccc3333".into(),
            timelock: (now_sec + 3600) as u32,
            maker_tru_address: maker_tru.clone(),
            maker_tru_pubkey: None,
            maker_base_address: maker_base.clone(),
            maker_solana_address: None,
            chain: "base".into(),
            created_at: now_sec,
            is_matched: true,
        })
        .await;

    if let Some(t_180s_ago) = Instant::now().checked_sub(Duration::from_secs(180)) {
        ctx.orderbook.matched_reservations.write().await.insert(
            order_id.into(),
            (t_180s_ago, "0x9999999999999999999999999999999999999999".into(), None, "TTaker".into()),
        );
        let msg = canonical_cancel_message(&format!(" 0X{} ", order_id.to_uppercase()), &upper_0x_maker, &crate::relay::crypto::default_relay_domain(false));
        let sig = sign_personal_message(&msg, &sk_bytes).unwrap();
        let res = handle_cancel_order(
            &ctx,
            SignedCancelPayload {
                order_id: format!(" 0X{} ", order_id.to_uppercase()),
                maker_base_address: upper_0x_maker.clone(),
                maker_solana_address: None,
                chain: "base".into(),
                signature_base: sig,
                signature_solana: None,
                maker_tru_address: None,
                signature_tru: None,
            },
        )
        .await
        .map_err(|e| *e);
        assert!(
            matches!(res, Err(RelayBroadcastEvent::Error { ref code, .. }) if code == "ORDER_MATCHED"),
            "180s old matched order must stay blocked under 600s TTL, got {:?}",
            res
        );
    }

    ctx.orderbook
        .mark_onchain_confirmed("0XCCCC3333CCCC3333CCCC3333CCCC3333CCCC3333")
        .await;
    if let Some(t_605s_ago) = Instant::now().checked_sub(Duration::from_secs(605)) {
        ctx.orderbook.matched_reservations.write().await.insert(
            order_id.into(),
            (t_605s_ago, "0x9999999999999999999999999999999999999999".into(), None, "TTaker".into()),
        );
    } else {
        ctx.orderbook.matched_reservations.write().await.remove(order_id);
    }
    let msg_conf = canonical_cancel_message(order_id, &upper_0x_maker, &crate::relay::crypto::default_relay_domain(false));
    let sig_conf = sign_personal_message(&msg_conf, &sk_bytes).unwrap();
    let res_conf = handle_cancel_order(
        &ctx,
        SignedCancelPayload {
            order_id: order_id.into(),
            maker_base_address: upper_0x_maker.clone(),
            maker_solana_address: None,
            chain: "base".into(),
            signature_base: sig_conf,
            signature_solana: None,
            maker_tru_address: None,
            signature_tru: None,
        },
    )
    .await
    .map_err(|e| *e);
    assert!(
        matches!(res_conf, Err(RelayBroadcastEvent::Error { ref code, .. }) if code == "ORDER_CONFIRMED_ONCHAIN"),
        "On-chain confirmed swap must block cancel even after TTL, got {:?}",
        res_conf
    );

    let expired_id = "ord_expired_605s_v69";
    ctx.orderbook
        .add_order(RelayOrder {
            order_id: expired_id.into(),
            side: RelayOrderSide::BuyTru,
            amount_tru: 5.0,
            amount_usdc: 25.0,
            price: 5.0,
            hash160_hex: "dddd4444dddd4444dddd4444dddd4444dddd4444".into(),
            timelock: (now_sec + 3600) as u32,
            maker_tru_address: maker_tru,
            maker_tru_pubkey: None,
            maker_base_address: maker_base,
            maker_solana_address: None,
            chain: "base".into(),
            created_at: now_sec,
            is_matched: true,
        })
        .await;
    if let Some(t_605s_ago) = Instant::now().checked_sub(Duration::from_secs(605)) {
        ctx.orderbook.matched_reservations.write().await.insert(
            expired_id.into(),
            (t_605s_ago, "0x9999999999999999999999999999999999999999".into(), None, "TTaker".into()),
        );
        let msg_ok = canonical_cancel_message(expired_id, &upper_0x_maker, &crate::relay::crypto::default_relay_domain(false));
        let sig_ok = sign_personal_message(&msg_ok, &sk_bytes).unwrap();
        let res_ok = handle_cancel_order(
            &ctx,
            SignedCancelPayload {
                order_id: expired_id.into(),
                maker_base_address: upper_0x_maker,
                maker_solana_address: None,
                chain: "base".into(),
                signature_base: sig_ok,
                signature_solana: None,
                maker_tru_address: None,
                signature_tru: None,
            },
        )
        .await;
        assert!(res_ok.is_ok(), "Expired unconfirmed reservation after 600s should cancel: {:?}", res_ok);
    }
}
