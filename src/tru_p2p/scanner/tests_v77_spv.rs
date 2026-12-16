use super::consensus::{
    compact_to_target256_strict, compute_chain_work_256, expected_next_bits_tru_core,
    validate_expected_bits, COINBASE_MATURITY, TRU_POW_LIMIT_BITS,
};
use super::header::{
    compute_tru_block_hash, compute_tru_merkle_root_checked, parse_tru_block_header,
};
use super::pipeline::realtime_reorg::try_resolve_realtime_fork;
use super::tx_parser::parse_serialized_tx;
use super::BlockScanner;
use crate::core::transaction::{RawTransaction, TxInput, TxOutput};
use crate::tru_p2p::client::TruP2PNode;
use crate::tru_p2p::wire::BlockProto;
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::Ordering;
use std::sync::Arc;

fn mk_blk(height: u32, prev_hash: &str, ts: u32, bits: u32, nonce: u32, txs: Vec<String>) -> BlockProto {
    let merkle = compute_tru_merkle_root_checked(&txs).unwrap_or_else(|| "00".repeat(32));
    let header = format!("1|{}|{}|{}|{}|{}", prev_hash, merkle, ts, bits, nonce);
    let hdr = parse_tru_block_header(&header).unwrap();
    let hash = compute_tru_block_hash(&hdr).unwrap();
    BlockProto { height, hash, header, transactions: txs, chain_work: height as u64, token_metadata: String::new() }
}

fn dummy_cb_tx(tag_hex: &str, spk: &str) -> String {
    let rtx = RawTransaction {
        version: 1,
        inputs: vec![TxInput {
            txid: "00".repeat(32),
            vout: 0,
            script_sig: hex::decode(tag_hex).unwrap(),
            sequence: u32::MAX,
            pub_key: vec![],
        }],
        outputs: vec![TxOutput { amount_atoms: 5_000_000_000, script_pubkey: hex::decode(spk).unwrap() }],
        lock_time: 0,
        token_metadata: None,
    };
    rtx.to_pipe_string(&rtx.compute_txid())
}

#[test]
fn test_v77_txid_coinbase_vs_noncoinbase_and_spoof_rejection() {
    let gen = RawTransaction {
        version: 1,
        inputs: vec![TxInput {
            txid: "00".repeat(32),
            vout: 0,
            script_sig: hex::decode("47454e455349533a313734353938323432373a30").unwrap(),
            sequence: u32::MAX,
            pub_key: vec![],
        }],
        outputs: vec![TxOutput {
            amount_atoms: 5_000_000_000,
            script_pubkey: hex::decode("76a9142004155a5d7120f6d3c792a9c881544f86ae4a7c88ac").unwrap(),
        }],
        lock_time: 0,
        token_metadata: None,
    };
    assert_eq!(gen.compute_txid(), "daca4ceae9b5f0ee1bd30eaa93522666bcf37560b6a7310657eb1f7cac7ec139");

    // Non-coinbase TXID must remain invariant across scriptSig changes
    let mut tx_a = RawTransaction {
        version: 2,
        inputs: vec![TxInput { txid: "11".repeat(32), vout: 0, script_sig: vec![1, 2, 3], sequence: u32::MAX, pub_key: vec![] }],
        outputs: vec![TxOutput { amount_atoms: 1_000_000, script_pubkey: vec![0x51] }],
        lock_time: 42,
        token_metadata: None,
    };
    let id_a = tx_a.compute_txid();
    tx_a.inputs[0].script_sig = vec![9, 9, 9, 9];
    assert_eq!(tx_a.compute_txid(), id_a);

    // Pipe format with TXCORE: must accept canonical txid + parse version/lock_time, reject spoofed txid
    let valid_pipe = tx_a.to_pipe_string(&id_a);
    let parsed = parse_serialized_tx(&valid_pipe).expect("canonical pipe tx must parse");
    assert_eq!((parsed.version, parsed.lock_time), (2, 42));
    let spoofed_pipe = tx_a.to_pipe_string(&"ff".repeat(32));
    assert!(parse_serialized_tx(&spoofed_pipe).is_none(), "spoofed 64-hex TXID with TXCORE must fail closed");

    // Standard v1 lock_time=0 pipe tx (WITHOUT TXCORE:) must also reject forged/spoofed TXID
    let tx_v1 = RawTransaction {
        version: 1,
        inputs: vec![TxInput { txid: "22".repeat(32), vout: 0, script_sig: vec![0xaa], sequence: u32::MAX, pub_key: vec![] }],
        outputs: vec![TxOutput { amount_atoms: 9_999_999, script_pubkey: vec![0x51] }],
        lock_time: 0,
        token_metadata: None,
    };
    let valid_v1_pipe = tx_v1.to_pipe_string(&tx_v1.compute_txid());
    assert!(!valid_v1_pipe.contains("TXCORE:"));
    assert!(parse_serialized_tx(&valid_v1_pipe).is_some(), "canonical v1 pipe tx without TXCORE must parse");
    let forged_v1_pipe = tx_v1.to_pipe_string(&"ee".repeat(32));
    assert!(
        parse_serialized_tx(&forged_v1_pipe).is_none(),
        "forged v1 pipe tx without TXCORE must fail closed (prevents zero-PoW SPV forgery)"
    );
}

