use std::sync::Arc;

use super::header::{
    check_tru_pow, compute_tru_block_hash, compute_tru_merkle_root, parse_tru_block_header,
};
use super::tx_parser::{inspect_htlc_script, parse_any_tx, parse_serialized_tx};
use super::BlockScanner;
use crate::tru_p2p::wire::BlockProto;
use crate::tru_p2p::TruP2PNode;

#[test]
fn test_parse_serialized_tx_coinbase() {
    let raw = "daca4ceae9b5f0ee1bd30eaa93522666bcf37560b6a7310657eb1f7cac7ec139|1|1|1|0000000000000000000000000000000000000000000000000000000000000000|0|47454e455349533a313734353938323432373a30||4294967295|5000000000|76a9142004155a5d7120f6d3c792a9c881544f86ae4a7c88ac";
    let parsed = parse_serialized_tx(raw).expect("Must parse valid coinbase");
    assert_eq!(
        parsed.txid,
        "daca4ceae9b5f0ee1bd30eaa93522666bcf37560b6a7310657eb1f7cac7ec139"
    );
    assert!(parsed.is_coinbase);
    assert_eq!(parsed.inputs.len(), 1);
    assert_eq!(parsed.outputs.len(), 1);
    assert_eq!(parsed.outputs[0].amount_atoms, 5_000_000_000);

    // Rejection of invalid structure: 0 outputs, 0 inputs for non-coinbase, truncated outputs
    assert!(parse_serialized_tx("txid123|0|1|0|in_txid|0|sig|pk|seq").is_none());
    assert!(parse_serialized_tx("txid123|0|0|1|1000|spk").is_none());
    assert!(parse_serialized_tx("txid123|0|1|2|in_txid|0|sig|pk|seq|1000|spk").is_none());
    // Reject malformed integer fields instead of coercing them to 0
    assert!(parse_serialized_tx("txid123|0|1|1|in_txid|not_u32|sig|pk|seq|1000|spk").is_none());
    assert!(parse_serialized_tx("txid123|0|1|1|in_txid|0|sig|pk|seq|not_u64|spk").is_none());
}

#[test]
fn test_inspect_canonical_htlc_script() {
    let hash160 = [0x55u8; 20];
    let claim_pubkey = [0x02u8; 33];
    let refund_pubkey = [0x03u8; 33];
    let timelock = 1750000000u32;

    let script = crate::tru_node::TruLiteClient::build_canonical_htlc_script(
        &hash160,
        &claim_pubkey,
        &refund_pubkey,
        timelock,
    );

    let script_hex = hex::encode(&script);
    let inspected = inspect_htlc_script(&script_hex).expect("Should detect canonical HTLC");
    assert_eq!(inspected.0, hash160);
    assert_eq!(inspected.1, timelock);

    assert!(inspect_htlc_script(&format!("6A{}", script_hex)).is_none(), "Uppercase OP_RETURN must be ignored");
    assert!(inspect_htlc_script(&format!("  op_return {}", script_hex)).is_none(), "Lowercase OP_RETURN must be ignored");
    let mut decoy = vec![0x63, 0xa9, 0x14];
    decoy.extend_from_slice(&hash160);
    decoy.extend_from_slice(&timelock.to_le_bytes());
    decoy.extend_from_slice(&[0xb1; 20]);
    assert!(inspect_htlc_script(&hex::encode(&decoy)).is_none(), "Non-canonical decoy CLTV script must be rejected");
}

#[test]
fn test_genesis_block_header_and_hash() {
    let raw_hdr = "1|0000000000000000000000000000000000000000000000000000000000000000|daca4ceae9b5f0ee1bd30eaa93522666bcf37560b6a7310657eb1f7cac7ec139|1745982427|503382015|46045855";
    let hdr = parse_tru_block_header(raw_hdr).expect("Should parse genesis header");
    assert_eq!(hdr.version, 1);
    assert_eq!(
        hdr.prev_hash,
        "0000000000000000000000000000000000000000000000000000000000000000"
    );
    assert_eq!(
        hdr.merkle_root,
        "daca4ceae9b5f0ee1bd30eaa93522666bcf37560b6a7310657eb1f7cac7ec139"
    );
    assert_eq!(hdr.timestamp, 1745982427);
    assert_eq!(hdr.bits, 0x1e00ffff);
    assert_eq!(hdr.nonce, 46045855);

    let hash = compute_tru_block_hash(&hdr).expect("Should compute hash");
    assert_eq!(
        hash,
        "b62fba2600030d97a06916b17694bec8d97ca14c1db682b2e57b424bd6000000"
    );
}

