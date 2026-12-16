use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::config::Config;
use crate::core::keys::{base58_encode, hash160};
use crate::core::script::build_canonical_htlc_script;
use crate::relay::base_watcher::BaseWatcher;
use crate::relay::crypto::{
    canonical_cancel_message, canonical_heartbeat_message, canonical_order_message,
    canonical_take_message, canonical_take_message_solana, default_relay_domain,
    pubkey_to_eth_address, sign_personal_message, sign_solana_message, sign_tru_message,
};
use crate::relay::protection::ConnectionGuard;
use crate::relay::protocol::{
    HeartbeatPayload, RelayOrder, RelayOrderSide, SignedCancelPayload, SignedOrderPayload,
    TakeOrderPayload,
};
use crate::relay::server::cancel::handle_cancel_order;
use crate::relay::server::heartbeat::handle_heartbeat;
use crate::relay::server::submit::verify_sig::verify_order_signature;
use crate::relay::server::take::verify_sig::verify_taker_signature;
use crate::relay::server::types::RelayServerContext;
use crate::relay::solana_watcher::SolanaWatcher;
use crate::relay::state::HotOrderbookState;
use crate::relay::utxo_guard::UtxoGuard;
use crate::swap::tru::claim::{safe_claim_min_timelock, MIN_MAKER_BUYER_CLAIM_SAFETY_SECS};
use crate::swap::tru::validator::TruValidator;
use crate::tru_p2p::scanner::{BlockScanner, DiscoveredTruSwap, SwapStatus};

use super::tests_v74::build_v74_engine;