#[test]
fn test_v77_merkle_rejects_duplicates_and_cve_2012_2459() {
    let kp = crate::core::keys::generate_keypair();
    let spk = crate::core::script::tru_address_to_spk(&kp.address).unwrap();
    let t1 = dummy_cb_tx("aa", &spk);
    let t2 = dummy_cb_tx("bb", &spk);
    let t3 = dummy_cb_tx("cc", &spk);

    assert!(compute_tru_merkle_root_checked(&[t1.clone(), t1.clone()]).is_none(), "duplicate txid must fail");
    let root3 = compute_tru_merkle_root_checked(&[t1.clone(), t2.clone(), t3.clone()]).unwrap();
    // Same leaf duplicated explicitly at adjacent even position [t1, t2, t3, t3] triggers CVE-2012-2459 check
    assert!(compute_tru_merkle_root_checked(&[t1, t2, t3.clone(), t3]).is_none(), "CVE-2012-2459 colliding tree must be rejected");
    assert_eq!(root3.len(), 64);
}

#[test]
fn test_v77_nbits_strict_retarget_and_clamp() {
    assert!(compact_to_target256_strict(TRU_POW_LIMIT_BITS).is_some());
    assert!(compact_to_target256_strict(0x02ffffff).is_none());
    assert!(validate_expected_bits(1, TRU_POW_LIMIT_BITS, |_| None).is_ok());
    assert!(validate_expected_bits(1, 0x1d00ffff, |_| None).is_err());

    // Height 60 must carry forward parent bits per TRU-Core consensus schedule (first retarget at #120)
    let carry60 = expected_next_bits_tru_core(60, TRU_POW_LIMIT_BITS, 1000, Some(900)).unwrap();
    assert_eq!(carry60, TRU_POW_LIMIT_BITS);

    // Fast blocks (100s over 60-block interval ending before #120) clamp at 1800s => halving target (2x work)
    let retarget = expected_next_bits_tru_core(120, TRU_POW_LIMIT_BITS, 1000, Some(900)).unwrap();
    let retarget_max = expected_next_bits_tru_core(120, TRU_POW_LIMIT_BITS, 2700, Some(900)).unwrap();
    assert_eq!(retarget, retarget_max, "timespan < 1800 must clamp to 1800");
    assert_ne!(retarget, TRU_POW_LIMIT_BITS);
    // Slow blocks (>7200s from pow_limit) clamp to pow_limit
    let slow = expected_next_bits_tru_core(120, TRU_POW_LIMIT_BITS, 90_000, Some(0)).unwrap();
    assert_eq!(slow, TRU_POW_LIMIT_BITS);
    // Off-interval must carry parent bits forward strictly
    assert!(validate_expected_bits(119, TRU_POW_LIMIT_BITS, |_| Some((1000, TRU_POW_LIMIT_BITS))).is_ok());
    assert!(validate_expected_bits(119, retarget, |_| Some((1000, TRU_POW_LIMIT_BITS))).is_err());
}

