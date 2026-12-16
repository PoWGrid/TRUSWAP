use std::sync::Arc;
use crate::wallet::vault::TruLiteClient;

#[test]
fn test_canonical_script_size() {
    let hash160 = [0xabu8; 20];
    let claim_pubkey = [0x02u8; 33];
    let refund_pubkey = [0x03u8; 33];
    let timelock = 1750000000;

    let script = TruLiteClient::build_canonical_htlc_script(
        &hash160,
        &claim_pubkey,
        &refund_pubkey,
        timelock,
    );
    assert_eq!(script.len(), 103, "TRU HTLC script must be exactly 103 bytes");
}

#[test]
fn test_max_selectable_utxos_constant() {
    assert_eq!(std::hint::black_box(TruLiteClient::MAX_SELECTABLE_UTXOS), 999);
    const _: () = assert!(TruLiteClient::MAX_SELECTABLE_UTXOS <= crate::crypto::transaction::MAX_TX_INPUTS);
}

#[tokio::test]
async fn test_htlc_zero_atoms_rejection() {
    let temp_dir = std::env::temp_dir().join(format!("test_vault_{}", rand::random::<u64>()));
    let enc_vault = crate::wallet::keystore::EncryptedVault::open(&temp_dir).unwrap();
    let keystore = Arc::new(tokio::sync::Mutex::new(enc_vault));
    let p2p = Arc::new(crate::tru_p2p::client::TruP2PNode::new(vec![]));
    let client = TruLiteClient::new(p2p, keystore);

    let script = [0u8; 103];
    let secret = [1u8; 32];
    let priv_key = [2u8; 32];
    let dest = "TLXm111111111111111111111111111111";

    // Claim with atoms <= fee surplus (250 atoms) must fail with error
    let claim_res = client.claim_htlc("00".repeat(32).as_str(), 0, 100, &script, &secret, &priv_key, dest).await;
    assert!(claim_res.is_err(), "Must reject claim when atoms are insufficient for fee");

    // Refund with atoms <= fee surplus must also fail with error
    let refund_res = client.refund_htlc("00".repeat(32).as_str(), 0, 100, &script, 1000, &priv_key, dest).await;
    assert!(refund_res.is_err(), "Must reject refund when atoms are insufficient for fee");

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[tokio::test]
async fn test_withdraw_with_utxos_account_index() {
    let temp_dir = std::env::temp_dir().join(format!("test_vault_{}", rand::random::<u64>()));
    let enc_vault = crate::wallet::keystore::EncryptedVault::open(&temp_dir).unwrap();
    let keystore = Arc::new(tokio::sync::Mutex::new(enc_vault));
    let p2p = Arc::new(crate::tru_p2p::client::TruP2PNode::new(vec![]));
    let client = TruLiteClient::new(p2p, keystore);

    let res = client.withdraw_with_utxos("TRU88888rDZc2EAWLBnuc5cY3CUNRd7zWk", 1.0, Vec::new(), Some(0)).await;
    assert!(res.is_err());
    assert_eq!(res.unwrap_err(), "No spendable UTXOs available in vault");

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[tokio::test]
async fn test_lock_htlc_with_utxos_rejects_invalid_inputs() {
    let temp_dir = std::env::temp_dir().join(format!("test_vault_{}", rand::random::<u64>()));
    let enc_vault = crate::wallet::keystore::EncryptedVault::open(&temp_dir).unwrap();
    let keystore = Arc::new(tokio::sync::Mutex::new(enc_vault));
    let p2p = Arc::new(crate::tru_p2p::client::TruP2PNode::new(vec![]));
    let client = TruLiteClient::new(p2p, keystore);

    let zero_h160 = [0u8; 20];
    let valid_h160 = [1u8; 20];
    let zero_pubkey = [0u8; 33];
    let valid_pubkey = crate::core::keys::keypair_from_bytes(&[7u8; 32]).unwrap().pub_key;
    let valid_tl: u32 = 1_800_000_000;

    // Zero hash160 and HASH160([0; 32]) rejected
    let res1 = client.lock_htlc_with_utxos(1.0, &zero_h160, &valid_pubkey, valid_tl, Vec::new(), None).await;
    assert!(res1.is_err());
    assert!(res1.unwrap_err().contains("HTLC hash160 cannot be all zeroes"));

    let zero_secret_h160 = crate::core::keys::hash160(&[0u8; 32]);
    let res1b = client.lock_htlc_with_utxos(1.0, &zero_secret_h160, &valid_pubkey, valid_tl, Vec::new(), None).await;
    assert!(res1b.is_err());

    // Zero or block-height (< 500_000_000) timelock rejected
    let res2 = client.lock_htlc_with_utxos(1.0, &valid_h160, &valid_pubkey, 0, Vec::new(), None).await;
    assert!(res2.is_err());
    assert!(res2.unwrap_err().contains("500000000"));
    let res2b = client.lock_htlc_with_utxos(1.0, &valid_h160, &valid_pubkey, 1000, Vec::new(), None).await;
    assert!(res2b.is_err());

    // Zero/invalid claim pubkey rejected
    let res3 = client.lock_htlc_with_utxos(1.0, &valid_h160, &zero_pubkey, valid_tl, Vec::new(), None).await;
    assert!(res3.is_err());
    assert!(res3.unwrap_err().contains("Invalid 33-byte compressed secp256k1 claim public key"));

    // Syntactically 0x02-prefixed but off-curve secp256k1 point rejected
    let mut off_curve = [0xffu8; 33];
    off_curve[0] = 0x02;
    let res3b = client.lock_htlc_with_utxos(1.0, &valid_h160, &off_curve, valid_tl, Vec::new(), None).await;
    assert!(res3b.is_err());
    assert!(res3b.unwrap_err().contains("Invalid 33-byte compressed secp256k1 claim public key"));

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[tokio::test]
async fn test_withdraw_with_utxos_rejects_self_transfer() {
    let temp_dir = std::env::temp_dir().join(format!("test_vault_{}", rand::random::<u64>()));
    let mut enc_vault = crate::wallet::keystore::EncryptedVault::open(&temp_dir).unwrap();
    let own_addr = enc_vault.get_address().unwrap();
    let keystore = Arc::new(tokio::sync::Mutex::new(enc_vault));
    let p2p = Arc::new(crate::tru_p2p::client::TruP2PNode::new(vec![]));
    let client = TruLiteClient::new(p2p, keystore);

    let res = client.withdraw_with_utxos(&own_addr, 1.0, Vec::new(), None).await;
    assert!(res.is_err());
    assert!(res.unwrap_err().contains("Self-transfer not allowed"));

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
fn test_converge_tx_fee_and_change_recovery_and_no_oscillation() {
    let kp = crate::core::keys::keypair_from_bytes(&[7u8; 32]).unwrap();
    let spk = vec![0x76, 0xa9, 0x14];
    let mut vault_spk = Vec::with_capacity(25);
    vault_spk.extend_from_slice(&spk);
    vault_spk.extend_from_slice(&crate::core::hash160(&kp.pub_key));
    vault_spk.extend_from_slice(&[0x88, 0xac]);

    let make_tx = |reserved: u64| {
        let mut tx = crate::crypto::RawTransaction::new();
        tx.inputs.push(crate::crypto::TxInput {
            txid: "11".repeat(32), vout: 0, script_sig: Vec::new(), sequence: 0xffffffff, pub_key: Vec::new(),
        });
        tx.outputs.push(crate::crypto::TxOutput { amount_atoms: reserved, script_pubkey: vault_spk.clone() });
        tx
    };

    // Case 1: Start without change output; convergence recovers spare non-dust funds into change output.
    let mut tx1 = make_tx(100_000);
    let (fee1, chg1) = TruLiteClient::converge_tx_fee_and_change(
        &mut tx1, 102_000, 100_000, 1, false, 0, &vault_spk, &kp.priv_key, &kp.pub_key,
    ).unwrap();
    assert_eq!(tx1.outputs.len(), 2);
    assert_eq!(chg1, tx1.outputs[1].amount_atoms);
    assert!(fee1 >= tx1.serialize_binary().len() as u64 + 10);

    // Case 2: Borderline dust balance drops change output once without oscillating and covers 1-out fee.
    let mut probe = make_tx(100_000);
    let (base_fee, _) = TruLiteClient::converge_tx_fee_and_change(
        &mut probe, 100_000, 0, 1, true, 0, &vault_spk, &kp.priv_key, &kp.pub_key,
    ).unwrap();
    let mut tx2 = make_tx(100_000);
    let (fee2, chg2) = TruLiteClient::converge_tx_fee_and_change(
        &mut tx2, 100_000 + base_fee + 550, 100_000, 1, false, 0, &vault_spk, &kp.priv_key, &kp.pub_key,
    ).unwrap();
    assert_eq!(tx2.outputs.len(), 1);
    assert_eq!(chg2, 0);
    assert!(fee2 >= tx2.serialize_binary().len() as u64);
}

#[tokio::test]
async fn test_unlocked_spend_paths_do_not_deadlock_while_tru_lock_mutex_held() {
    let temp_dir = std::env::temp_dir().join(format!("test_vault_nodeadlock_{}", rand::random::<u64>()));
    let mut enc_vault = crate::wallet::keystore::EncryptedVault::open(&temp_dir).unwrap();
    let own_addr = enc_vault.get_address().unwrap();
    let keystore = Arc::new(tokio::sync::Mutex::new(enc_vault));
    let p2p = Arc::new(crate::tru_p2p::client::TruP2PNode::new(vec![]));
    let client = TruLiteClient::new(p2p, keystore);
    let tru_lock_mutex = client.utxo_spend_mutex.clone();

    let _outer_guard = tru_lock_mutex.lock().await;
    let w_res = tokio::time::timeout(
        tokio::time::Duration::from_secs(2),
        client.withdraw_with_utxos_unlocked(&own_addr, 1.0, Vec::new(), None),
    )
    .await
    .expect("withdraw_with_utxos_unlocked must not deadlock when outer guard is held");
    assert!(w_res.is_err());

    let l_res = tokio::time::timeout(
        tokio::time::Duration::from_secs(2),
        client.lock_htlc_with_utxos_unlocked(1.0, &[0u8; 20], &[0x02u8; 33], 1000, Vec::new(), None),
    )
    .await
    .expect("lock_htlc_with_utxos_unlocked must not deadlock when outer guard is held");
    assert!(l_res.is_err());

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[tokio::test]
async fn test_quantum_withdraw_fee_is_not_inflated_112x() {
    let temp_dir = std::env::temp_dir().join(format!("test_vault_qfee_{}", rand::random::<u64>()));
    let mut enc_vault = crate::wallet::keystore::EncryptedVault::open(&temp_dir).unwrap();
    let _own_addr = enc_vault.get_address().unwrap();
    let keystore = Arc::new(tokio::sync::Mutex::new(enc_vault));
    let p2p = Arc::new(crate::tru_p2p::client::TruP2PNode::new(vec![]));
    let client = TruLiteClient::new(p2p, keystore);

    // 104-byte hybrid WOTS+ quantum descriptor (target_extra_bytes = 79; previously inflated fee by 79 * 112 = 8848 atoms!)
    let hybrid_spk = "512078bdf82aa24d22d83b8d1503ff1784ea4c39c96b4e10b0e7e7c8387912625a94200680696ffe2b4f598b7cd37b1f4c82e36c8e903a6b99650f68ded0b25e29b758bb2102112233445566778899aabbccddeeff00112233445566778899aabbccddeeff00ad51";
    let quantum_addr = crate::relay::utxo_guard::script_pubkey_to_tru_address(hybrid_spk).unwrap();
    assert!(quantum_addr.starts_with("truq1:"));

    // Provide a 1.0005 TRU UTXO (100_050_000 atoms): enough for 1.0 TRU + ~310 atom true fee,
    // which would FAIL with false "Insufficient balance" under the 112x regression (~9_100 atoms fee).
    let utxos = vec![crate::tru_p2p::scanner::UtxoEntry {
        txid: "11".repeat(32),
        vout: 0,
        amount_atoms: 100_050_000,
        amount_tru: 1.0005,
        block_height: 10,
        script_pubkey: String::new(),
    }];

    // Broadcast returns Err because no P2P peers are connected, NOT "Insufficient balance"!
    let err = client
        .withdraw_with_utxos(&quantum_addr, 1.0, utxos, None)
        .await
        .unwrap_err();
    assert!(
        !err.contains("Insufficient") && !err.contains("Dust"),
        "Quantum withdrawal with 50,000 atoms fee headroom must pass fee calculation and reach broadcast, got: {}",
        err
    );

    let _ = std::fs::remove_dir_all(&temp_dir);
}

