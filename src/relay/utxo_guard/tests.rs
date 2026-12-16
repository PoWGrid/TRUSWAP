use super::script::*;
use super::types::*;
use crate::tru_p2p::wire::BlockProto;

#[test]
fn test_script_pubkey_to_address_roundtrip() {
    let kp = crate::core::keys::generate_keypair();
    let spk = crate::core::script::tru_address_to_spk(&kp.address).unwrap();
    let derived_addr = script_pubkey_to_tru_address(&spk).unwrap();
    assert_eq!(derived_addr, kp.address);
}

#[test]
fn test_quantum_wots_descriptor_derivation() {
    // Real transaction 14ec11a1... vout 0 from Block 52,696 (69 bytes pure WOTS+)
    let quantum_spk = "512078bdf82aa24d22d83b8d1503ff1784ea4c39c96b4e10b0e7e7c8387912625a94200680696ffe2b4f598b7cd37b1f4c82e36c8e903a6b99650f68ded0b25e29b758bb51";
    let derived = script_pubkey_to_tru_address(quantum_spk).expect("should decode PQ01");
    assert_eq!(
        derived,
        "truq1:512078bdf82aa24d22d83b8d1503ff1784ea4c39c96b4e10b0e7e7c8387912625a94200680696ffe2b4f598b7cd37b1f4c82e36c8e903a6b99650f68ded0b25e29b758bb51:0593e83b603fee39"
    );

    // 104-byte hybrid WOTS+ (PQ01 + ECDSA)
    let hybrid_spk = "512078bdf82aa24d22d83b8d1503ff1784ea4c39c96b4e10b0e7e7c8387912625a94200680696ffe2b4f598b7cd37b1f4c82e36c8e903a6b99650f68ded0b25e29b758bb2102112233445566778899aabbccddeeff00112233445566778899aabbccddeeff00ad51";
    let hybrid_derived = script_pubkey_to_tru_address(hybrid_spk).expect("should decode hybrid PQ01");
    assert!(hybrid_derived.starts_with("truq1:"));
    assert_eq!(hybrid_derived.len(), 231);

    let parsed = crate::core::script::parse_tru_quantum_descriptor(&hybrid_derived).expect("should parse hybrid descriptor");
    assert_eq!(parsed.len(), 104);
    assert_eq!(hex::encode(&parsed), hybrid_spk);
}

fn mk_canonical_cb_pipe(tag_hex: &str, amount_atoms: u64, spk_hex: &str) -> (String, String) {
    let rtx = crate::core::transaction::RawTransaction {
        version: 1,
        inputs: vec![crate::core::transaction::TxInput {
            txid: "00".repeat(32),
            vout: 0,
            script_sig: hex::decode(tag_hex).unwrap(),
            sequence: u32::MAX,
            pub_key: vec![],
        }],
        outputs: vec![crate::core::transaction::TxOutput {
            amount_atoms,
            script_pubkey: hex::decode(spk_hex).unwrap(),
        }],
        lock_time: 0,
        token_metadata: None,
    };
    let txid = rtx.compute_txid();
    let pipe = rtx.to_pipe_string(&txid);
    (txid, pipe)
}

fn mk_canonical_spend_pipe(prev_txid: &str, prev_vout: u32, outs: Vec<(u64, &str)>) -> (String, String) {
    let rtx = crate::core::transaction::RawTransaction {
        version: 1,
        inputs: vec![crate::core::transaction::TxInput {
            txid: prev_txid.to_string(),
            vout: prev_vout,
            script_sig: vec![0xaa, 0xbb],
            sequence: u32::MAX,
            pub_key: vec![],
        }],
        outputs: outs
            .into_iter()
            .map(|(amount_atoms, spk)| crate::core::transaction::TxOutput {
                amount_atoms,
                script_pubkey: hex::decode(spk).unwrap(),
            })
            .collect(),
        lock_time: 0,
        token_metadata: None,
    };
    let txid = rtx.compute_txid();
    let pipe = rtx.to_pipe_string(&txid);
    (txid, pipe)
}