#[tokio::test]
async fn test_v77_scanner_reorg_heaviest_chainwork_beats_lower_work_branch() {
    let p2p = Arc::new(TruP2PNode::new_with_data_dir(vec![], None));
    let scanner = Arc::new(BlockScanner::new(p2p, Arc::new(crate::swap::Orderbook::new())));
    let kp = crate::core::keys::generate_keypair();
    let spk = crate::core::script::tru_address_to_spk(&kp.address).unwrap();

    // Interval start #60 at t=1000 .. #118, branching at #119 -> #120 retarget -> #121
    let mut verified_blocks = Vec::new();
    let mut prev = "00".repeat(32);
    for h in 1u32..=118 {
        let ts = if h == 60 { 1000 } else { 1000 + h * 10 };
        let blk = mk_blk(h, &prev, ts, TRU_POW_LIMIT_BITS, h, vec![dummy_cb_tx(&format!("{h:04x}"), &spk)]);
        prev = blk.hash.clone();
        verified_blocks.push(blk);
    }
    let anc118 = verified_blocks[117].clone();
    let hard_bits = expected_next_bits_tru_core(120, TRU_POW_LIMIT_BITS, 2800, Some(1000)).unwrap();
    assert_ne!(hard_bits, TRU_POW_LIMIT_BITS);

    let b119_a = mk_blk(119, &anc118.hash, 8200, TRU_POW_LIMIT_BITS, 10, vec![dummy_cb_tx("aa01", &spk)]);
    let b120_a = mk_blk(120, &b119_a.hash, 8260, TRU_POW_LIMIT_BITS, 11, vec![dummy_cb_tx("aa02", &spk)]);
    let b121_a = mk_blk(121, &b120_a.hash, 8320, TRU_POW_LIMIT_BITS, 12, vec![dummy_cb_tx("aa03", &spk)]);
    let active_add = vec![b119_a, b120_a, b121_a];

    for b in verified_blocks.iter().chain(active_add.iter()) {
        scanner.process_block(b).await;
        *scanner.last_verified_hash.write().await = b.hash.clone();
        scanner.recent_block_hashes.write().await.insert(b.height as u64, b.hash.clone());
        scanner.verified_height.store(b.height as u64, Ordering::Relaxed);
        scanner.scanned_height.store(b.height as u64, Ordering::Relaxed);
    }
    verified_blocks.extend(active_add);

    // Fork B splits at #118: #119B (1x, t=2800) -> #120B (2x) -> #121B (2x) = 5x work at EQUAL height 121!
    let b119_b = mk_blk(119, &anc118.hash, 2800, TRU_POW_LIMIT_BITS, 20, vec![dummy_cb_tx("bb01", &spk)]);
    let b120_b = mk_blk(120, &b119_b.hash, 2810, hard_bits, 21, vec![dummy_cb_tx("bb02", &spk)]);
    let b121_b = mk_blk(121, &b120_b.hash, 2820, hard_bits, 22, vec![dummy_cb_tx("bb03", &spk)]);
    assert!(compute_chain_work_256(&[b119_b.clone(), b120_b.clone(), b121_b.clone()]).unwrap() > compute_chain_work_256(&verified_blocks[118..]).unwrap());

    let mut fork_blocks = HashMap::new();
    for b in [&b119_b, &b120_b, &b121_b] {
        fork_blocks.insert(b.hash.clone(), (b.clone(), parse_tru_block_header(&b.header).unwrap()));
    }
    let mut reorder = BTreeMap::new();
    let tmp = std::env::temp_dir().join(format!("tru_v77_cw_{}.dat", rand::random::<u64>()));
    let res = try_resolve_realtime_fork(&scanner, &tmp, &mut verified_blocks, &mut reorder, &mut fork_blocks, 121).await;
    let _ = std::fs::remove_file(&tmp);
    assert!(res.is_some(), "Equal-height heavier-chainwork fork must win reorg");
    assert_eq!(*scanner.last_verified_hash.read().await, b121_b.hash);
}

