use super::*;
use super::types::UtxoEntry;
use std::sync::Arc;

#[tokio::test]
async fn test_add_vault_mempool_utxo_rejects_foreign_account_spk() {
    let p2p = Arc::new(crate::tru_p2p::client::TruP2PNode::new_with_data_dir(vec![], None));
    let scanner = BlockScanner::new(p2p, Arc::new(crate::swap::Orderbook::new()));
    let kp_active = crate::core::keys::generate_keypair();
    let kp_other = crate::core::keys::generate_keypair();
    let active_spk = crate::crypto::tru_address_to_spk(&kp_active.address).unwrap();
    let other_spk = crate::crypto::tru_address_to_spk(&kp_other.address).unwrap();

    scanner.set_vault_address(&kp_active.address).await;

    scanner.add_vault_mempool_utxo(UtxoEntry {
        txid: "aa".repeat(32),
        vout: 1,
        amount_atoms: 900_000_000,
        amount_tru: 9.0,
        block_height: 0,
        script_pubkey: other_spk,
    }).await;
    assert_eq!(scanner.vault_unconfirmed_balance_atoms().await, 0);

    scanner.add_vault_mempool_utxo(UtxoEntry {
        txid: "bb".repeat(32),
        vout: 2,
        amount_atoms: 250_000_000,
        amount_tru: 2.5,
        block_height: 0,
        script_pubkey: active_spk,
    }).await;
    assert_eq!(scanner.vault_unconfirmed_balance_atoms().await, 250_000_000);
}

fn make_pow_test_block(
    height: u32,
    prev_hash: &str,
    transactions: Vec<String>,
    nonce: u64,
    hash: &str,
) -> crate::tru_p2p::wire::BlockProto {
    let merkle = super::header::compute_tru_merkle_root(&transactions);
    let ts = 1745982427u32 + height;
    crate::tru_p2p::wire::BlockProto {
        hash: hash.to_string(),
        header: format!("1|{}|{}|{}|503382015|{}", prev_hash, merkle, ts, nonce),
        transactions,
        chain_work: height as u64,
        height,
        token_metadata: String::new(),
    }
}

#[test]
fn test_check_tru_pow_rejects_sub3_exponent_zero_pow_bypass() {
    use super::header::{check_tru_pow, compute_tru_block_hash, compute_tru_merkle_root, parse_tru_block_header};
    let fake_prev = "00".repeat(32);
    let txs = vec![format!("{}|1|1|1|00|0|aa||4294967295|5000000000|51", "11".repeat(32))];
    let merkle = compute_tru_merkle_root(&txs);
    // bits = 0x01000001 has exponent 1 < 3; previously returned [0xff; 32] target accepting ANY hash with zero PoW
    let bits = 0x01000001u32;
    let raw_hdr = format!("1|{}|{}|1745982428|{}|1", fake_prev, merkle, bits);
    let hdr = parse_tru_block_header(&raw_hdr).unwrap();
    let hash = compute_tru_block_hash(&hdr).unwrap();
    assert!(!check_tru_pow(&hash, bits), "Sub-3 exponent nBits 0x01000001 must NEVER pass PoW");
    assert!(!check_tru_pow(&"ff".repeat(32), 0x02ffffff), "Sub-3 exponent 0x02ffffff must NEVER accept 0xff..ff hash");
    assert!(!check_tru_pow(&"00".repeat(32), 0x1e800001), "Negative sign bit nBits must be rejected");
    assert!(!check_tru_pow(&"00".repeat(32), 0x1e000000), "Zero mantissa nBits must be rejected");
}