#[tokio::test]
async fn test_v77_maker_buyer_claim_guard_rejects_short_tru_timelock_until_secret_revealed() {
    let (engine, p2p, temp_dir) = build_v74_engine("v77_min_tl");
    let scanner = Arc::new(BlockScanner::new(p2p, engine.ctx.orderbook.clone()));
    *engine.ctx.block_scanner.write().await = Some(scanner.clone());

    let our_pk = {
        let mut v = engine.ctx.vault.lock().await;
        v.get_account_tru_pubkey(0).unwrap()
    };

    let secret = [0x61u8; 32];
    let h160 = hash160(&secret);
    let hash_hex = hex::encode(h160);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as u32;

    // Before seller reveals secret on counterchain, Maker Buyer MUST enforce >= now + 1800s safety window
    let min_before = safe_claim_min_timelock(&engine.ctx.orderbook, &hash_hex).await;
    assert!(min_before >= now.saturating_add(MIN_MAKER_BUYER_CLAIM_SAFETY_SECS - 5));

    scanner
        .verified_height
        .store(155, std::sync::atomic::Ordering::Relaxed);
    scanner
        .insert_discovered_swap(DiscoveredTruSwap {
            txid: "ab".repeat(32),
            vout: 0,
            block_height: 150,
            confirmations: 6,
            is_safe: true,
            amount_atoms: 100_000_000,
            amount_tru: 1.0,
            hash160_hex: hash_hex.clone(),
            timelock: now + 60,
            hours_remaining: 0.0,
            is_spent: false,
            spent_by_txid: None,
            status: SwapStatus::Active,
            raw_script: hex::encode(build_canonical_htlc_script(&h160, &our_pk, &[2u8; 33], now + 60)),
            secret_hex: None,
        })
        .await;

    let res = TruValidator::validate_seller_lock(
        &engine.ctx.vault,
        &engine.ctx.block_scanner,
        h160,
        100_000_000,
        min_before,
    )
    .await;
    assert!(
        matches!(res, Err(ref e) if e.contains("Timelock expired or too short")),
        "expected short timelock rejection before counterchain claim, got: {:?}",
        res
    );

    // Once secret is already public on Base/Solana, claiming TRU leaks nothing new so min_timelock relaxes to 0
    engine.ctx.orderbook.register_secret(&hash_hex, &hex::encode(secret)).await;
    assert_eq!(safe_claim_min_timelock(&engine.ctx.orderbook, &hash_hex).await, 0);

    let res_after = TruValidator::validate_seller_lock(
        &engine.ctx.vault,
        &engine.ctx.block_scanner,
        h160,
        100_000_000,
        0,
    )
    .await;
    assert!(res_after.is_ok(), "expected claim allowed once secret is public: {:?}", res_after);

    // P0-2 regression: a 1-atom 10-conf decoy HTLC must NOT satisfy ConfirmationGuard for a 1-conf real lock!
    let secret2 = [0x99u8; 32];
    let h160_2 = hash160(&secret2);
    let hash_hex_2 = hex::encode(h160_2);
    scanner
        .insert_discovered_swap(DiscoveredTruSwap {
            txid: "11".repeat(32),
            vout: 0,
            block_height: 140,
            confirmations: 16,
            is_safe: true,
            amount_atoms: 1,
            amount_tru: 0.00000001,
            hash160_hex: hash_hex_2.clone(),
            timelock: now + 7200,
            hours_remaining: 2.0,
            is_spent: false,
            spent_by_txid: None,
            status: SwapStatus::Active,
            raw_script: hex::encode(build_canonical_htlc_script(&h160_2, &our_pk, &[2u8; 33], now + 7200)),
            secret_hex: None,
        })
        .await;
    scanner
        .insert_discovered_swap(DiscoveredTruSwap {
            txid: "22".repeat(32),
            vout: 0,
            block_height: 155,
            confirmations: 1,
            is_safe: false,
            amount_atoms: 100_000_000,
            amount_tru: 1.0,
            hash160_hex: hash_hex_2.clone(),
            timelock: now + 7200,
            hours_remaining: 2.0,
            is_spent: false,
            spent_by_txid: None,
            status: SwapStatus::Active,
            raw_script: hex::encode(build_canonical_htlc_script(&h160_2, &our_pk, &[2u8; 33], now + 7200)),
            secret_hex: None,
        })
        .await;
    let (safe_2, confs_2) = TruValidator::validated_seller_swap_safety(
        &engine.ctx.vault,
        &engine.ctx.block_scanner,
        h160_2,
        100_000_000,
    )
    .await;
    assert!(!safe_2 && confs_2 == 1, "1-atom decoy must not inflate validated safety: safe={} confs={}", safe_2, confs_2);
    let val_2 = TruValidator::validate_seller_lock(
        &engine.ctx.vault,
        &engine.ctx.block_scanner,
        h160_2,
        100_000_000,
        0,
    )
    .await;
    assert!(val_2.is_err(), "1-conf real lock must not pass 6-conf validate_seller_lock despite 1-atom decoy");

    // P0-1 regression: handle_swap_detected with near-expiry timelock must NEVER self-deadlock ctx.vault
    let mut seller_rec = crate::wallet::keystore::SwapRecord {
        hash160: h160_2,
        swap_id: [0u8; 32],
        secret: secret2,
        tru_atoms: 100_000_000,
        usdc_atomic: 1_000_000,
        direction: 1,
        step: 3,
        status: 0,
        timelock: now + 3600,
        beneficiary: String::new(),
        created_at: now as u64,
        account_index: 0,
    };
    let our_base = {
        let mut v = engine.ctx.vault.lock().await;
        let addr = v.get_base_address().unwrap();
        seller_rec.beneficiary = addr.clone();
        v.save_records(&[seller_rec]).unwrap();
        addr
    };
    let detected_order = crate::chains::evm::BaseSwapOrder {
        swap_id: format!("0x{}", "cc".repeat(32)),
        sender: "0x1111111111111111111111111111111111111111".to_string(),
        beneficiary: our_base,
        token: "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913".to_string(),
        amount_usdc: 1.0,
        hash160: h160_2,
        timelock: now + 60, // <= now + 1800 triggers is_tru_secret_already_public_with_pubkeys path!
        claimed: false,
        refunded: false,
        tx_hash: None,
    };
    let res_no_deadlock = tokio::time::timeout(
        std::time::Duration::from_secs(3),
        engine.handle_base_swap_detected(&detected_order),
    )
    .await;
    assert!(res_no_deadlock.is_ok(), "handle_base_swap_detected deadlocked ctx.vault!");

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[tokio::test]
async fn test_v77_relay_domain_separation_blocks_cross_network_signature_replay() {
    let mainnet_cfg = Config {
        is_testnet: false,
        ..Config::default()
    };
    let p2p = Arc::new(crate::tru_p2p::client::TruP2PNode::new_with_data_dir(vec![], None));
    let ctx = RelayServerContext {
        orderbook: HotOrderbookState::new(),
        guard: ConnectionGuard::new(100),
        utxo_guard: UtxoGuard::new(),
        base_watcher: BaseWatcher::new(&mainnet_cfg),
        solana_watcher: SolanaWatcher::new(&mainnet_cfg),
        mode_str: "Test".to_string(),
        block_scanner: Arc::new(BlockScanner::new(p2p, Arc::new(crate::swap::Orderbook::new()))),
    };

    let main_dom = ctx.relay_domain();
    let test_dom = default_relay_domain(true);
    assert_ne!(main_dom, test_dom);

    let secp = secp256k1::Secp256k1::new();
    let base_sk = [0x31u8; 32];
    let eth_addr = pubkey_to_eth_address(&secp256k1::PublicKey::from_secret_key(
        &secp,
        &secp256k1::SecretKey::from_slice(&base_sk).unwrap(),
    ));
    let sol_sk = [0x41u8; 32];
    let sol_addr = base58_encode(ed25519_dalek::SigningKey::from_bytes(&sol_sk).verifying_key().as_bytes());
    let tru_kp = crate::core::keys::generate_keypair();
    let h160 = "12".repeat(20);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();

    let mk_base_submit = |dom: &str| {
        let msg = canonical_order_message("ord_base_1", "BUY_TRU", "base", 5.0, 25.0, &h160, 1_900_000_000, &tru_kp.address, &eth_addr, dom);
        SignedOrderPayload {
            order_id: "ord_base_1".into(),
            side: RelayOrderSide::BuyTru,
            amount_tru: 5.0,
            amount_usdc: 25.0,
            hash160_hex: h160.clone(),
            timelock: 1_900_000_000,
            maker_tru_address: tru_kp.address.clone(),
            maker_tru_pubkey: Some(hex::encode(tru_kp.pub_key)),
            maker_base_address: eth_addr.clone(),
            maker_solana_address: None,
            chain: "base".into(),
            created_at: None,
            signature_base: sign_personal_message(&msg, &base_sk).unwrap(),
            signature_solana: None,
            signature_tru: Some(sign_tru_message(&msg, &tru_kp.priv_key).unwrap()),
        }
    };
    assert!(verify_order_signature(&mk_base_submit(&main_dom), false, &h160, &main_dom).is_ok());
    assert!(verify_order_signature(&mk_base_submit(&test_dom), false, &h160, &main_dom).is_err());

    let mk_sol_submit = |dom: &str| {
        let msg = canonical_order_message("ord_sol_1", "BUY_TRU", "solana", 5.0, 25.0, &h160, 1_900_000_000, &tru_kp.address, &sol_addr, dom);
        SignedOrderPayload {
            order_id: "ord_sol_1".into(),
            side: RelayOrderSide::BuyTru,
            amount_tru: 5.0,
            amount_usdc: 25.0,
            hash160_hex: h160.clone(),
            timelock: 1_900_000_000,
            maker_tru_address: tru_kp.address.clone(),
            maker_tru_pubkey: Some(hex::encode(tru_kp.pub_key)),
            maker_base_address: String::new(),
            maker_solana_address: Some(sol_addr.clone()),
            chain: "solana".into(),
            created_at: None,
            signature_base: String::new(),
            signature_solana: Some(sign_solana_message(&msg, &sol_sk).unwrap()),
            signature_tru: Some(sign_tru_message(&msg, &tru_kp.priv_key).unwrap()),
        }
    };
    assert!(verify_order_signature(&mk_sol_submit(&main_dom), true, &h160, &main_dom).is_ok());
    assert!(verify_order_signature(&mk_sol_submit(&test_dom), true, &h160, &main_dom).is_err());

    let base_order = RelayOrder {
        order_id: "ord_base_1".into(),
        side: RelayOrderSide::BuyTru,
        amount_tru: 5.0,
        amount_usdc: 25.0,
        price: 5.0,
        hash160_hex: h160.clone(),
        timelock: 1_900_000_000,
        maker_base_address: eth_addr.clone(),
        maker_solana_address: None,
        chain: "base".into(),
        maker_tru_address: tru_kp.address.clone(),
        maker_tru_pubkey: Some(hex::encode(tru_kp.pub_key)),
        is_matched: false,
        created_at: now,
    };
    let take_base_bad = canonical_take_message("ord_base_1", &eth_addr, &tru_kp.address, &test_dom);
    let take_base_ok = canonical_take_message("ord_base_1", &eth_addr, &tru_kp.address, &main_dom);
    let mk_take_base = |msg: &str| TakeOrderPayload {
        order_id: "ord_base_1".into(),
        taker_base_address: eth_addr.clone(),
        taker_solana_address: None,
        chain: "base".into(),
        taker_tru_address: tru_kp.address.clone(),
        taker_tru_pubkey: Some(hex::encode(tru_kp.pub_key)),
        signature_base: Some(sign_personal_message(msg, &base_sk).unwrap()),
        signature_solana: None,
        signature_tru: Some(sign_tru_message(msg, &tru_kp.priv_key).unwrap()),
    };
    assert!(verify_taker_signature(&base_order, &mk_take_base(&take_base_ok), &tru_kp.address, &main_dom).is_ok());
    assert!(verify_taker_signature(&base_order, &mk_take_base(&take_base_bad), &tru_kp.address, &main_dom).is_err());

    let sol_order = RelayOrder {
        chain: "solana".into(),
        maker_base_address: String::new(),
        maker_solana_address: Some(sol_addr.clone()),
        ..base_order.clone()
    };
    let take_sol_ok = canonical_take_message_solana("ord_base_1", &sol_addr, &tru_kp.address, &main_dom);
    let take_sol_bad = canonical_take_message_solana("ord_base_1", &sol_addr, &tru_kp.address, &test_dom);
    let mk_take_sol = |msg: &str| TakeOrderPayload {
        order_id: "ord_base_1".into(),
        taker_base_address: String::new(),
        taker_solana_address: Some(sol_addr.clone()),
        chain: "solana".into(),
        taker_tru_address: tru_kp.address.clone(),
        taker_tru_pubkey: Some(hex::encode(tru_kp.pub_key)),
        signature_base: None,
        signature_solana: Some(sign_solana_message(msg, &sol_sk).unwrap()),
        signature_tru: Some(sign_tru_message(msg, &tru_kp.priv_key).unwrap()),
    };
    assert!(verify_taker_signature(&sol_order, &mk_take_sol(&take_sol_ok), &tru_kp.address, &main_dom).is_ok());
    assert!(verify_taker_signature(&sol_order, &mk_take_sol(&take_sol_bad), &tru_kp.address, &main_dom).is_err());

    ctx.orderbook.add_order(base_order).await;
    let cancel_bad = canonical_cancel_message("ord_base_1", &eth_addr, &test_dom);
    let mk_cancel = |msg: &str| SignedCancelPayload {
        order_id: "ord_base_1".into(),
        maker_base_address: eth_addr.clone(),
        maker_solana_address: None,
        chain: "base".into(),
        signature_base: sign_personal_message(msg, &base_sk).unwrap(),
        signature_solana: None,
        maker_tru_address: Some(tru_kp.address.clone()),
        signature_tru: None,
    };
    assert!(handle_cancel_order(&ctx, mk_cancel(&cancel_bad)).await.is_err());
    let cancel_ok = canonical_cancel_message("ord_base_1", &eth_addr, &main_dom);
    assert!(handle_cancel_order(&ctx, mk_cancel(&cancel_ok)).await.is_ok());

    let mk_hb = |dom: &str| {
        let msg = canonical_heartbeat_message(now, Some(&eth_addr), None, None, dom);
        HeartbeatPayload {
            maker_base_address: Some(eth_addr.clone()),
            maker_solana_address: None,
            maker_tru_address: None,
            timestamp: Some(now),
            signature_base: Some(sign_personal_message(&msg, &base_sk).unwrap()),
            signature_solana: None,
            signature_tru: None,
        }
    };
    assert!(handle_heartbeat(&ctx, 1, &mk_hb(&test_dom)).await.is_err());
    assert!(handle_heartbeat(&ctx, 1, &mk_hb(&main_dom)).await.is_ok());
}

#[tokio::test]
async fn test_seller_timelock_zero_recovers_from_scanner() {
    let (engine, p2p, temp_dir) = build_v74_engine("v77_seller_tl_rec");
    let scanner = Arc::new(BlockScanner::new(p2p, engine.ctx.orderbook.clone()));
    *engine.ctx.block_scanner.write().await = Some(scanner.clone());

    let our_pk = {
        let mut v = engine.ctx.vault.lock().await;
        v.get_account_tru_pubkey(0).unwrap()
    };

    let secret = [0x71u8; 32];
    let h160 = hash160(&secret);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as u32;
    let recovered_tl = now + 7200;

    scanner
        .insert_discovered_swap(DiscoveredTruSwap {
            txid: "cd".repeat(32),
            vout: 0,
            block_height: 200,
            confirmations: 6,
            is_safe: true,
            amount_atoms: 100_000_000,
            amount_tru: 1.0,
            hash160_hex: hex::encode(h160),
            timelock: recovered_tl,
            hours_remaining: 2.0,
            is_spent: false,
            spent_by_txid: None,
            status: SwapStatus::Active,
            raw_script: hex::encode(build_canonical_htlc_script(
                &h160,
                &[0x02u8; 33],
                &our_pk,
                recovered_tl,
            )),
            secret_hex: None,
        })
        .await;

    {
        let mut v = engine.ctx.vault.lock().await;
        v.save_records(&[crate::wallet::keystore::SwapRecord {
            swap_id: [0u8; 32],
            secret,
            hash160: h160,
            direction: 1,
            step: 3,
            status: 0,
            tru_atoms: 100_000_000,
            usdc_atomic: 1_000_000,
            timelock: 0,
            created_at: now as u64,
            beneficiary: "0x1111111111111111111111111111111111111111".to_string(),
            account_index: 0,
        }])
        .unwrap();
    }

    engine.sweep_expired_refunds().await;

    {
        let v = engine.ctx.vault.lock().await;
        let recs = v.load_records().unwrap();
        let rec = recs.iter().find(|r| r.hash160 == h160).unwrap();
        assert_eq!(rec.timelock, recovered_tl);
        assert_eq!(rec.status, 0);
    }

    let _ = std::fs::remove_dir_all(&temp_dir);
}