#[tokio::test]
async fn test_v77_coinbase_maturity_wots_exclusion_and_missing_undo_fallback() {
    let p2p = Arc::new(TruP2PNode::new_with_data_dir(vec![], None));
    let scanner = Arc::new(BlockScanner::new(p2p, Arc::new(crate::swap::Orderbook::new())));
    let kp = crate::core::keys::generate_keypair();
    let spk = crate::core::script::tru_address_to_spk(&kp.address).unwrap();
    scanner.set_vault_address(&kp.address).await;

    let mut all_blocks = Vec::new();
    let b1 = mk_blk(1, &"00".repeat(32), 1000, TRU_POW_LIMIT_BITS, 1, vec![dummy_cb_tx("c001", &spk)]);
    scanner.process_block(&b1).await;
    scanner.verified_height.store(1, Ordering::Relaxed);
    scanner.scanned_height.store(1, Ordering::Relaxed);
    all_blocks.push(b1.clone());

    assert_eq!(scanner.vault_balance_atoms(), 0, "Coinbase at #1 is immature at #1");
    assert!(scanner.get_vault_spendable_utxos().await.is_empty());
    assert!(scanner.get_spendable_utxos_for_address(&kp.address).await.is_empty());

    // Advance height to 99 (next=100, diff=99 < 100): still immature; at 100 (next=101, diff=100): mature!
    scanner.verified_height.store((COINBASE_MATURITY - 1) as u64, Ordering::Relaxed);
    assert!(scanner.get_spendable_utxos_for_address(&kp.address).await.is_empty());
    scanner.verified_height.store(COINBASE_MATURITY as u64, Ordering::Relaxed);
    assert_eq!(scanner.get_spendable_utxos_for_address(&kp.address).await.len(), 1);
    assert_eq!(scanner.get_vault_spendable_utxos().await.len(), 1);

    // WOTS+ 69B output (5120...bb51) must never be selected for ECDSA spending
    let wots_spk = format!("5120{}bb51", "ab".repeat(65));
    let wots_addr = "truq1:testwots".to_string();
    scanner.address_utxos.write().await.insert(format!("{}:0", "dd".repeat(32)), (wots_addr.clone(), 100_000_000));
    scanner.tx_cache.write().await.insert("dd".repeat(32), super::types::CachedTruTx {
        txid: "dd".repeat(32),
        version: 1,
        lock_time: 0,
        is_coinbase: false,
        is_quantum: true,
        is_evolve: false,
        block_height: Some(50),
        block_hash: None,
        confirmations: 10,
        timestamp: 1000,
        inputs: vec![],
        outputs: vec![super::types::CachedTruTxOut {
            vout: 0, amount_atoms: 100_000_000, amount_tru: 1.0,
            address: Some(wots_addr.clone()), display_target: wots_addr.clone(), script_pubkey: wots_spk,
            is_vault: false, is_htlc: false, is_quantum: true,
        }],
    });
    assert!(scanner.get_spendable_utxos_for_address(&wots_addr).await.is_empty(), "WOTS+ UTXO must not be ECDSA-spendable");

    // Missing-undo fallback rollback must clear address_utxos & address_balances for orphaned block
    let b2 = mk_blk(2, &b1.hash, 1010, TRU_POW_LIMIT_BITS, 2, vec![dummy_cb_tx("c002", &spk)]);
    scanner.verified_height.store(2, Ordering::Relaxed);
    scanner.process_block(&b2).await;
    all_blocks.push(b2);
    scanner.block_undo_log.write().await.remove(&2);
    assert!(scanner.address_balances.read().await.get(&kp.address).copied().unwrap_or(0) >= 10_000_000_000);

    let tmp = std::env::temp_dir().join(format!("tru_v77_undo_{}.dat", rand::random::<u64>()));
    scanner.rollback_to_height(1, &mut all_blocks, &tmp).await;
    let _ = std::fs::remove_file(&tmp);
    assert_eq!(scanner.address_balances.read().await.get(&kp.address).copied().unwrap_or(0), 5_000_000_000);
    let kp_utxos = scanner.address_utxos.read().await.values().filter(|(a, _)| a == &kp.address).count();
    assert_eq!(kp_utxos, 1);

    // [C-5]: validate_expected_bits must fail closed when parent header is absent for h > 1
    assert!(validate_expected_bits(2, TRU_POW_LIMIT_BITS, |_| None).is_err());
    // [C-5]: evaluate_fork_work must fail closed when active branch headers are missing
    assert!(super::pipeline::fork_work::evaluate_fork_work(
        &scanner,
        &[],
        std::slice::from_ref(&b1),
        0,
        10,
    ).await.is_none());
}