#[tokio::test]
async fn test_rollback_to_height_does_not_resurrect_intra_block_spent_utxo() {
    let p2p = Arc::new(crate::tru_p2p::client::TruP2PNode::new_with_data_dir(vec![], None));
    let scanner = BlockScanner::new(p2p, Arc::new(crate::swap::Orderbook::new()));
    let kp = crate::core::keys::generate_keypair();
    let other = crate::core::keys::generate_keypair();
    let spk = crate::core::script::tru_address_to_spk(&kp.address).unwrap();
    let other_spk = crate::core::script::tru_address_to_spk(&other.address).unwrap();
    scanner.set_vault_address(&kp.address).await;

    let tx1_id = "aa".repeat(32);
    let tx2_id = "bb".repeat(32);
    let tx1 = format!("{}|1|1|1|{}|0|aa||4294967295|500000000|{}", tx1_id, "00".repeat(32), spk);
    let tx2 = format!("{}|0|1|1|{}|0|sig|pk|4294967295|500000000|{}", tx2_id, tx1_id, other_spk);

    let blk1 = crate::tru_p2p::wire::BlockProto {
        hash: "11".repeat(32),
        header: format!("1|{}|{}|1745982427|503382015|1", "00".repeat(32), "11".repeat(32)),
        transactions: vec![tx1, tx2],
        chain_work: 1,
        height: 1,
        token_metadata: String::new(),
    };
    scanner.process_block(&blk1).await;
    scanner.verified_height.store(1, std::sync::atomic::Ordering::Relaxed);
    scanner.scanned_height.store(1, std::sync::atomic::Ordering::Relaxed);

    let mut verified = vec![blk1];
    let tmp = std::env::temp_dir().join(format!("tru_reorg_intra_{}.dat", rand::random::<u64>()));
    scanner.rollback_to_height(0, &mut verified, &tmp).await;
    let _ = std::fs::remove_file(&tmp);

    assert_eq!(scanner.vault_balance_atoms(), 0, "Reverting intra-block created+spent tx must not resurrect vault UTXO");
    assert!(scanner.get_spendable_utxos_for_address(&kp.address).await.is_empty(), "Address UTXO must not resurrect after rollback");
}

#[tokio::test]
async fn test_add_mempool_tx_does_not_poison_orderbook_record_tru_lock_tx() {
    let p2p = Arc::new(crate::tru_p2p::client::TruP2PNode::new_with_data_dir(vec![], None));
    let orderbook = Arc::new(crate::swap::Orderbook::new());
    let scanner = BlockScanner::new(p2p, orderbook.clone());

    let target_hash160 = [0x33u8; 20];
    let hash_hex = hex::encode(target_hash160);
    let claim_pk = [0x02u8; 33];
    let refund_pk = [0x03u8; 33];
    let script = crate::tru_node::TruLiteClient::build_canonical_htlc_script(&target_hash160, &claim_pk, &refund_pk, 1800000000);
    let fake_txid = "cc".repeat(32);
    let fake_raw = format!(
        "{}|0|1|1|{}|0|{}|pk|4294967295|1|{}",
        fake_txid,
        "dd".repeat(32),
        "aa".repeat(25),
        hex::encode(&script)
    );
    scanner.add_mempool_tx(&fake_txid, fake_raw.as_bytes()).await;
    assert!(
        orderbook.get_tru_lock_tx(&hash_hex).await.is_none(),
        "Unauthenticated 0-conf P2P TxProto must not poison orderbook.record_tru_lock_tx"
    );
}

