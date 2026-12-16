use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::core::keys::{generate_keypair, hash160};
use crate::core::script::build_canonical_htlc_script;
use crate::relay::crypto::{
    canonical_take_message, default_relay_domain, pubkey_to_eth_address, sign_personal_message,
};
use crate::swap::matching::OrderMatcher;
use crate::tru_p2p::scanner::{BlockScanner, DiscoveredTruSwap, SwapStatus};
use crate::wallet::keystore::SwapRecord;

use super::tests_v74::build_v74_engine;

fn mk_recovery_rec(hash_byte: u8, secret: [u8; 32], direction: u8, step: u8, timelock: u32, created_at: u64) -> SwapRecord {
    SwapRecord {
        swap_id: [hash_byte; 32],
        secret,
        hash160: [hash_byte; 20],
        direction,
        step,
        status: 0,
        tru_atoms: 100_000_000,
        usdc_atomic: 1_000_000,
        timelock,
        created_at,
        beneficiary: String::new(),
        account_index: 0,
    }
}

#[tokio::test]
async fn test_v77_process_order_matched_resets_created_at_for_old_open_order() {
    let (engine, _p2p, temp_dir) = build_v74_engine("v77_match_ts");
    let secret = [0x44u8; 32];
    let h160 = hash160(&secret);
    let mut rec = mk_recovery_rec(0x44, secret, 1, 1, 0, 100);
    rec.hash160 = h160;
    {
        let mut v = engine.ctx.vault.lock().await;
        v.save_records(&[rec.clone()]).unwrap();
    }

    let secp = secp256k1::Secp256k1::new();
    let taker_sk = [0x55u8; 32];
    let taker_base = pubkey_to_eth_address(&secp256k1::PublicKey::from_secret_key(
        &secp,
        &secp256k1::SecretKey::from_slice(&taker_sk).unwrap(),
    ));
    let taker_tru = generate_keypair().address.clone();
    let oid = hex::encode(rec.swap_id);
    let dom = default_relay_domain(false);
    let msg = canonical_take_message(&oid, &taker_base, &taker_tru, &dom);
    let sig_base = sign_personal_message(&msg, &taker_sk).unwrap();

    let matched = OrderMatcher::process_order_matched(
        &engine.ctx,
        &oid,
        &taker_tru,
        None,
        &taker_base,
        None,
        Some(&sig_base),
        None,
        None,
    )
    .await;
    assert!(matched.is_some(), "valid match must succeed");

    let recs = engine.ctx.vault.lock().await.load_records().unwrap();
    let updated = &recs[0];
    assert_eq!(updated.step, 2);
    assert!(
        updated.created_at > 1_700_000_000,
        "created_at must be reset upon matching so old open order does not expire immediately, got {}",
        updated.created_at
    );

    engine.sweep_expired_refunds().await;
    let after_sweep = engine.ctx.vault.lock().await.load_records().unwrap();
    assert_eq!(after_sweep[0].status, 0, "freshly matched swap must stay active on sweep");
    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[tokio::test]
async fn test_v77_sweep_expired_refunds_promotes_step2_onchain_lock_to_step3() {
    let (engine, _p2p, temp_dir) = build_v74_engine("v77_step2_promote");
    let now_sec = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    // Seller (direction=1) owns the TRU lock leg: record_tru_lock_tx must promote step=2 -> step=3.
    let seller_rec = mk_recovery_rec(0x22, [0x11u8; 32], 1, 2, 0, 100);
    let seller_hash = hex::encode(seller_rec.hash160);
    // Buyer (direction=2) owns the counter-chain USDC lock leg: counterparty TRU lock keeps step=2 active within the 30m window.
    let buyer_rec = mk_recovery_rec(0x23, [0x12u8; 32], 2, 2, 0, now_sec.saturating_sub(700));
    let buyer_hash = hex::encode(buyer_rec.hash160);
    {
        let mut v = engine.ctx.vault.lock().await;
        v.save_records(&[seller_rec, buyer_rec]).unwrap();
    }
    engine.ctx.orderbook.record_tru_lock_tx(&seller_hash, &"aa".repeat(32)).await;
    engine.ctx.orderbook.record_tru_lock_tx(&buyer_hash, &"bb".repeat(32)).await;

    engine.sweep_expired_refunds().await;

    let recs = engine.ctx.vault.lock().await.load_records().unwrap();
    let seller = recs.iter().find(|r| r.hash160 == [0x22u8; 20]).unwrap();
    let buyer = recs.iter().find(|r| r.hash160 == [0x23u8; 20]).unwrap();
    assert_eq!(seller.status, 0, "seller step=2 with own TRU lock must NOT be marked expired");
    assert_eq!(seller.step, 3, "seller step=2 with own TRU lock must be promoted to step=3");
    assert_eq!(buyer.status, 0, "buyer step=2 with active counterparty TRU lock must NOT expire at 10m");
    assert_eq!(buyer.step, 2, "buyer step=2 must NOT promote to step=3 on counterparty TRU lock alone");
    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[tokio::test]
async fn test_v77_sweep_expired_refunds_recovers_secret_on_claimed_tru_and_skips_refund() {
    let (engine, p2p, temp_dir) = build_v74_engine("v77_claimed_tru_skip_refund");
    let scanner = Arc::new(BlockScanner::new(p2p, engine.ctx.orderbook.clone()));
    *engine.ctx.block_scanner.write().await = Some(scanner.clone());

    let secret = [0x73u8; 32];
    let h160 = hash160(&secret);
    let hash_hex = hex::encode(h160);
    let secret_hex = hex::encode(secret);

    let mut rec = mk_recovery_rec(0x73, [0u8; 32], 2, 3, 100, 100);
    rec.hash160 = h160;
    {
        let mut v = engine.ctx.vault.lock().await;
        v.save_records(&[rec]).unwrap();
    }

    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as u32;
    scanner
        .insert_discovered_swap(DiscoveredTruSwap {
            txid: "bb".repeat(32),
            vout: 0,
            block_height: 200,
            confirmations: 3,
            is_safe: true,
            amount_atoms: 100_000_000,
            amount_tru: 1.0,
            hash160_hex: hash_hex.clone(),
            timelock: now + 3600,
            hours_remaining: 1.0,
            is_spent: true,
            spent_by_txid: Some("cc".repeat(32)),
            status: SwapStatus::Claimed,
            raw_script: hex::encode(build_canonical_htlc_script(&h160, &[2u8; 33], &[3u8; 33], now + 3600)),
            secret_hex: Some(secret_hex.clone()),
        })
        .await;

    engine.sweep_expired_refunds().await;

    let recs = engine.ctx.vault.lock().await.load_records().unwrap();
    assert_eq!(recs[0].secret, secret, "revealed TRU claim secret must be recovered into vault");
    assert_eq!(recs[0].status, 0, "must NOT mark/auto-refund buyer USDC when TRU HTLC was already claimed");
    assert_eq!(
        engine.ctx.orderbook.get_secret(&hash_hex).await.as_deref(),
        Some(secret_hex.as_str())
    );
    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[tokio::test]
async fn test_v77_abort_stuck_swap_fails_closed_for_active_step3() {
    let (engine, p2p, temp_dir) = build_v74_engine("v77_abort_guard");
    let scanner = Arc::new(BlockScanner::new(p2p, engine.ctx.orderbook.clone()));
    *engine.ctx.block_scanner.write().await = Some(scanner.clone());

    let secret = [0x88u8; 32];
    let h160 = hash160(&secret);
    let hash_hex = hex::encode(h160);
    let mut rec = mk_recovery_rec(0x88, secret, 2, 3, 1_900_000_000, 1_800_000_000);
    rec.hash160 = h160;
    {
        let mut v = engine.ctx.vault.lock().await;
        v.save_records(&[rec]).unwrap();
    }
    engine.ctx.orderbook.record_tru_lock_tx(&hash_hex, &"dd".repeat(32)).await;

    let aborted = engine.abort_stuck_swap(&hash_hex).await;
    assert!(!aborted, "abort_stuck_swap MUST fail closed when step=3 HTLC is active on-chain");

    let recs = engine.ctx.vault.lock().await.load_records().unwrap();
    assert_eq!(recs[0].status, 0);
    assert_eq!(recs[0].secret, secret, "refused abort must preserve secret in vault");
    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[tokio::test]
async fn test_security_c1_h1_placeholder_swap_id_and_claim_isolation() {
    let (engine, _p2p, temp_dir) = build_v74_engine("v78_c1_h1");
    let secret = [0x91u8; 32];
    let h160 = hash160(&secret);
    let hash_hex = hex::encode(h160);
    let placeholder_sid = crate::core::keys::sha256(&secret);
    let real_sid = [0xaa; 32];

    let now_sec = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let expired_tl = now_sec.saturating_sub(120).min(u32::MAX as u64) as u32;
    let mut rec = mk_recovery_rec(0x91, secret, 2, 3, expired_tl, now_sec.saturating_sub(3600));
    rec.hash160 = h160;
    rec.swap_id = placeholder_sid;
    {
        let mut v = engine.ctx.vault.lock().await;
        v.save_records(&[rec]).unwrap();
    }

    // [C-1]: poisoning hash160 or an unrelated swap_id in orderbook MUST NOT suppress buyer recovery
    let fake_sid = hex::encode([0xbb; 32]);
    engine.ctx.orderbook.mark_base_swap_claimed(&fake_sid).await;
    engine.ctx.orderbook.mark_base_swap_claimed(&hash_hex).await;

    // [H-1]: placeholder swap_id (= sha256(secret)) past expiry must NOT mark status=2 when real swap_id unavailable
    engine.sweep_expired_refunds().await;
    let recs = engine.ctx.vault.lock().await.load_records().unwrap();
    assert_eq!(recs[0].status, 0, "placeholder swap_id must not falsely expire record to status=2");

    // P0-3: unconfirmed orderbook swap_id MUST NOT replace r.swap_id during refund sweep
    let unconfirmed_sid = [0xcc; 32];
    engine
        .ctx
        .orderbook
        .record_base_swap_id(&hash_hex, &format!("0x{}", hex::encode(unconfirmed_sid)))
        .await;
    engine.sweep_expired_refunds().await;
    let recs_unconf = engine.ctx.vault.lock().await.load_records().unwrap();
    assert_eq!(recs_unconf[0].swap_id, placeholder_sid, "unconfirmed orderbook swap_id must not overwrite vault record");

    // When orderbook holds a locally confirmed counter-chain swap_id, sweep promotes r.swap_id to real_sid cleanly
    engine
        .ctx
        .orderbook
        .record_confirmed_base_swap_id(&hash_hex, &format!("0x{}", hex::encode(real_sid)))
        .await;
    engine.sweep_expired_refunds().await;
    let recs_after = engine.ctx.vault.lock().await.load_records().unwrap();
    assert_eq!(recs_after[0].swap_id, real_sid, "confirmed orderbook swap_id must replace placeholder");
    assert_eq!(recs_after[0].status, 0);

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[tokio::test]
async fn test_taker_buyer_crash_preimage_reveal_advances_step3_and_placeholder_detected() {
    let (engine, _p2p, temp_dir) = build_v74_engine("v78_taker_crash_step3");
    let secret = [0x92u8; 32];
    let h160 = hash160(&secret);
    let order_id = [0xddu8; 32];
    let mut taker_rec = mk_recovery_rec(0x92, [0u8; 32], 2, 2, 0, 1_800_000_000);
    taker_rec.hash160 = h160;
    taker_rec.swap_id = order_id;
    assert!(super::refund_recovery::is_placeholder_swap_id(&taker_rec));
    assert!(super::orphan_refund::is_placeholder_order_swap_id_for_record(&taker_rec));

    engine.ctx.vault.lock().await.save_records(&[taker_rec]).unwrap();

    // Seller claims USDC after Buyer crashed mid-lock -> preimage revealed sets secret AND advances step=3
    crate::swap::pipelines::base::seller::preimage::handle_preimage_revealed(
        &engine.ctx,
        &hex::encode([0xeeu8; 32]),
        &secret,
    )
    .await;

    let saved = engine.ctx.vault.lock().await.load_records().unwrap();
    assert_eq!(saved[0].secret, secret);
    assert_eq!(saved[0].step, 3, "preimage revelation must advance taker buyer out of step=2 to prevent double-lock");

    let _ = std::fs::remove_dir_all(&temp_dir);
}