#[tokio::test]
async fn test_utxo_guard_revert_block_on_reorg() {
    let guard = UtxoGuard::new();
    let kp = crate::core::keys::generate_keypair();
    let spk = crate::core::script::tru_address_to_spk(&kp.address).unwrap();
    let (_, tx100) = mk_canonical_cb_pipe("aa10", 5_000_000_000, &spk);

    let blk100 = BlockProto {
        height: 100,
        hash: "00000000000000000001".to_string(),
        header: String::new(),
        transactions: vec![tx100],
        chain_work: 100,
        token_metadata: String::new(),
    };

    guard.apply_block(&blk100, None).await;
    assert_eq!(guard.get_balance(&kp.address).await, 5000000000);
    assert_eq!(
        guard.tip_height.load(std::sync::atomic::Ordering::Relaxed),
        100
    );

    // Revert Block 100 on reorg
    guard.revert_block(&blk100, None).await;
    assert_eq!(guard.get_balance(&kp.address).await, 0);
    assert_eq!(
        guard.tip_height.load(std::sync::atomic::Ordering::Relaxed),
        99
    );
}

#[tokio::test]
async fn test_utxo_guard_rejects_unvalidated_zero_pow_p2p_block() {
    let guard = UtxoGuard::new();
    let kp = crate::core::keys::generate_keypair();
    let spk = crate::core::script::tru_address_to_spk(&kp.address).unwrap();
    let mut pending = std::collections::BTreeMap::new();

    let fake_blk = BlockProto {
        height: 1,
        hash: "11".repeat(32),
        header: "1|0000000000000000000000000000000000000000000000000000000000000000|daca4ceae9b5f0ee1bd30eaa93522666bcf37560b6a7310657eb1f7cac7ec139|1745982428|503382015|1".to_string(),
        transactions: vec![format!("forged_tx|1|0|1|90000000000|{}", spk)],
        chain_work: 1,
        token_metadata: String::new(),
    };

    assert!(!guard.try_enqueue_verified_block(&mut pending, fake_blk, None).await);
    assert_eq!(guard.get_balance(&kp.address).await, 0);
    assert!(pending.is_empty());
}

#[tokio::test]
async fn test_utxo_guard_prunes_cumulative_overallocated_sell_orders() {
    let guard = UtxoGuard::new();
    let ob = crate::relay::state::HotOrderbookState::new();
    let kp_maker = crate::core::keys::generate_keypair();
    let kp_other = crate::core::keys::generate_keypair();
    let maker_spk = crate::core::script::tru_address_to_spk(&kp_maker.address).unwrap();
    let other_spk = crate::core::script::tru_address_to_spk(&kp_other.address).unwrap();

    // Mint 10 TRU (1_000_000_000 atoms) and 5 TRU UTXOs for maker
    let (tx_fund_a_id, tx_fund_a) = mk_canonical_cb_pipe("fa01", 1_000_000_000, &maker_spk);
    let (_, tx_fund_b) = mk_canonical_cb_pipe("fb02", 500_000_000, &maker_spk);
    let blk1 = BlockProto {
        height: 1,
        hash: "h1".to_string(),
        header: String::new(),
        transactions: vec![tx_fund_a, tx_fund_b],
        chain_work: 1,
        token_metadata: String::new(),
    };
    guard.apply_block(&blk1, Some(&ob)).await;

    for (idx, created_at) in [("ord1", 100), ("ord2", 101)] {
        ob.add_order(crate::relay::protocol::RelayOrder {
            order_id: idx.to_string(),
            side: crate::relay::protocol::RelayOrderSide::SellTru,
            amount_tru: 6.0,
            amount_usdc: 30.0,
            price: 5.0,
            hash160_hex: format!("{:0<40}", idx),
            timelock: 1800000000,
            maker_tru_address: kp_maker.address.clone(),
            maker_tru_pubkey: None,
            maker_base_address: "0x1111111111111111111111111111111111111111".to_string(),
            maker_solana_address: None,
            chain: "base".to_string(),
            created_at,
            is_matched: false,
        })
        .await;
    }

    // Maker spends the 10 TRU UTXO at height 102 (after 100-block coinbase maturity), leaving 5 TRU + 3 TRU change = 8 TRU
    let (_, tx_spend) = mk_canonical_spend_pipe(
        &tx_fund_a_id,
        0,
        vec![(300_000_000, &maker_spk), (700_000_000, &other_spk)],
    );
    let blk2 = BlockProto {
        height: 102,
        hash: "h2".to_string(),
        header: String::new(),
        transactions: vec![tx_spend],
        chain_work: 102,
        token_metadata: String::new(),
    };
    guard.apply_block(&blk2, Some(&ob)).await;

    // Remaining balance = 5 TRU (mature tx_fund_b) + 3 TRU (change) = 8 TRU: enough for ord1 (6 TRU), NOT both!
    assert_eq!(guard.get_balance(&kp_maker.address).await, 800_000_000);
    assert_eq!(guard.get_spendable_balance(&kp_maker.address).await, 800_000_000);
    let snap = ob.get_snapshot().await;
    assert_eq!(snap.len(), 1, "Second cumulative SellTru order must be pruned when total exposure exceeds remaining 8 TRU");
    assert_eq!(snap[0].order_id, "ord1");
}