#[tokio::test]
async fn test_realtime_reorg_resolves_depth_2_fork() {
    use super::header::parse_tru_block_header;
    use super::pipeline::realtime_reorg::{handle_realtime_fork, handle_watchdog_reorg};

    let p2p = Arc::new(crate::tru_p2p::client::TruP2PNode::new_with_data_dir(vec![], None));
    let scanner = Arc::new(BlockScanner::new(p2p, Arc::new(crate::swap::Orderbook::new())));
    let kp = crate::core::keys::generate_keypair();
    let spk = crate::core::script::tru_address_to_spk(&kp.address).unwrap();

    // Canonical base block #1
    let b1 = make_pow_test_block(1, &"00".repeat(32), vec![format!("{}|1|1|1|{}|0|aa||4294967295|5000000000|{}", "10".repeat(32), "00".repeat(32), spk)], 24696490, "42f2f626c7583fc43ec075f3bc63f5f6940fc7c3c637421612af0e7d34000000");
    // Fork A: #2_A -> #3_A (2 blocks that will be orphaned)
    let b2_a = make_pow_test_block(2, &b1.hash, vec![format!("{}|1|1|1|{}|0|aa||4294967295|5000000000|{}", "2a".repeat(32), "00".repeat(32), spk)], 5448586, "0fa516c16f17265e0c70f5aaf4715c46dd57828267b86717f506a4ef53000000");
    let b3_a = make_pow_test_block(3, &b2_a.hash, vec![format!("{}|1|1|1|{}|0|aa||4294967295|5000000000|{}", "3a".repeat(32), "00".repeat(32), spk)], 7504149, "d4d68dd4cc898b50756c1a441527cd686e9cb580c4849a78df08662740000000");
    // Fork B: #2_B -> #3_B -> #4_B (winning 3-block branch starting from #1)
    let b2_b = make_pow_test_block(2, &b1.hash, vec![format!("{}|1|1|1|{}|0|bb||4294967295|5000000000|{}", "2b".repeat(32), "00".repeat(32), spk)], 19732402, "7bf3dcbec216029106af9f333a1c32991ed0c32ae9ba1fa0e2e5cd2ef9000000");
    let b3_b = make_pow_test_block(3, &b2_b.hash, vec![format!("{}|1|1|1|{}|0|bb||4294967295|5000000000|{}", "3b".repeat(32), "00".repeat(32), spk)], 5428747, "29ce5db682c7bbc71fe5adb471bc5a8e29f437ba47a68825f51a9789df000000");
    let b4_b = make_pow_test_block(4, &b3_b.hash, vec![format!("{}|1|1|1|{}|0|bb||4294967295|5000000000|{}", "4b".repeat(32), "00".repeat(32), spk)], 32444081, "5f8d81259fa6602817ebd05ffcabce83a71e4ec2eb535b425e45dfb914000000");

    let mut verified_blocks = Vec::new();
    for blk in [&b1, &b2_a, &b3_a] {
        scanner.process_block(blk).await;
        *scanner.last_verified_hash.write().await = blk.hash.clone();
        scanner.recent_block_hashes.write().await.insert(blk.height as u64, blk.hash.clone());
        verified_blocks.push(blk.clone());
        scanner.verified_height.store(blk.height as u64, std::sync::atomic::Ordering::Relaxed);
        scanner.scanned_height.store(blk.height as u64, std::sync::atomic::Ordering::Relaxed);
    }

    let tmp = std::env::temp_dir().join(format!("tru_reorg_depth2_{}.dat", rand::random::<u64>()));
    let mut reorder = std::collections::BTreeMap::new();
    let mut fork_blocks = std::collections::HashMap::new();
    let mut cur_v = 3u64;
    let mut last_adv = std::time::Instant::now();

    for fork_blk in [&b2_b, &b3_b, &b4_b] {
        let hdr = parse_tru_block_header(&fork_blk.header).unwrap();
        let (nv, na) = handle_realtime_fork(&scanner, &tmp, &mut verified_blocks, &mut reorder, &mut fork_blocks, cur_v, fork_blk, &hdr, last_adv).await;
        cur_v = nv;
        last_adv = na;
    }
    if cur_v < 4 {
        if let Some(next_blk) = reorder.get(&(cur_v + 1)).cloned() {
            let next_hdr = parse_tru_block_header(&next_blk.header).unwrap();
            let (nv, _) = handle_watchdog_reorg(&scanner, &tmp, &mut verified_blocks, &mut reorder, &mut fork_blocks, cur_v, 4, &next_hdr, 4, last_adv).await;
            cur_v = nv;
        }
    }
    let _ = std::fs::remove_file(&tmp);

    assert_eq!(cur_v, 4, "Scanner must roll back Fork A and adopt winning Fork B up to height 4");
    assert_eq!(*scanner.last_verified_hash.read().await, b4_b.hash);
}