#[tokio::test]
async fn test_v77_unsigned_mempool_tx_cannot_freeze_utxo_and_mempool_change_isolated() {
    let p2p = Arc::new(TruP2PNode::new_with_data_dir(vec![], None));
    let scanner = Arc::new(BlockScanner::new(p2p, Arc::new(crate::swap::Orderbook::new())));
    let victim = crate::core::keys::generate_keypair();
    let victim_spk = crate::core::script::tru_address_to_spk(&victim.address).unwrap();
    let attacker = crate::core::keys::generate_keypair();
    let attacker_spk = crate::core::script::tru_address_to_spk(&attacker.address).unwrap();
    scanner.set_vault_address(&victim.address).await;

    let fund_rtx = RawTransaction {
        version: 1,
        inputs: vec![TxInput {
            txid: "00".repeat(32),
            vout: 0,
            script_sig: vec![0xaa, 0x01],
            sequence: u32::MAX,
            pub_key: vec![],
        }],
        outputs: vec![TxOutput {
            amount_atoms: 500_000_000,
            script_pubkey: hex::decode(&victim_spk).unwrap(),
        }],
        lock_time: 0,
        token_metadata: None,
    };
    let fund_txid = fund_rtx.compute_txid();
    let blk1 = mk_blk(1, &"00".repeat(32), 1000, TRU_POW_LIMIT_BITS, 1, vec![fund_rtx.to_pipe_string(&fund_txid)]);
    scanner.process_block(&blk1).await;
    scanner.verified_height.store(COINBASE_MATURITY as u64 + 1, Ordering::Relaxed);
    scanner.scanned_height.store(COINBASE_MATURITY as u64 + 1, Ordering::Relaxed);

    assert_eq!(scanner.get_spendable_utxos_for_address(&victim.address).await.len(), 1);

    // Attacker broadcasts an unsigned tx referencing victim's confirmed UTXO
    let forged_spend = RawTransaction {
        version: 1,
        inputs: vec![TxInput {
            txid: fund_txid.clone(),
            vout: 0,
            script_sig: vec![0x00; 10],
            sequence: u32::MAX,
            pub_key: vec![],
        }],
        outputs: vec![TxOutput {
            amount_atoms: 499_990_000,
            script_pubkey: hex::decode(&attacker_spk).unwrap(),
        }],
        lock_time: 0,
        token_metadata: None,
    };
    let forged_txid = forged_spend.compute_txid();
    scanner.add_mempool_tx(&forged_txid, &forged_spend.serialize_binary()).await;
    assert!(
        scanner.get_mempool().await.is_empty(),
        "Unsigned tx spending a known confirmed P2PKH UTXO must be rejected from mempool"
    );
    assert_eq!(
        scanner.get_spendable_utxos_for_address(&victim.address).await.len(),
        1,
        "Victim UTXO must remain spendable after unsigned remote mempool attack"
    );

    // Unconfirmed change added via add_vault_mempool_utxo must NOT pollute confirmed address_utxos
    let change_txid = "cc".repeat(32);
    scanner
        .add_vault_mempool_utxo(super::types::UtxoEntry {
            txid: change_txid.clone(),
            vout: 1,
            amount_atoms: 123_000_000,
            amount_tru: 1.23,
            block_height: 0,
            script_pubkey: victim_spk,
        })
        .await;
    assert!(
        !scanner.address_utxos.read().await.contains_key(&format!("{}:1", change_txid)),
        "Unconfirmed mempool change must stay isolated from confirmed address_utxos"
    );
    assert_eq!(scanner.vault_unconfirmed_balance_atoms().await, 123_000_000);
}