fn make_guard_pow_block(
    height: u32,
    prev_hash: &str,
    transactions: Vec<String>,
    nonce: u64,
    hash: &str,
) -> BlockProto {
    let merkle = crate::tru_p2p::scanner::compute_tru_merkle_root_checked(&transactions)
        .expect("canonical test transactions must produce valid merkle root");
    let ts = 1745982427u32 + height;
    BlockProto {
        hash: hash.to_string(),
        header: format!("1|{}|{}|{}|503382015|{}", prev_hash, merkle, ts, nonce),
        transactions,
        chain_work: height as u64,
        height,
        token_metadata: String::new(),
    }
}

#[tokio::test]
async fn test_utxo_guard_revert_does_not_resurrect_intra_block_spent_utxo() {
    let guard = UtxoGuard::new();
    let kp_a = crate::core::keys::generate_keypair();
    let kp_b = crate::core::keys::generate_keypair();
    let spk_a = crate::core::script::tru_address_to_spk(&kp_a.address).unwrap();
    let spk_b = crate::core::script::tru_address_to_spk(&kp_b.address).unwrap();
    let (tx1_id, tx1) = mk_canonical_cb_pipe("aa", 500_000_000, &spk_a);
    let (_, tx2) = mk_canonical_spend_pipe(&tx1_id, 0, vec![(500_000_000, &spk_b)]);

    let blk1 = BlockProto {
        height: 1,
        hash: "11".repeat(32),
        header: String::new(),
        transactions: vec![tx1, tx2],
        chain_work: 1,
        token_metadata: String::new(),
    };
    guard.apply_block(&blk1, None).await;
    assert_eq!(guard.get_balance(&kp_a.address).await, 0);
    assert_eq!(guard.get_balance(&kp_b.address).await, 500_000_000);

    guard.revert_block(&blk1, None).await;
    assert_eq!(guard.get_balance(&kp_a.address).await, 0, "Reverting intra-block spent output must not resurrect balance for A");
    assert_eq!(guard.get_balance(&kp_b.address).await, 0);
    assert!(guard.utxos.read().await.is_empty());
}