#[test]
fn test_compute_tru_merkle_root() {
    let txs = vec![
        "daca4ceae9b5f0ee1bd30eaa93522666bcf37560b6a7310657eb1f7cac7ec139|1|1|1|...".to_string(),
    ];
    let root = compute_tru_merkle_root(&txs);
    assert_eq!(
        root,
        "daca4ceae9b5f0ee1bd30eaa93522666bcf37560b6a7310657eb1f7cac7ec139"
    );
}

#[tokio::test]
async fn test_smart_mempool_double_spend_eviction() {
    let p2p = Arc::new(crate::tru_p2p::TruP2PNode::new(vec![]));
    let orderbook = Arc::new(crate::swap::Orderbook::new());
    let scanner = Arc::new(BlockScanner::new(p2p, orderbook));

    // Create tx1 spending input A:0
    let tx1_hex = "0100000001aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa0000000000ffffffff0100e1f505000000001976a914111111111111111111111111111111111111111188ac00000000";
    let tx1_bin = hex::decode(tx1_hex).unwrap();
    let tx1_id = parse_any_tx(&tx1_bin).expect("Must parse tx1").txid;
    scanner.add_mempool_tx(&tx1_id, &tx1_bin).await;

    // Create tx2 spending different input B:0
    let tx2_hex = "0100000001bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb0000000000ffffffff0100e1f505000000001976a914222222222222222222222222222222222222222288ac00000000";
    let tx2_bin = hex::decode(tx2_hex).unwrap();
    let tx2_id = parse_any_tx(&tx2_bin).expect("Must parse tx2").txid;
    scanner.add_mempool_tx(&tx2_id, &tx2_bin).await;

    assert_eq!(scanner.get_mempool().await.len(), 2);

    // Simulate a block that spends input A:0 via a completely different transaction tx3 (mined instead of tx1)
    let tx3_hex = "0100000001aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa0000000000ffffffff0100e1f505000000001976a914333333333333333333333333333333333333333388ac00000000";
    let blk = BlockProto {
        hash: "mock_block_hash".to_string(),
        header: "1|0|0|0|0|0".to_string(),
        transactions: vec![tx3_hex.to_string()],
        chain_work: 1,
        height: 100,
        token_metadata: String::new(),
    };

    scanner.process_block(&blk).await;

    // tx1 MUST be evicted because its input A:0 was spent in the block (double-spend)!
    // tx2 MUST remain in mempool because its input B:0 is unspent!
    let remaining = scanner.get_mempool().await;
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].txid, tx2_id);
}

#[test]
fn test_tru_pow_threshold_validation() {
    let gen_hash = "b62fba2600030d97a06916b17694bec8d97ca14c1db682b2e57b424bd6000000";
    let gen_bits = 0x1e00ffff;
    assert!(
        check_tru_pow(gen_hash, gen_bits),
        "Genesis hash must pass PoW check"
    );

    // A fake hash with high value in most-significant bytes must fail
    let fake_hash = "00000000000000000000000000000000000000000000000000000000ffffffff";
    assert!(
        !check_tru_pow(fake_hash, gen_bits),
        "High hash must fail PoW check"
    );

    // Invalid bits must fail
    assert!(!check_tru_pow(gen_hash, 0), "Zero bits must fail");
    assert!(
        !check_tru_pow(gen_hash, 0x1f000000),
        "Exceeding pow limit bits must fail"
    );
}

#[tokio::test]
async fn test_block_and_tx_cache_bounded_capacity() {
    let p2p = Arc::new(TruP2PNode::new_with_data_dir(vec![], None));
    let orderbook = Arc::new(crate::swap::Orderbook::new());
    let scanner = BlockScanner::new(p2p, orderbook);

    // Process 1005 mock blocks
    for h in 1..=1005u32 {
        let blk = BlockProto {
            hash: format!("block_{:04}", h),
            header: format!("1|0|0|0|0|{}", h),
            transactions: vec![],
            chain_work: h as u64,
            height: h,
            token_metadata: String::new(),
        };
        scanner.process_block(&blk).await;
    }

    let b_lock = scanner.block_cache.read().await;
    // Maximum length must be strictly bounded to 1000 blocks
    assert_eq!(b_lock.len(), 1000);
    // The oldest 5 blocks (1..=5) should have been pruned
    assert!(!b_lock.contains_key(&1));
    assert!(!b_lock.contains_key(&5));
    assert!(b_lock.contains_key(&6));
    assert!(b_lock.contains_key(&1005));
}