#[test]
fn test_v130_pipe_tx_with_pipe_inside_framed_metadata() {
    let kp = crate::core::keys::generate_keypair();
    let spk = hex::decode(crate::core::script::tru_address_to_spk(&kp.address).unwrap()).unwrap();
    let meta_json = r#"{"ticker":"TRU|X","note":"|TXCORE:99:99|fake|pipe"}"#;
    let rtx = crate::core::transaction::RawTransaction {
        version: 2,
        inputs: vec![crate::core::transaction::TxInput {
            txid: "aa".repeat(32),
            vout: 1,
            script_sig: vec![0x01, 0x02],
            sequence: 0xffff_fffe,
            pub_key: vec![],
        }],
        outputs: vec![crate::core::transaction::TxOutput {
            amount_atoms: 250_000_000,
            script_pubkey: spk,
        }],
        lock_time: 1_800_000_000,
        token_metadata: Some(meta_json.as_bytes().to_vec()),
    };
    let txid = rtx.compute_txid();
    let pipe = format!(
        "{}|METADATA:{}:{}",
        rtx.to_pipe_string(&txid),
        meta_json.len(),
        meta_json
    );

    let parsed = super::parse_serialized_tx(&pipe).expect("pipe tx with | inside framed METADATA must parse");
    assert_eq!(parsed.txid, txid);
    assert_eq!(parsed.version, 2);
    assert_eq!(parsed.lock_time, 1_800_000_000);
    assert_eq!(parsed.inputs.len(), 1);
    assert_eq!(parsed.inputs[0].sequence, 0xffff_fffe);
    assert_eq!(parsed.outputs.len(), 1);
    assert_eq!(parsed.outputs[0].amount_atoms, 250_000_000);
    assert_eq!(parsed.token_metadata.as_deref(), Some(meta_json.as_bytes()));

    // Wrong declared length must fail closed
    let bad_pipe = format!(
        "{}|METADATA:{}:{}",
        rtx.to_pipe_string(&txid),
        meta_json.len() + 5,
        meta_json
    );
    assert!(super::parse_serialized_tx(&bad_pipe).is_none());
}

#[tokio::test]
async fn test_v130_mempool_unverified_tx_isolated_and_non_active_utxo_ignored() {
    let p2p = Arc::new(crate::tru_p2p::client::TruP2PNode::new(vec![]));
    let scanner = BlockScanner::new(p2p, Arc::new(crate::swap::Orderbook::new()));
    let active_kp = crate::core::keys::generate_keypair();
    let other_kp = crate::core::keys::generate_keypair();
    let active_spk = crate::core::script::tru_address_to_spk(&active_kp.address).unwrap();
    let other_spk = crate::core::script::tru_address_to_spk(&other_kp.address).unwrap();

    scanner.set_vault_address(&active_kp.address).await;

    // 1. add_vault_mempool_utxo must ignore non-active account SPK
    scanner
        .add_vault_mempool_utxo(super::types::UtxoEntry {
            txid: "bb".repeat(32),
            vout: 0,
            amount_atoms: 999_000_000,
            amount_tru: 9.99,
            block_height: 0,
            script_pubkey: other_spk.clone(),
        })
        .await;
    assert_eq!(
        scanner.vault_unconfirmed_balance_atoms().await,
        0,
        "Non-active account change must not pollute active vault_mempool_utxos"
    );

    // 2. Unverified mempool tx spending non-existent UTXO must NOT inject vault_mempool_utxos or count toward balances
    let forged_tx = crate::core::transaction::RawTransaction {
        version: 1,
        inputs: vec![crate::core::transaction::TxInput {
            txid: "cc".repeat(32),
            vout: 0,
            script_sig: vec![0x51],
            sequence: u32::MAX,
            pub_key: vec![],
        }],
        outputs: vec![crate::core::transaction::TxOutput {
            amount_atoms: 500_000_000,
            script_pubkey: hex::decode(&active_spk).unwrap(),
        }],
        lock_time: 0,
        token_metadata: None,
    };
    let forged_txid = forged_tx.compute_txid();
    scanner.add_mempool_tx(&forged_txid, &forged_tx.serialize_binary()).await;

    {
        let mp = scanner.mempool.read().await;
        let entry = mp.get(&forged_txid).expect("forged orphan tracked in mempool");
        assert!(!entry.inputs_verified, "Orphan tx with unknown input must not be marked inputs_verified");
        assert_eq!(entry.fee_atoms, 0, "Unverified orphan tx must have 0 fee priority");
    }
    assert_eq!(
        scanner.vault_unconfirmed_balance_atoms().await,
        0,
        "Unverified mempool tx must not inflate vault_unconfirmed_balance_atoms"
    );
    let total_with_unconfirmed = scanner
        .get_total_and_unconfirmed_atoms_for_address(&active_kp.address)
        .await;
    assert_eq!(
        total_with_unconfirmed, 0,
        "Unverified mempool tx must not inflate address unconfirmed balance"
    );
}