#[tokio::test]
async fn test_utxo_guard_try_enqueue_resolves_fork_reorg_and_reverts_orphaned_balance() {
    let guard = UtxoGuard::new();
    let addr_orphan = crate::core::keys::pkh_to_tru_address(&[0x11u8; 20]);
    let addr_canon = crate::core::keys::pkh_to_tru_address(&[0x22u8; 20]);
    let spk_orphan = crate::core::script::tru_address_to_spk(&addr_orphan).unwrap();
    let spk_canon = crate::core::script::tru_address_to_spk(&addr_canon).unwrap();

    let b1 = make_guard_pow_block(
        1,
        &"00".repeat(32),
        vec![mk_canonical_cb_pipe("10", 100_000_000, &spk_canon).1],
        13808564,
        "ef499ade48a9bf0f2967bacfc06101ec066e4b873e56a6b4ad155e6d28000000",
    );
    let b2_orphan = make_guard_pow_block(
        2,
        &b1.hash,
        vec![mk_canonical_cb_pipe("2a", 900_000_000, &spk_orphan).1],
        12860063,
        "28ac179c532552aa8eb6bc8612e6de2e85b05a8e21581c23d7cb1e7e15000000",
    );
    let b2_canon = make_guard_pow_block(
        2,
        &b1.hash,
        vec![mk_canonical_cb_pipe("2b", 200_000_000, &spk_canon).1],
        28452687,
        "5b3c74fafb6c0511ae7cb5c46c8fdb0fa54a037ecf13559e85cb05902f000000",
    );
    let b3_canon = make_guard_pow_block(
        3,
        &b2_canon.hash,
        vec![mk_canonical_cb_pipe("3b", 300_000_000, &spk_canon).1],
        8370486,
        "df39031f9b632033944159b925443c537e54b18a21b9dd4658cb3e6844000000",
    );

    let mut pending = std::collections::BTreeMap::new();
    // Synthetic block #1 must be rejected by pinned mainnet genesis hash verification
    assert!(
        !guard.try_enqueue_verified_block(&mut pending, b1.clone(), None).await,
        "Non-genesis block #1 must be rejected by pinned genesis check"
    );
    // Seed b1 directly as base tip to exercise multi-block fork/reorg resolution at heights #2..#3
    guard.apply_block(&b1, None).await;
    assert!(guard.try_enqueue_verified_block(&mut pending, b2_orphan.clone(), None).await);
    assert_eq!(guard.get_balance(&addr_orphan).await, 900_000_000);

    // Arrival of b3_canon first then b2_canon (competing fork) must resolve reorg cleanly
    guard.try_enqueue_verified_block(&mut pending, b3_canon.clone(), None).await;
    guard.try_enqueue_verified_block(&mut pending, b2_canon.clone(), None).await;

    assert_eq!(guard.tip_height.load(std::sync::atomic::Ordering::Relaxed), 3);
    assert_eq!(*guard.last_block_hash.read().await, b3_canon.hash);
    assert_eq!(guard.get_balance(&addr_orphan).await, 0, "Orphaned fork balance must be reverted");
    assert_eq!(guard.get_balance(&addr_canon).await, 600_000_000);
}