#[tokio::test]
async fn test_mempool_pruning_and_confirmed_reconciliation() {
    let p2p = Arc::new(TruP2PNode::new_with_data_dir(vec![], None));
    let orderbook = Arc::new(crate::swap::Orderbook::new());
    let scanner = BlockScanner::new(p2p, orderbook);

    let tx1_hex = "0100000001aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa0000000000ffffffff0100e1f505000000001976a914111111111111111111111111111111111111111188ac00000000";
    let tx1_bin = hex::decode(tx1_hex).unwrap();
    let tx1_id = parse_any_tx(&tx1_bin).expect("Must parse tx1").txid;
    scanner.add_mempool_tx(&tx1_id, &tx1_bin).await;

    let tx2_hex = "0100000001bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb0000000000ffffffff0100e1f505000000001976a914222222222222222222222222222222222222222288ac00000000";
    let tx2_bin = hex::decode(tx2_hex).unwrap();
    let tx2_id = parse_any_tx(&tx2_bin).expect("Must parse tx2").txid;
    scanner.add_mempool_tx(&tx2_id, &tx2_bin).await;

    // Manually age tx2 past 3600 seconds
    {
        let mut mem = scanner.mempool.write().await;
        if let Some(e) = mem.get_mut(&tx2_id) {
            e.first_seen_sec = e.first_seen_sec.saturating_sub(4000);
        }
    }

    let tx3_hex = "0100000001cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc0000000000ffffffff0100e1f505000000001976a914333333333333333333333333333333333333333388ac00000000";
    let tx3_bin = hex::decode(tx3_hex).unwrap();
    let tx3_parsed = parse_any_tx(&tx3_bin).expect("Must parse tx3");
    let tx3_id = tx3_parsed.txid.clone();
    scanner.add_mempool_tx(&tx3_id, &tx3_bin).await;

    assert_eq!(scanner.mempool.read().await.len(), 3);

    // Mine a block containing tx3
    let blk = BlockProto {
        hash: "block_100".to_string(),
        header: "1|0|0|100|0|100".to_string(),
        transactions: vec![tx3_hex.to_string()],
        chain_work: 100,
        height: 100,
        token_metadata: String::new(),
    };
    scanner.process_block(&blk).await;

    // Verify prune_mempool evicts tx2 (TTL) and tx3 (confirmed)
    scanner.prune_mempool().await;
    let mem = scanner.get_mempool().await;
    assert_eq!(mem.len(), 1);
    assert_eq!(mem[0].txid, tx1_id);

    // Verify add_mempool_tx rejects re-adding the already confirmed tx
    scanner.add_mempool_tx(&tx3_id, &tx3_bin).await;
    let mem_after = scanner.get_mempool().await;
    assert_eq!(mem_after.len(), 1);

    // Verify get_tx_details returns confirmed status for tx3
    let details = scanner.get_tx_details(&tx3_id).await.expect("Must find tx");
    assert_eq!(details.block_height, Some(100));
    assert!(details.confirmations >= 1);
}

#[tokio::test]
async fn test_get_spendable_utxos_for_address() {
    let p2p = Arc::new(crate::tru_p2p::client::TruP2PNode::new(vec![]));
    let orderbook = Arc::new(crate::swap::Orderbook::new());
    let scanner = BlockScanner::new(p2p, orderbook);

    let empty = scanner.get_spendable_utxos_for_address("TLXmSecondaryAccountAddress22222").await;
    assert!(empty.is_empty());
}

#[tokio::test]
async fn test_add_mempool_tx_rejects_spoofed_txid() {
    let p2p = Arc::new(TruP2PNode::new_with_data_dir(vec![], None));
    let orderbook = Arc::new(crate::swap::Orderbook::new());
    let scanner = BlockScanner::new(p2p, orderbook);

    let tx1_hex = "0100000001aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa0000000000ffffffff0100e1f505000000001976a914111111111111111111111111111111111111111188ac00000000";
    let tx1_bin = hex::decode(tx1_hex).unwrap();
    let spoofed_64 = "deadbeef".repeat(8);

    scanner.add_mempool_tx(&spoofed_64, &tx1_bin).await;
    assert!(scanner.get_mempool().await.is_empty(), "Spoofed 64-hex txid must be rejected");

    scanner.add_mempool_tx("arbitrary_label", &tx1_bin).await;
    assert!(scanner.get_mempool().await.is_empty(), "Mismatched label txid must be rejected");

    scanner.add_mempool_tx("", &tx1_bin).await;
    let mem = scanner.get_mempool().await;
    assert_eq!(mem.len(), 1);
    assert_eq!(mem[0].txid, parse_any_tx(&tx1_bin).unwrap().txid);
}

