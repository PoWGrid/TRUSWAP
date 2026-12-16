use std::sync::Arc;

use crate::chains::evm::{signer::EvmSigner, BaseSwapOrder};
use crate::chains::solana::SolanaSwapOrder;
use crate::core::script::build_canonical_htlc_script;
use crate::relay::crypto::{
    canonical_take_message, pubkey_to_eth_address, sign_personal_message, sign_tru_message,
};
use crate::swap::matching::OrderMatcher;
use crate::swap::orderbook::{OrderSide, UnifiedOrder};
use crate::tru_p2p::scanner::{BlockScanner, DiscoveredTruSwap, SwapStatus};

use super::tests_v74::{build_v74_engine, mk_rec};

#[tokio::test]
async fn test_v74_detected_syncs_timelock_for_buyer_recovery() {
    let (engine, _p2p, temp_dir) = build_v74_engine("v74_timelock");
    let (base_sk, our_base, our_sol) = {
        let mut v = engine.ctx.vault.lock().await;
        let (sk, b) = v.get_account_base_key(0).unwrap();
        let s = v.get_solana_address().unwrap();
        (sk, b, s)
    };
    let htlc = "0x1111111111111111111111111111111111111111".to_string();
    let usdc = "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913".to_string();
    engine.set_evm_signer(Arc::new(EvmSigner::new(base_sk, 8453, "http://127.0.0.1:1".into(), htlc, usdc.clone()).unwrap())).await;
    let sol_mint = crate::config::SOLANA_MAINNET_USDC.to_string();
    let sol_prog = crate::config::SOLANA_MAINNET_HTLC_DEFAULT.to_string();
    let (bh, sh) = ([0x71u8; 20], [0x72u8; 20]);
    {
        let mut v = engine.ctx.vault.lock().await;
        v.save_records(&[
            mk_rec(bh, [0u8; 32], 2, 2, 10_000_000, 0, "0x3333333333333333333333333333333333333333"),
            mk_rec(sh, [0u8; 32], 2, 2, 10_000_000, 0, "11111111111111111111111111111112"),
        ]).unwrap();
    }
    // Fail-closed check: without initialized SolanaWatcher, detected swaps (incl. Devnet mint) are ignored
    engine.handle_solana_swap_detected(&SolanaSwapOrder {
        swap_id: "cc".repeat(32), sender: our_sol.clone(), receiver: "11111111111111111111111111111112".into(),
        token: crate::config::SOLANA_DEVNET_USDC.to_string(), amount_usdc: 10.0, amount_atomic: 10_000_000, hash160: sh,
        timelock: 1_850_000_000, claimed: false, refunded: false, created_at: 1_700_000_000, tx_signature: None,
    }).await;
    assert_eq!(engine.ctx.vault.lock().await.load_records().unwrap()[1].step, 2);

    let (sol_tx, _sol_rx) = tokio::sync::broadcast::channel(8);
    engine.set_solana_watcher(Arc::new(crate::chains::solana::SolanaWatcher::new(
        crate::chains::types::ChainId::SolanaMainnet,
        "http://127.0.0.1:1".into(),
        sol_prog,
        sol_mint.clone(),
        sol_tx,
    ))).await;
    engine.handle_base_swap_detected(&BaseSwapOrder {
        swap_id: "aa".repeat(32), sender: our_base,
        beneficiary: "0x3333333333333333333333333333333333333333".into(), token: usdc, amount_usdc: 10.0,
        hash160: bh, timelock: 1_850_000_000, claimed: false, refunded: false, tx_hash: None,
    }).await;
    engine.handle_solana_swap_detected(&SolanaSwapOrder {
        swap_id: "bb".repeat(32), sender: our_sol, receiver: "11111111111111111111111111111112".into(),
        token: sol_mint, amount_usdc: 10.0, amount_atomic: 10_000_000, hash160: sh,
        timelock: 1_850_000_000, claimed: false, refunded: false, created_at: 1_700_000_000, tx_signature: None,
    }).await;
    let v = engine.ctx.vault.lock().await;
    let recs = v.load_records().unwrap();
    assert_eq!(recs[0].step, 3);
    assert_eq!(recs[0].timelock, 1_850_000_000);
    assert_eq!(recs[1].step, 3);
    assert_eq!(recs[1].timelock, 1_850_000_000);
    drop(v);
    let _ = std::fs::remove_dir_all(&temp_dir);
}
#[tokio::test]
async fn test_v74_matching_rejects_rematch_and_solana_chain_flip() {
    let (engine, _p2p, temp_dir) = build_v74_engine("v74_matching");
    let secp = secp256k1::Secp256k1::new();
    let t1_base = "0x1212121212121212121212121212121212121212".to_string();
    let t2_sk = [0x62u8; 32];
    let t2_base = pubkey_to_eth_address(&secp256k1::PublicKey::from_secret_key(&secp, &secp256k1::SecretKey::from_slice(&t2_sk).unwrap()));
    let t2_tru = crate::core::keys::generate_keypair();
    let (sell_h, buy_h) = ([0x81u8; 20], [0x82u8; 20]);
    {
        let mut v = engine.ctx.vault.lock().await;
        v.save_records(&[
            mk_rec(sell_h, [0x91u8; 32], 1, 2, 10_000_000, 1_900_000_000, &t1_base),
            mk_rec(buy_h, [0x92u8; 32], 2, 1, 10_000_000, 0, "chain:base"),
        ]).unwrap();
    }
    let sell_id = hex::encode(sell_h);
    let dom = crate::relay::crypto::default_relay_domain(false);
    let sig_t2 = sign_personal_message(&canonical_take_message(&sell_id, &t2_base, &t2_tru.address, &dom), &t2_sk).unwrap();
    assert!(OrderMatcher::process_order_matched(&engine.ctx, &sell_id, &t2_tru.address, Some(&hex::encode(t2_tru.pub_key)), &t2_base, None, Some(&sig_t2), None, None).await.is_none());
    {
        let v = engine.ctx.vault.lock().await;
        assert_eq!(v.load_records().unwrap()[0].beneficiary, t1_base);
    }

    let buy_id = hex::encode(buy_h);
    engine.orderbook.upsert_unified_order(UnifiedOrder {
        id: buy_id.clone(), side: OrderSide::BuyTruWithBaseUsdc, amount_tru: 1.0, amount_usdc: 10.0,
        hash160_hex: buy_id.clone(), timelock: 1_900_000_000, source_chain: "Base".into(),
        is_active: true, is_matched: false, maker_base_address: Some("0x5555555555555555555555555555555555555555".into()),
        maker_solana_address: None, maker_tru_pubkey: None, taker_tru_pubkey: None,
        taker_base_address: None, taker_solana_address: None, counter_chain: Some("base".into()), chain: Some("base".into()),
    }).await;
    let sig_tru = sign_tru_message(&canonical_take_message(&buy_id, &t2_base, &t2_tru.address, &dom), &t2_tru.priv_key).unwrap();
    assert!(OrderMatcher::process_order_matched(&engine.ctx, &buy_id, &t2_tru.address, Some(&hex::encode(t2_tru.pub_key)), &t2_base, Some("11111111111111111111111111111112"), None, None, Some(&sig_tru)).await.is_none());
    let empty_sol = OrderMatcher::process_order_matched(&engine.ctx, &buy_id, &t2_tru.address, Some(&hex::encode(t2_tru.pub_key)), &t2_base, Some(""), None, None, Some(&sig_tru)).await;
    assert!(!empty_sol.unwrap().is_solana);
    let _ = std::fs::remove_dir_all(&temp_dir);
}
#[tokio::test]
async fn test_v74_decoy_spent_tru_htlc_does_not_abort_buyer_swap() {
    let (engine, p2p, temp_dir) = build_v74_engine("v74_decoy_htlc");
    let scanner = Arc::new(BlockScanner::new(p2p, engine.orderbook.clone()));
    engine.set_block_scanner(scanner.clone()).await;

    let our_pk = {
        let mut v = engine.ctx.vault.lock().await;
        v.get_account_tru_pubkey(0).unwrap()
    };
    let (h_decoy, h_owned) = ([0x91u8; 20], [0x92u8; 20]);
    {
        let mut v = engine.ctx.vault.lock().await;
        v.save_records(&[
            mk_rec(h_decoy, [0u8; 32], 2, 2, 10_000_000, 1_900_000_000, "0x3333333333333333333333333333333333333333"),
            mk_rec(h_owned, [0u8; 32], 2, 2, 10_000_000, 1_900_000_000, "0x3333333333333333333333333333333333333333"),
        ]).unwrap();
    }
    let att_pk = [2u8; 33];
    scanner.insert_discovered_swap(DiscoveredTruSwap {
        txid: "aa".repeat(32), vout: 0, block_height: 200, confirmations: 1, is_safe: false,
        amount_atoms: 1, amount_tru: 0.00000001, hash160_hex: hex::encode(h_decoy), timelock: 100,
        hours_remaining: 0.0, is_spent: true, spent_by_txid: Some("bb".repeat(32)),
        status: SwapStatus::Refunded, raw_script: hex::encode(build_canonical_htlc_script(&h_decoy, &att_pk, &[3u8; 33], 100)), secret_hex: None,
    }).await;
    scanner.insert_discovered_swap(DiscoveredTruSwap {
        txid: "cc".repeat(32), vout: 0, block_height: 200, confirmations: 1, is_safe: false,
        amount_atoms: 100_000_000, amount_tru: 1.0, hash160_hex: hex::encode(h_owned), timelock: 100,
        hours_remaining: 0.0, is_spent: true, spent_by_txid: Some("dd".repeat(32)),
        status: SwapStatus::Refunded, raw_script: hex::encode(build_canonical_htlc_script(&h_owned, &our_pk, &[3u8; 33], 100)), secret_hex: None,
    }).await;

    engine.base_pipeline.tick().await;
    let v = engine.ctx.vault.lock().await;
    let recs = v.load_records().unwrap();
    assert_eq!(recs[0].status, 0);
    assert_eq!(recs[0].step, 2);
    assert_eq!(recs[1].status, 2);
    assert_eq!(recs[1].step, 4);
    drop(v);
    let _ = std::fs::remove_dir_all(&temp_dir);
}
#[tokio::test]
async fn test_taker_broadcast_echo_and_observer_return_broadcast_verified() {
    use crate::swap::matching::RelayMatchStatus;

    let (engine, _p2p, temp_dir) = build_v74_engine("v74_broadcast_echo");
    let dom = crate::relay::crypto::default_relay_domain(false);

    // 1. Taker echo when Taker's local wallet record is already at step 2 with our own TRU address
    let (our_base, our_tru, our_pk) = {
        let mut v = engine.ctx.vault.lock().await;
        let b = v.get_base_address().unwrap();
        let t = v.get_address().unwrap();
        let pk = v.get_account_tru_pubkey(0).unwrap();
        let h_echo = [0x95u8; 20];
        v.save_records(&[mk_rec(h_echo, [0u8; 32], 1, 2, 10_000_000, 1_900_000_000, &b)]).unwrap();
        (b, t, pk)
    };
    let echo_id = hex::encode([0x95u8; 20]);
    let sk_bytes: [u8; 32] = {
        let mut v = engine.ctx.vault.lock().await;
        v.get_base_priv_key().unwrap()
    };
    let sig_echo = sign_personal_message(&canonical_take_message(&echo_id, &our_base, &our_tru, &dom), &sk_bytes).unwrap();
    let (status_echo, params_echo) = OrderMatcher::process_order_matched_with_status(
        &engine.ctx,
        &echo_id,
        &our_tru,
        Some(&hex::encode(our_pk)),
        &our_base,
        None,
        Some(&sig_echo),
        None,
        None,
    )
    .await;
    assert_eq!(status_echo, RelayMatchStatus::BroadcastVerified);
    assert!(params_echo.is_none());

    // 2. Third-party observer verifying another taker's valid OrderMatched on an open orderbook item
    let secp = secp256k1::Secp256k1::new();
    let ext_sk = [0x71u8; 32];
    let ext_base = pubkey_to_eth_address(&secp256k1::PublicKey::from_secret_key(&secp, &secp256k1::SecretKey::from_slice(&ext_sk).unwrap()));
    let ext_tru = crate::core::keys::generate_keypair();
    let obs_id = hex::encode([0x96u8; 20]);
    engine.orderbook.upsert_unified_order(UnifiedOrder {
        id: obs_id.clone(),
        side: OrderSide::SellTruForBaseUsdc,
        amount_tru: 1.0,
        amount_usdc: 10.0,
        hash160_hex: obs_id.clone(),
        timelock: 1_900_000_000,
        source_chain: "Base".into(),
        is_active: true,
        is_matched: false,
        maker_base_address: Some("0x4444444444444444444444444444444444444444".into()),
        maker_solana_address: None,
        maker_tru_pubkey: None,
        taker_tru_pubkey: None,
        taker_base_address: None,
        taker_solana_address: None,
        counter_chain: Some("base".into()),
        chain: Some("base".into()),
    }).await;
    let sig_obs = sign_personal_message(&canonical_take_message(&obs_id, &ext_base, &ext_tru.address, &dom), &ext_sk).unwrap();
    let (status_obs, params_obs) = OrderMatcher::process_order_matched_with_status(
        &engine.ctx,
        &obs_id,
        &ext_tru.address,
        Some(&hex::encode(ext_tru.pub_key)),
        &ext_base,
        None,
        Some(&sig_obs),
        None,
        None,
    )
    .await;
    assert_eq!(status_obs, RelayMatchStatus::BroadcastVerified);
    assert!(params_obs.is_none());

    // 3. Open Maker order still rejects self-swap
    let open_h = [0x97u8; 20];
    {
        let mut v = engine.ctx.vault.lock().await;
        v.save_records(&[mk_rec(open_h, [0x11u8; 32], 1, 1, 10_000_000, 1_900_000_000, "")]).unwrap();
    }
    let open_id = hex::encode(open_h);
    let sig_self = sign_personal_message(&canonical_take_message(&open_id, &our_base, &our_tru, &dom), &sk_bytes).unwrap();
    let (status_self, params_self) = OrderMatcher::process_order_matched_with_status(
        &engine.ctx,
        &open_id,
        &our_tru,
        Some(&hex::encode(our_pk)),
        &our_base,
        None,
        Some(&sig_self),
        None,
        None,
    )
    .await;
    assert_eq!(status_self, RelayMatchStatus::Rejected);
    assert!(params_self.is_none());

    let _ = std::fs::remove_dir_all(&temp_dir);
}