#[tokio::test]
async fn test_utxo_guard_immature_coinbase_and_matched_first_pruning() {
    let guard = UtxoGuard::new();
    let kp_miner = crate::core::keys::generate_keypair();
    let spk_miner = crate::core::script::tru_address_to_spk(&kp_miner.address).unwrap();
    let (_, tx_cb) = mk_canonical_cb_pipe("cb0100", 5_000_000_000, &spk_miner);

    let blk100 = BlockProto {
        height: 100,
        hash: "h100".into(),
        header: String::new(),
        transactions: vec![tx_cb],
        chain_work: 100,
        token_metadata: String::new(),
    };
    guard.apply_block(&blk100, None).await;

    // At height 100 (and 198), coinbase is immature: raw balance = 50 TRU, spendable = 0
    assert_eq!(guard.get_balance(&kp_miner.address).await, 5_000_000_000);
    assert_eq!(guard.get_spendable_balance(&kp_miner.address).await, 0);
    assert!(guard.verify_tru_balance(&kp_miner.address, 100_000_000).await.is_err());

    guard.tip_height.store(198, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(guard.get_spendable_balance(&kp_miner.address).await, 0);

    // At height 199 (next_h = 200, 200 - 100 == 100 == COINBASE_MATURITY), coinbase becomes mature
    guard.tip_height.store(199, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(guard.get_spendable_balance(&kp_miner.address).await, 5_000_000_000);
    assert!(guard.verify_tru_balance(&kp_miner.address, 100_000_000).await.is_ok());

    // Matched-first pruning test: older unmatched SellTru (created_at=100) + newer matched SellTru (created_at=200)
    let ob = crate::relay::state::HotOrderbookState::new();
    let kp_other = crate::core::keys::generate_keypair();
    let spk_other = crate::core::script::tru_address_to_spk(&kp_other.address).unwrap();
    let (tx_id_1, tx_fund) = mk_canonical_cb_pipe("af01", 1_000_000_000, &spk_miner);
    let blk_fund = BlockProto {
        height: 200,
        hash: "h200".into(),
        header: String::new(),
        transactions: vec![tx_fund],
        chain_work: 200,
        token_metadata: String::new(),
    };
    guard.apply_block(&blk_fund, None).await;
    // Advance tip so all coinbases are mature (total 60 TRU -> spend 53 TRU leaving 7 TRU)
    guard.tip_height.store(350, std::sync::atomic::Ordering::Relaxed);

    // Older unmatched order (6 TRU) + newer matched order (6 TRU)
    ob.add_order(crate::relay::protocol::RelayOrder {
        order_id: "older_unmatched".into(),
        side: crate::relay::protocol::RelayOrderSide::SellTru,
        amount_tru: 6.0,
        amount_usdc: 30.0,
        price: 5.0,
        hash160_hex: "11".repeat(20),
        timelock: 1_900_000_000,
        maker_tru_address: kp_miner.address.clone(),
        maker_tru_pubkey: None,
        maker_base_address: "0x1111111111111111111111111111111111111111".into(),
        maker_solana_address: None,
        chain: "base".into(),
        created_at: 100,
        is_matched: false,
    })
    .await;
    ob.add_order(crate::relay::protocol::RelayOrder {
        order_id: "newer_matched".into(),
        side: crate::relay::protocol::RelayOrderSide::SellTru,
        amount_tru: 6.0,
        amount_usdc: 30.0,
        price: 5.0,
        hash160_hex: "22".repeat(20),
        timelock: 1_900_000_000,
        maker_tru_address: kp_miner.address.clone(),
        maker_tru_pubkey: None,
        maker_base_address: "0x1111111111111111111111111111111111111111".into(),
        maker_solana_address: None,
        chain: "base".into(),
        created_at: 200,
        is_matched: true,
    })
    .await;
    ob.matched_reservations.write().await.insert(
        "newer_matched".into(),
        (std::time::Instant::now(), "0x2222222222222222222222222222222222222222".into(), None, "TTaker".into()),
    );

    // Spend the 50 TRU UTXO and 3 TRU from the 10 TRU UTXO -> leaves 7 TRU (enough for newer_matched only!)
    let (_, tx_spend_big) = mk_canonical_spend_pipe(&tx_id_1, 0, vec![(700_000_000, &spk_miner), (300_000_000, &spk_other)]);
    // Also reduce balances by the 50 TRU UTXO via real spend
    let cb_utxo_key = guard.utxos.read().await.iter().find(|(_, (_, a))| *a == 5_000_000_000).map(|(k, _)| k.clone()).unwrap();
    let cb_txid = cb_utxo_key.split(':').next().unwrap().to_string();
    let (_, tx_spend_50) = mk_canonical_spend_pipe(&cb_txid, 0, vec![(5_000_000_000, &spk_other)]);
    let blk_spend = BlockProto {
        height: 351,
        hash: "h351".into(),
        header: String::new(),
        transactions: vec![tx_spend_50, tx_spend_big],
        chain_work: 351,
        token_metadata: String::new(),
    };
    guard.apply_block(&blk_spend, Some(&ob)).await;

    assert_eq!(guard.get_spendable_balance(&kp_miner.address).await, 700_000_000);
    let orders = ob.orders.read().await;
    assert!(orders.contains_key("newer_matched"), "Matched order must be preserved");
    assert!(
        !orders.contains_key("older_unmatched"),
        "Older unmatched SellTru must be pruned once newer matched reservation consumes available TRU"
    );
}

#[tokio::test]
async fn test_p0_7_decoy_htlc_does_not_confirm_or_lock_unmatched_order_and_p1_4_penalties() {
    let guard = UtxoGuard::new();
    let ob = crate::relay::state::HotOrderbookState::new();
    let kp_maker = crate::core::keys::generate_keypair();
    let kp_taker = crate::core::keys::generate_keypair();
    let kp_att = crate::core::keys::generate_keypair();
    let hash160 = [0x5au8; 20];
    let h160_hex = hex::encode(hash160);

    // Add unmatched SellTru order for 10 TRU
    ob.add_order(crate::relay::protocol::RelayOrder {
        order_id: "ord_decoy_1".into(),
        side: crate::relay::protocol::RelayOrderSide::SellTru,
        amount_tru: 10.0,
        amount_usdc: 50.0,
        price: 5.0,
        hash160_hex: h160_hex.clone(),
        timelock: 1_900_000_000,
        maker_tru_address: kp_maker.address.clone(),
        maker_tru_pubkey: Some(hex::encode(kp_maker.pub_key)),
        maker_base_address: "0x1111111111111111111111111111111111111111".into(),
        maker_solana_address: None,
        chain: "base".into(),
        created_at: 100,
        is_matched: false,
    })
    .await;

    // 1. Broadcast a 1-atom foreign decoy HTLC with the same hash160 on TRU chain
    let decoy_script = hex::encode(crate::core::script::build_canonical_htlc_script(
        &hash160,
        &kp_att.pub_key,
        &kp_att.pub_key,
        1_900_000_000,
    ));
    let (_, tx_decoy) = mk_canonical_cb_pipe("dc01", 1, &decoy_script);
    let blk_decoy = BlockProto {
        height: 400,
        hash: "h400".into(),
        header: String::new(),
        transactions: vec![tx_decoy],
        chain_work: 400,
        token_metadata: String::new(),
    };
    guard.apply_block(&blk_decoy, Some(&ob)).await;

    assert!(
        !ob.is_onchain_confirmed(&h160_hex).await,
        "1-atom decoy HTLC on unmatched order must NEVER mark hash as confirmed on-chain"
    );

    // 2. Match order, then test a 1-atom decoy with right parties (underfunded) -> still rejected
    ob.orders.write().await.get_mut("ord_decoy_1").unwrap().is_matched = true;
    ob.matched_reservations.write().await.insert(
        "ord_decoy_1".into(),
        (
            std::time::Instant::now(),
            "0x2222222222222222222222222222222222222222".into(),
            None,
            kp_taker.address.clone(),
        ),
    );
    let real_script = hex::encode(crate::core::script::build_canonical_htlc_script(
        &hash160,
        &kp_taker.pub_key,
        &kp_maker.pub_key,
        1_900_000_000,
    ));
    let (_, tx_underfunded) = mk_canonical_cb_pipe("dc02", 1, &real_script);
    guard
        .apply_block(
            &BlockProto {
                height: 401,
                hash: "h401".into(),
                header: String::new(),
                transactions: vec![tx_underfunded],
                chain_work: 401,
                token_metadata: String::new(),
            },
            Some(&ob),
        )
        .await;
    assert!(
        !ob.is_onchain_confirmed(&h160_hex).await,
        "Underfunded 1-atom HTLC must not confirm matched order"
    );

    // 3. Full 10 TRU HTLC with exact maker refund & taker claim pubkeys confirms!
    let (_, tx_real) = mk_canonical_cb_pipe("dc03", 1_000_000_000, &real_script);
    guard
        .apply_block(
            &BlockProto {
                height: 402,
                hash: "h402".into(),
                header: String::new(),
                transactions: vec![tx_real],
                chain_work: 402,
                token_metadata: String::new(),
            },
            Some(&ob),
        )
        .await;
    assert!(
        ob.is_onchain_confirmed(&h160_hex).await,
        "Full-value canonical HTLC matching participants must confirm matched order"
    );

    // 4. Re-submitting an order with an already confirmed hash160 must fail closed
    assert!(
        ob.try_add_order(crate::relay::protocol::RelayOrder {
            order_id: "ord_replay_confirmed".into(),
            side: crate::relay::protocol::RelayOrderSide::SellTru,
            amount_tru: 10.0,
            amount_usdc: 50.0,
            price: 5.0,
            hash160_hex: h160_hex.clone(),
            timelock: 1_900_000_000,
            maker_tru_address: kp_maker.address.clone(),
            maker_tru_pubkey: Some(hex::encode(kp_maker.pub_key)),
            maker_base_address: "0x1111111111111111111111111111111111111111".into(),
            maker_solana_address: None,
            chain: "base".into(),
            created_at: 200,
            is_matched: false,
        })
        .await
        .is_err(),
        "try_add_order must reject reusing an on-chain confirmed hash160"
    );

    // 5. P1-4: Expired penalty on Base address must NOT mask active penalty on TRU/Solana address
    let past = std::time::Instant::now()
        .checked_sub(std::time::Duration::from_secs(10))
        .unwrap_or_else(std::time::Instant::now);
    let future = std::time::Instant::now() + std::time::Duration::from_secs(600);
    {
        let mut pen = ob.penalized_takers.write().await;
        pen.insert("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into(), past);
        pen.insert(kp_taker.address.clone(), future);
    }
    let rem = ob
        .is_taker_penalized(
            "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            None,
            &kp_taker.address,
        )
        .await;
    assert!(
        rem.is_some_and(|s| s > 500),
        "Expired Base penalty must not shadow active TRU penalty, got {:?}",
        rem
    );
}
