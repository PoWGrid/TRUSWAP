use std::collections::HashMap;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::{broadcast, Mutex, RwLock};

use crate::core::keys::{base58_encode, generate_keypair, hash160};
use crate::relay::client::handler::text::handle_text_frame;
use crate::relay::client::sync_backups::{
    apply_backup_snapshot_to_engine, collect_dirty_backup_messages,
};
use crate::relay::crypto::{
    canonical_take_message, canonical_take_message_solana, default_relay_domain,
    pubkey_to_eth_address, sign_personal_message, sign_solana_message, sign_tru_message,
};
use crate::relay::protocol::{ClientMessage, RelayBroadcastEvent, RelayOrder, RelayOrderSide};
use crate::swap::matching::RelayMatchStatus;
use crate::swap::orderbook::{OrderSide, Orderbook, UnifiedOrder};
use crate::swap::tru::lock::TruLock;
use crate::wallet::keystore::storage::{deserialize_payload, serialize_payload};
use crate::wallet::keystore::{EncryptedVault, SwapRecord};

use super::tests_v74::{build_v74_engine, mk_rec};

#[test]
fn test_v78_vault_v8_rejected_and_v9_counterparty_pubkey_roundtrip() {
    let temp_dir = std::env::temp_dir().join(format!("truswap_v78_v8_v9_{}", rand::random::<u64>()));
    let mut vault = EncryptedVault::open(&temp_dir).expect("open vault");
    let _ = vault.get_or_create_wallet().expect("init wallet");
    let cp_kp = generate_keypair();
    let cp_pk = hex::encode(cp_kp.pub_key);
    let h160 = [0x42u8; 20];

    let rec = SwapRecord {
        swap_id: [0x11u8; 32],
        secret: [0u8; 32],
        hash160: h160,
        direction: 1,
        step: 2,
        status: 0,
        tru_atoms: 500_000_000,
        usdc_atomic: 25_000_000,
        timelock: 1_900_000_000,
        created_at: 1_800_000_000,
        beneficiary: "4Ss5JMkXAD9Z7cktFEdrqeMuT6jGMF1pVozTyPHZ6zT4".to_string(),
        account_index: 1,
    };

    // 1. Legacy v8 payload (version byte 0x08) must be strictly rejected in v1.3.0
    let mut v8_buf = serialize_payload(vault.wallet.as_ref(), std::slice::from_ref(&rec), &HashMap::new());
    assert_eq!(v8_buf[0], 0x09);
    v8_buf[0] = 0x08;
    assert!(
        deserialize_payload(&v8_buf).is_err(),
        "legacy v8 payload must be rejected by strict v1.3.0 parser"
    );

    // 2. Reject invalid pubkey before mutating vault
    assert!(vault.set_counterparty_pubkey(h160, "deadbeef").is_err());
    assert!(vault.get_counterparty_pubkey(&h160).is_none());

    // 3. Valid v9 persistence across close & reopen
    vault.save_records(&[rec]).expect("save records");
    vault.set_counterparty_pubkey(h160, &cp_pk).expect("save cp pubkey");

    let reopened = EncryptedVault::open(&temp_dir).expect("reopen v9 vault");
    assert_eq!(reopened.get_counterparty_pubkey(&h160), Some(cp_pk));
    assert_eq!(reopened.load_records().unwrap()[0].account_index, 1);

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[tokio::test]
async fn test_v78_e2e_solana_bid_order_removed_race_and_full_restart_multi_account() {
    let (maker_engine, _maker_p2p, maker_dir) = build_v74_engine("v78_maker_sol_bid");
    let (taker_engine_raw, _taker_p2p, taker_dir) = build_v74_engine("v78_taker_sol_bid");
    let taker_engine = Arc::new(taker_engine_raw);

    let (buyer_pk_bytes, buyer_tru_addr, buyer_sol_addr) = {
        let mut v = maker_engine.ctx.vault.lock().await;
        let (_, addr, pk) = v.get_account_tru_key(0).unwrap();
        let (_, sol) = v.get_account_solana_key(0).unwrap();
        (pk, addr, sol)
    };
    let buyer_pk_hex = hex::encode(buyer_pk_bytes);

    // Taker creates account 1, holds Seller swap on account_index = 1, then switches active UI account to 0
    let (seller_pk_bytes, seller_tru_priv, seller_tru_addr, seller_sol_priv, seller_sol_addr) = {
        let mut v = taker_engine.ctx.vault.lock().await;
        let acc1 = v.create_account(Some("Seller Alt".into())).expect("create acc1");
        assert_eq!(acc1.index, 1);
        let (t_priv, t_addr, t_pk) = v.get_account_tru_key(1).unwrap();
        let (s_priv, s_addr) = v.get_account_solana_key(1).unwrap();
        v.switch_account(0).expect("switch back to acc 0");
        (t_pk, t_priv, t_addr, s_priv, s_addr)
    };

    let secret = [0x51u8; 32];
    let h160 = hash160(&secret);
    let hash_hex = hex::encode(h160);
    let order_id = "1e12acba7323578f8cfb4a779eb0a04822db88f759531d4df3a647329e55bad6".to_string();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();

    let (ui_tx, _) = broadcast::channel(16);
    let pending_orders = Arc::new(RwLock::new(HashMap::new()));

    // 1. Relay broadcasts OrderAdded for Solana BuyTru order
    let added_evt = RelayBroadcastEvent::OrderAdded(RelayOrder {
        order_id: order_id.clone(),
        side: RelayOrderSide::BuyTru,
        amount_tru: 5.0,
        amount_usdc: 25.0,
        price: 5.0,
        hash160_hex: hash_hex.clone(),
        timelock: (now + 86400) as u32,
        maker_base_address: String::new(),
        maker_solana_address: Some(buyer_sol_addr.clone()),
        chain: "solana".to_string(),
        maker_tru_address: buyer_tru_addr.clone(),
        maker_tru_pubkey: Some(buyer_pk_hex.clone()),
        is_matched: false,
        created_at: now,
    });
    handle_text_frame(
        &serde_json::to_string(&added_evt).unwrap(),
        &taker_engine.orderbook,
        &taker_engine,
        &taker_engine.ctx.tui,
        &ui_tx,
        &pending_orders,
    )
    .await;

    // 2. Taker (account_index = 1) accepts the BID order and persists record + maker pubkey
    {
        let mut v = taker_engine.ctx.vault.lock().await;
        v.save_records(&[SwapRecord {
            swap_id: [0x1eu8; 32],
            secret: [0u8; 32],
            hash160: h160,
            direction: 1,
            step: 2,
            status: 0,
            tru_atoms: 500_000_000,
            usdc_atomic: 25_000_000,
            timelock: (now + 14400) as u32,
            created_at: now,
            beneficiary: seller_sol_addr.clone(),
            account_index: 1,
        }])
        .unwrap();
        v.set_counterparty_pubkey(h160, &buyer_pk_hex).unwrap();
    }
    taker_engine.orderbook.set_maker_pubkey(&hash_hex, &buyer_pk_hex).await;
    taker_engine.orderbook.set_taker_pubkey(&hash_hex, &hex::encode(seller_pk_bytes)).await;
    taker_engine.orderbook.mark_matched(&order_id).await;

    // 3. Relay broadcasts OrderMatched followed quickly by OrderRemoved("Swap locked or settled on-chain")
    let dom = default_relay_domain(false);
    let take_msg = canonical_take_message_solana(&order_id, &seller_sol_addr, &seller_tru_addr, &dom);
    let matched_evt = RelayBroadcastEvent::OrderMatched {
        order_id: order_id.clone(),
        taker_base: String::new(),
        taker_solana: Some(seller_sol_addr.clone()),
        chain: "solana".to_string(),
        taker_tru: seller_tru_addr.clone(),
        taker_tru_pubkey: Some(hex::encode(seller_pk_bytes)),
        signature_base: None,
        signature_solana: Some(sign_solana_message(&take_msg, &seller_sol_priv).unwrap()),
        signature_tru: Some(sign_tru_message(&take_msg, &seller_tru_priv).unwrap()),
    };
    handle_text_frame(
        &serde_json::to_string(&matched_evt).unwrap(),
        &taker_engine.orderbook,
        &taker_engine,
        &taker_engine.ctx.tui,
        &ui_tx,
        &pending_orders,
    )
    .await;

    let removed_evt = RelayBroadcastEvent::OrderRemoved {
        order_id: order_id.clone(),
        reason: "Swap locked or settled on-chain".to_string(),
    };
    handle_text_frame(
        &serde_json::to_string(&removed_evt).unwrap(),
        &taker_engine.orderbook,
        &taker_engine,
        &taker_engine.ctx.tui,
        &ui_tx,
        &pending_orders,
    )
    .await;

    // Must not appear in active book, yet claim pubkey MUST still resolve to Buyer (never own Seller pk)
    assert!(taker_engine.orderbook.get_active_orders().await.is_empty());
    assert_eq!(
        taker_engine
            .orderbook
            .get_counterparty_claim_pubkey(&hash_hex, Some(&seller_pk_bytes))
            .await,
        Some(buyer_pk_hex.clone())
    );

    // 4. Simulate full daemon restart: fresh empty Orderbook + reopened Vault from disk (while active UI account is 0)
    drop(taker_engine);
    let mut restarted_vault = EncryptedVault::open(&taker_dir).expect("reopen taker vault");
    assert_eq!(restarted_vault.get_active_account_index(), 0);
    let (_, _, restarted_acc1_pk) = restarted_vault.get_account_tru_key(1).unwrap();
    assert_eq!(restarted_acc1_pk, seller_pk_bytes);
    assert_eq!(
        restarted_vault.get_counterparty_pubkey(&h160),
        Some(buyer_pk_hex.clone())
    );
    let restarted_vault_arc = Arc::new(Mutex::new(restarted_vault));
    let empty_orderbook = Arc::new(Orderbook::new());

    // Exact production TruLock resolver must still resolve Buyer's claim pubkey for account 1 from disk!
    assert_eq!(
        TruLock::resolve_claim_pubkey(
            &restarted_vault_arc,
            &empty_orderbook,
            h160,
            Some(&restarted_acc1_pk),
        )
        .await,
        Some(buyer_pk_hex)
    );

    let _ = std::fs::remove_dir_all(&maker_dir);
    let _ = std::fs::remove_dir_all(&taker_dir);
}

#[tokio::test]
async fn test_v78_e2e_all_four_directions_persist_counterparty_pubkey_across_restart() {
    let (engine_raw, _p2p, temp_dir) = build_v74_engine("v78_all_four");
    let engine = Arc::new(engine_raw);
    let (ui_tx, _) = broadcast::channel(16);
    let pending_orders = Arc::new(RwLock::new(HashMap::new()));
    let dom = default_relay_domain(false);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();

    // Synthetic remote counterparty keys
    let secp = secp256k1::Secp256k1::new();
    let buyer_tru_kp = generate_keypair();
    let buyer_pk_hex = hex::encode(buyer_tru_kp.pub_key);
    let buyer_base_sk = [0x61u8; 32];
    let buyer_base_addr = pubkey_to_eth_address(&secp256k1::PublicKey::from_secret_key(
        &secp,
        &secp256k1::SecretKey::from_slice(&buyer_base_sk).unwrap(),
    ));
    let buyer_sol_sk = [0x62u8; 32];
    let buyer_sol_addr = base58_encode(
        ed25519_dalek::SigningKey::from_bytes(&buyer_sol_sk)
            .verifying_key()
            .as_bytes(),
    );

    let own_tru_pk = {
        let mut v = engine.ctx.vault.lock().await;
        v.get_account_tru_pubkey(0).unwrap()
    };

    // Prepare 4 independent swaps (Base ASK, Solana ASK, Base BID, Solana BID)
    let h_base_ask = hash160(&[0x71u8; 32]);
    let h_sol_ask = hash160(&[0x72u8; 32]);
    let h_base_bid = hash160(&[0x73u8; 32]);
    let h_sol_bid = hash160(&[0x74u8; 32]);

    let id_base_ask = hex::encode([0x81u8; 32]);
    let id_sol_ask = hex::encode([0x82u8; 32]);
    let id_base_bid = hex::encode([0x83u8; 32]);
    let id_sol_bid = hex::encode([0x84u8; 32]);

    {
        let mut v = engine.ctx.vault.lock().await;
        let mut r_base_ask = mk_rec(h_base_ask, [0x71u8; 32], 1, 1, 10_000_000, (now + 14400) as u32, "chain:base");
        r_base_ask.swap_id = [0x81u8; 32];
        let mut r_sol_ask = mk_rec(h_sol_ask, [0x72u8; 32], 1, 1, 10_000_000, (now + 14400) as u32, "chain:solana");
        r_sol_ask.swap_id = [0x82u8; 32];
        let mut r_base_bid = mk_rec(h_base_bid, [0u8; 32], 1, 2, 10_000_000, (now + 14400) as u32, "0x0000000000000000000000000000000000000001");
        r_base_bid.swap_id = [0x83u8; 32];
        let mut r_sol_bid = mk_rec(h_sol_bid, [0u8; 32], 1, 2, 10_000_000, (now + 14400) as u32, "11111111111111111111111111111112");
        r_sol_bid.swap_id = [0x84u8; 32];
        v.save_records(&[r_base_ask, r_sol_ask, r_base_bid, r_sol_bid]).unwrap();
    }

    // 1. Base ASK via real signed on_order_matched_status
    engine.orderbook.upsert_unified_order(UnifiedOrder {
        id: id_base_ask.clone(),
        side: OrderSide::SellTruForBaseUsdc,
        amount_tru: 1.0,
        amount_usdc: 10.0,
        hash160_hex: hex::encode(h_base_ask),
        timelock: (now + 14400) as u32,
        source_chain: "TRU".into(),
        is_active: true,
        is_matched: false,
        maker_base_address: None,
        maker_solana_address: None,
        maker_tru_pubkey: Some(hex::encode(own_tru_pk)),
        taker_tru_pubkey: None,
        taker_base_address: None,
        taker_solana_address: None,
        counter_chain: Some("base".into()),
        chain: Some("base".into()),
    }).await;
    let msg_ba = canonical_take_message(&id_base_ask, &buyer_base_addr, &buyer_tru_kp.address, &dom);
    let sig_ba = sign_personal_message(&msg_ba, &buyer_base_sk).unwrap();
    let status_ba = engine
        .on_order_matched_status(
            &id_base_ask,
            &buyer_tru_kp.address,
            Some(&buyer_pk_hex),
            &buyer_base_addr,
            None,
            Some(&sig_ba),
            None,
            None,
        )
        .await;
    assert_eq!(status_ba, RelayMatchStatus::MakerStarted);

    // 2. Solana ASK via real signed on_order_matched_status
    engine.orderbook.upsert_unified_order(UnifiedOrder {
        id: id_sol_ask.clone(),
        side: OrderSide::SellTruForBaseUsdc,
        amount_tru: 1.0,
        amount_usdc: 10.0,
        hash160_hex: hex::encode(h_sol_ask),
        timelock: (now + 14400) as u32,
        source_chain: "Solana".into(),
        is_active: true,
        is_matched: false,
        maker_base_address: None,
        maker_solana_address: None,
        maker_tru_pubkey: Some(hex::encode(own_tru_pk)),
        taker_tru_pubkey: None,
        taker_base_address: None,
        taker_solana_address: None,
        counter_chain: Some("solana".into()),
        chain: Some("solana".into()),
    }).await;
    let msg_sa = canonical_take_message_solana(&id_sol_ask, &buyer_sol_addr, &buyer_tru_kp.address, &dom);
    let sig_sa = sign_solana_message(&msg_sa, &buyer_sol_sk).unwrap();
    let status_sa = engine
        .on_order_matched_status(
            &id_sol_ask,
            &buyer_tru_kp.address,
            Some(&buyer_pk_hex),
            "",
            Some(&buyer_sol_addr),
            None,
            Some(&sig_sa),
            None,
        )
        .await;
    assert_eq!(status_sa, RelayMatchStatus::MakerStarted);

    // 3 & 4. Base BID & Solana BID: OrderAdded -> persist cp pubkey -> OrderRemoved("Swap locked or settled on-chain")
    for (oid, h160, chain, m_base, m_sol) in [
        (&id_base_bid, h_base_bid, "base", buyer_base_addr.clone(), None),
        (&id_sol_bid, h_sol_bid, "solana", String::new(), Some(buyer_sol_addr.clone())),
    ] {
        let added = RelayBroadcastEvent::OrderAdded(RelayOrder {
            order_id: oid.clone(),
            side: RelayOrderSide::BuyTru,
            amount_tru: 1.0,
            amount_usdc: 10.0,
            price: 10.0,
            hash160_hex: hex::encode(h160),
            timelock: (now + 86400) as u32,
            maker_base_address: m_base,
            maker_solana_address: m_sol,
            chain: chain.into(),
            maker_tru_address: buyer_tru_kp.address.clone(),
            maker_tru_pubkey: Some(buyer_pk_hex.clone()),
            is_matched: false,
            created_at: now,
        });
        handle_text_frame(
            &serde_json::to_string(&added).unwrap(),
            &engine.orderbook,
            &engine,
            &engine.ctx.tui,
            &ui_tx,
            &pending_orders,
        )
        .await;
        engine
            .ctx
            .vault
            .lock()
            .await
            .set_counterparty_pubkey(h160, &buyer_pk_hex)
            .unwrap();
        let removed = RelayBroadcastEvent::OrderRemoved {
            order_id: oid.clone(),
            reason: "Swap locked or settled on-chain".to_string(),
        };
        handle_text_frame(
            &serde_json::to_string(&removed).unwrap(),
            &engine.orderbook,
            &engine,
            &engine.ctx.tui,
            &ui_tx,
            &pending_orders,
        )
        .await;
        assert_eq!(
            engine
                .orderbook
                .get_counterparty_claim_pubkey(&hex::encode(h160), Some(&own_tru_pk))
                .await,
            Some(buyer_pk_hex.clone())
        );
    }

    // Reopen Vault from disk and verify ALL FOUR directions resolve with an empty Orderbook
    drop(engine);
    let reopened = Arc::new(Mutex::new(EncryptedVault::open(&temp_dir).expect("reopen")));
    let empty_ob = Arc::new(Orderbook::new());
    for h160 in [h_base_ask, h_sol_ask, h_base_bid, h_sol_bid] {
        assert_eq!(
            TruLock::resolve_claim_pubkey(&reopened, &empty_ob, h160, Some(&own_tru_pk)).await,
            Some(buyer_pk_hex.clone()),
            "missing durable counterparty pubkey after restart for {}",
            hex::encode(h160)
        );
    }

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[tokio::test]
async fn test_v78_e2ee_backup_roundtrip_restores_counterparty_pubkey() {
    let (engine_a, _p2p_a, dir_a) = build_v74_engine("v78_bkp_a");
    let (engine_b, _p2p_b, dir_b) = build_v74_engine("v78_bkp_b");

    let (mnemonic, owner_addr, seller_pk) = {
        let mut va = engine_a.ctx.vault.lock().await;
        let exp = va.export_wallet().unwrap();
        let (_, addr, pk) = va.get_account_tru_key(0).unwrap();
        (exp.mnemonic.clone(), addr, pk)
    };
    {
        let mut vb = engine_b.ctx.vault.lock().await;
        vb.set_master_mnemonic(&mnemonic).expect("restore same mnemonic on B");
    }

    let buyer_pk = hex::encode(generate_keypair().pub_key);
    let h160 = [0x99u8; 20];
    let hash_hex = hex::encode(h160);
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();

    {
        let mut va = engine_a.ctx.vault.lock().await;
        let mut rec = mk_rec(h160, [0u8; 32], 1, 2, 25_000_000, (now + 14400) as u32, "4Ss5JMkXAD9Z7cktFEdrqeMuT6jGMF1pVozTyPHZ6zT4");
        rec.swap_id = [0x22u8; 32];
        va.save_records(&[rec]).unwrap();
        va.set_counterparty_pubkey(h160, &buyer_pk).unwrap();
    }

    let mut state = crate::relay::client::sync_backups::BackupSyncState::default();
    let msgs = collect_dirty_backup_messages(&engine_a, &mut state).await;
    assert_eq!(msgs.len(), 1);
    let entry = match &msgs[0] {
        ClientMessage::UpsertSwapBackup(e) => e.clone(),
        other => panic!("unexpected client message: {:?}", other),
    };

    let (ui_tx, _) = broadcast::channel(8);
    let applied = apply_backup_snapshot_to_engine(&owner_addr, &[entry], &engine_b, &ui_tx).await;
    assert_eq!(applied, 1);

    assert_eq!(
        engine_b.ctx.vault.lock().await.get_counterparty_pubkey(&h160),
        Some(buyer_pk.clone())
    );
    assert_eq!(
        engine_b
            .orderbook
            .get_counterparty_claim_pubkey(&hash_hex, Some(&seller_pk))
            .await,
        Some(buyer_pk.clone())
    );

    // Must survive closing and reopening B's vault from disk too
    drop(engine_b);
    let reopened_b = EncryptedVault::open(&dir_b).expect("reopen restored vault B");
    assert_eq!(reopened_b.get_counterparty_pubkey(&h160), Some(buyer_pk));

    let _ = std::fs::remove_dir_all(&dir_a);
    let _ = std::fs::remove_dir_all(&dir_b);
}