#[tokio::test]
async fn test_search_explorer_address_resolution() {
    let p2p = Arc::new(TruP2PNode::new_with_data_dir(vec![], None));
    let orderbook = Arc::new(crate::swap::Orderbook::new());
    let scanner = BlockScanner::new(p2p, orderbook);

    let onchain_addr = "TLeUZDGLWnyiJVFcp3m3M1782uBsGWa8uf";
    {
        let mut balances = scanner.address_balances.write().await;
        balances.insert(onchain_addr.to_string(), 1086_27000000);
        let mut total_recv = scanner.address_total_received.write().await;
        total_recv.insert(onchain_addr.to_string(), 1086_27000000);
        let mut tx_map = scanner.address_tx_map.write().await;
        tx_map.insert(onchain_addr.to_string(), vec!["dummy_txid_1".to_string()]);
    }

    // 1. Exact address query
    let res_exact = scanner.search_explorer(onchain_addr).await;
    assert_eq!(res_exact["found"], true);
    assert_eq!(res_exact["type"], "address");
    assert_eq!(res_exact["target_type"], "address");
    assert_eq!(res_exact["address"], onchain_addr);
    assert_eq!(res_exact["balance_atoms"], 1086_27000000_u64);
    assert_eq!(res_exact["data"]["address"], onchain_addr);

    // 2. Case-insensitive address query (typo in case)
    let typo_addr = "TLeUZDGLWnyiJVFcp3m3m1782uBsGWa8uf";
    let res_typo = scanner.search_explorer(typo_addr).await;
    assert_eq!(res_typo["found"], true);
    assert_eq!(res_typo["type"], "address");
    assert_eq!(res_typo["address"], onchain_addr);
    assert_eq!(res_typo["balance_atoms"], 1086_27000000_u64);

    // 3. Valid Base58 TRU address that is not on-chain yet
    let fresh_addr = "TRU88888rDZc2EAWLBnuc5cY3CUNRd7zWk";
    let res_fresh = scanner.search_explorer(fresh_addr).await;
    assert_eq!(res_fresh["found"], true);
    assert_eq!(res_fresh["type"], "address");
    assert_eq!(res_fresh["address"], fresh_addr);
    assert_eq!(res_fresh["balance_atoms"], 0);

    // 4. Invalid non-address query
    let res_inv = scanner.search_explorer("not_an_address_or_tx").await;
    assert_eq!(res_inv["found"], false);
    assert_eq!(res_inv["type"], "not_found");
}

#[test]
fn test_cached_tx_to_explorer_json_totals_size_and_utc() {
    use super::types::{CachedTruTx, CachedTruTxIn, CachedTruTxOut};

    let tx = CachedTruTx {
        txid: "ab".repeat(32),
        version: 1,
        lock_time: 0,
        is_coinbase: false,
        is_quantum: false,
        is_evolve: false,
        block_height: Some(83749),
        block_hash: Some("cd".repeat(32)),
        confirmations: 6,
        timestamp: 1_760_000_000,
        inputs: vec![CachedTruTxIn {
            prev_txid: "ef".repeat(32),
            prev_vout: 0,
            script_sig: "00".repeat(71),
            is_coinbase: false,
            is_quantum: false,
        }],
        outputs: vec![
            CachedTruTxOut {
                vout: 0,
                amount_atoms: 25_000_000,
                amount_tru: 0.25,
                script_pubkey: "76a91400".to_string(),
                address: Some("t1testaddr".to_string()),
                display_target: "t1testaddr".to_string(),
                is_htlc: false,
                is_vault: false,
                is_quantum: false,
            },
            CachedTruTxOut {
                vout: 1,
                amount_atoms: 50_000_000,
                amount_tru: 0.50,
                script_pubkey: "76a91411".to_string(),
                address: Some("t1change".to_string()),
                display_target: "t1change".to_string(),
                is_htlc: false,
                is_vault: false,
                is_quantum: false,
            },
        ],
    };

    let json = tx.to_explorer_json();
    assert_eq!(json["found"], true);
    assert_eq!(json["total_out_tru"], 0.75);
    assert!(json["size_bytes"].as_u64().unwrap_or(0) > 100);
    let formatted = json["formatted_time"].as_str().unwrap_or("");
    assert!(formatted.ends_with(" UTC"), "expected UTC suffix, got: {formatted}");
}


