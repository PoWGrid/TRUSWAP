use std::sync::Arc;
use tokio::sync::Mutex;

use serde_json::json;

use crate::chains::solana::rpc::parse_spendable_spl_token_atomic;
use crate::swap::engine::offers::resolve_offer_account;
use crate::swap::engine::SwapEngine;
use crate::swap::orderbook::Orderbook;
use crate::tru_p2p::client::TruP2PNode;
use crate::tui::TuiManager;
use crate::wallet::keystore::{EncryptedVault, SwapRecord};
use crate::wallet::vault::TruLiteClient;

fn build_test_engine(prefix: &str) -> (SwapEngine, std::path::PathBuf) {
    let temp_dir = std::env::temp_dir().join(format!("{}_{}", prefix, rand::random::<u64>()));
    let mut vault_raw = EncryptedVault::open(&temp_dir).expect("open test vault");
    vault_raw.get_or_create_wallet().expect("init test wallet");
    let vault = Arc::new(Mutex::new(vault_raw));
    let p2p = Arc::new(TruP2PNode::new(vec![]));
    let tru_client = Arc::new(TruLiteClient::new(p2p, vault.clone()));
    let orderbook = Arc::new(Orderbook::new());
    let tui = Arc::new(TuiManager::new(
        String::new(),
        String::new(),
        String::new(),
        "test".to_string(),
    ));
    (SwapEngine::new(vault, tru_client, orderbook, tui), temp_dir)
}

fn mk_rec(
    hash_byte: u8,
    secret_byte: u8,
    direction: u8,
    step: u8,
    timelock: u32,
) -> SwapRecord {
    SwapRecord {
        swap_id: [hash_byte; 32],
        secret: [secret_byte; 32],
        hash160: [hash_byte; 20],
        direction,
        step,
        status: 0,
        tru_atoms: 100_000_000,
        usdc_atomic: 1_000_000,
        timelock,
        created_at: 100,
        beneficiary: "0x1111111111111111111111111111111111111111".to_string(),
        account_index: 0,
    }
}

#[tokio::test]
async fn test_v70_resolve_offer_account_fail_closed() {
    let (engine, temp_dir) = build_test_engine("v70_offer_acc");
    {
        let mut v = engine.ctx.vault.lock().await;
        let (pk_opt, _, idx) = resolve_offer_account(&mut v, Some(0)).expect("account 0 resolves");
        assert_eq!(idx, 0);
        let pk = pk_opt.expect("pubkey hex present");
        assert_eq!(pk.len(), 66);

        let (_, _, default_idx) = resolve_offer_account(&mut v, None).expect("default resolves");
        assert_eq!(default_idx, 0);

        let err = resolve_offer_account(&mut v, Some(999)).unwrap_err();
        assert!(err.contains("999"));
    }
    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[tokio::test]
async fn test_v70_sweep_expired_refunds_preserves_step3_buyer_secret() {
    let (engine, temp_dir) = build_test_engine("v70_sweep_step3");
    {
        let mut v = engine.ctx.vault.lock().await;
        let records = vec![
            // step == 2 handshake expired (timelock == 0): must safely close & zeroize
            mk_rec(0x11, 0xAA, 0, 2, 0),
            // step == 3 Buyer USDC lock with timelock == 0 (handshake expired): must stay open & keep secret
            mk_rec(0x22, 0xBB, 0, 3, 0),
            // step == 3 Buyer USDC lock past timelock with no EVM signer: must stay open & keep secret
            mk_rec(0x33, 0xCC, 0, 3, 1_000_000),
        ];
        v.save_records(&records).expect("save records");
    }

    engine.sweep_expired_refunds().await;

    let v = engine.ctx.vault.lock().await;
    let saved = v.load_records().expect("load records");

    let rec_step2 = saved.iter().find(|r| r.hash160 == [0x11; 20]).unwrap();
    assert_eq!(rec_step2.status, 2);
    assert_eq!(rec_step2.step, 4);
    assert_eq!(rec_step2.secret, [0u8; 32]);

    let rec_step3_tl0 = saved.iter().find(|r| r.hash160 == [0x22; 20]).unwrap();
    assert_eq!(rec_step3_tl0.status, 0);
    assert_eq!(rec_step3_tl0.step, 3);
    assert_eq!(rec_step3_tl0.secret, [0xBB; 32]);

    let rec_step3_tl = saved.iter().find(|r| r.hash160 == [0x33; 20]).unwrap();
    assert_eq!(rec_step3_tl.status, 0);
    assert_eq!(rec_step3_tl.step, 3);
    assert_eq!(rec_step3_tl.secret, [0xCC; 32]);

    drop(v);
    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[tokio::test]
async fn test_v70_mark_record_status_and_query_fail_closed() {
    let (engine, temp_dir) = build_test_engine("v70_mark_status");
    {
        let mut v = engine.ctx.vault.lock().await;
        v.save_records(&[
            mk_rec(0x44, 0xDD, 0, 3, 1_900_000_000),
            mk_rec(0x55, 0xEE, 0, 3, 1_900_000_000),
        ])
        .expect("save records");
    }

    let dummy_id = format!("0x{}", "cc".repeat(32));
    assert!(engine
        .query_base_swap_state_for_account(0, &dummy_id)
        .await
        .is_none());
    let probe_rec = mk_rec(0xcc, 0x00, 0, 3, 1_900_000_000);
    assert!(super::refund_recovery::resolve_counterchain_swap_id(
        &engine.ctx,
        &probe_rec,
        false,
        &"cc".repeat(20),
    )
    .await
    .is_none());

    engine.mark_record_status([0x44; 20], 1).await;
    engine.mark_record_status([0x55; 20], 2).await;

    let v = engine.ctx.vault.lock().await;
    let saved = v.load_records().expect("load records");

    let claimed = saved.iter().find(|r| r.hash160 == [0x44; 20]).unwrap();
    assert_eq!(claimed.status, 1);
    assert_eq!(claimed.step, 4);
    assert_eq!(claimed.secret, [0xDD; 32]);

    let refunded = saved.iter().find(|r| r.hash160 == [0x55; 20]).unwrap();
    assert_eq!(refunded.status, 2);
    assert_eq!(refunded.step, 4);
    assert_eq!(refunded.secret, [0u8; 32]);

    drop(v);
    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
fn test_v70_spl_balance_skips_frozen_ata_counts_initialized_secondary() {
    let usdc_mint = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v";
    let accounts = vec![
        json!({
            "account": { "data": { "parsed": { "info": {
                "mint": usdc_mint,
                "state": "frozen",
                "tokenAmount": { "amount": "50000000" }
            }}}}
        }),
        json!({
            "account": { "data": { "parsed": { "info": {
                "mint": usdc_mint,
                "state": "initialized",
                "tokenAmount": { "amount": "12345000" }
            }}}}
        }),
        json!({
            "account": { "data": { "parsed": { "info": {
                "mint": "WrongMint1111111111111111111111111111111111",
                "state": "initialized",
                "tokenAmount": { "amount": "99000000" }
            }}}}
        }),
    ];
    assert_eq!(parse_spendable_spl_token_atomic(&accounts, usdc_mint), 12_345_000);
}
