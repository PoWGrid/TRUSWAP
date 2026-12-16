use secp256k1::{Message, Secp256k1};
use super::evm::*;
use super::messages::*;
use super::solana::*;
use super::tru::*;

#[test]
fn test_ecrecover_personal_sign() {
    let secp = Secp256k1::new();
    let mut secret_bytes = [0u8; 32];
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut secret_bytes);
    secret_bytes[0] &= 0x7f; // Ensure valid scalar
    if secret_bytes[0] == 0 {
        secret_bytes[0] = 1;
    }
    let secret_key = secp256k1::SecretKey::from_slice(&secret_bytes).unwrap();
    let public_key = secp256k1::PublicKey::from_secret_key(&secp, &secret_key);
    let expected_addr = pubkey_to_eth_address(&public_key);

    let msg_text = "TRUSWAP_INTENT:test_order_123";
    let prefix = format!("\x19Ethereum Signed Message:\n{}", msg_text.len());
    let mut eth_signed_data = Vec::new();
    eth_signed_data.extend_from_slice(prefix.as_bytes());
    eth_signed_data.extend_from_slice(msg_text.as_bytes());

    let prehash = keccak256(&eth_signed_data);
    let secp_msg = Message::from_digest(prehash);
    let rec_sig = secp.sign_ecdsa_recoverable(&secp_msg, &secret_key);

    let (recovery_id, compact) = rec_sig.serialize_compact();
    let mut sig_bytes = Vec::new();
    sig_bytes.extend_from_slice(&compact);
    sig_bytes.push(recovery_id.to_i32() as u8 + 27);

    let sig_hex = hex::encode(sig_bytes);
    let recovered = recover_personal_sign_address(msg_text, &sig_hex).unwrap();

    assert_eq!(recovered.to_lowercase(), expected_addr.to_lowercase());
}

#[test]
fn test_evm_selectors() {
    assert_eq!(
        hex::encode(&keccak256(b"getSwap(bytes32)")[0..4]),
        "3da0e66e"
    );
    assert_eq!(
        hex::encode(&keccak256(b"swaps(bytes32)")[0..4]),
        "eb84e7f2"
    );
    assert_eq!(
        hex::encode(&keccak256(b"claim(bytes32,bytes)")[0..4]),
        "f0331024"
    );
    assert_eq!(
        hex::encode(&keccak256(b"cooperativeRefund(bytes32)")[0..4]),
        "cbf90c7b"
    );
}

#[test]
fn test_sign_and_recover_take_order() {
    let secp = Secp256k1::new();
    let mut priv_bytes = [0u8; 32];
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut priv_bytes);
    priv_bytes[0] &= 0x7f;
    if priv_bytes[0] == 0 {
        priv_bytes[0] = 1;
    }
    let secret_key = secp256k1::SecretKey::from_slice(&priv_bytes).unwrap();
    let pubkey = secp256k1::PublicKey::from_secret_key(&secp, &secret_key);
    let taker_base = pubkey_to_eth_address(&pubkey);

    let order_id = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let taker_tru = "TLXm111111111111111111111111111111";
    let dom = default_relay_domain(false);
    let msg = canonical_take_message(order_id, &taker_base, taker_tru, &dom);

    let sig = sign_personal_message(&msg, &priv_bytes).expect("signing failed");
    let recovered = recover_personal_sign_address(&msg, &sig).expect("recovery failed");

    assert_eq!(recovered.to_lowercase(), taker_base.to_lowercase());

    // Tampered message should not recover the same address
    let tampered_msg = canonical_take_message(order_id, &taker_base, "TLXmAttackerAddress", &dom);
    let tampered_recovered = recover_personal_sign_address(&tampered_msg, &sig);
    assert!(
        tampered_recovered.is_err()
            || tampered_recovered.unwrap().to_lowercase() != taker_base.to_lowercase()
    );
}

#[test]
fn test_canonical_take_message_normalization_both_ways() {
    let secp = Secp256k1::new();
    let mut priv_bytes = [0u8; 32];
    priv_bytes[0] = 42;
    let secret_key = secp256k1::SecretKey::from_slice(&priv_bytes).unwrap();
    let pubkey = secp256k1::PublicKey::from_secret_key(&secp, &secret_key);
    let pubkey_bytes = pubkey.serialize();
    let pubkey_hex = hex::encode(pubkey_bytes);

    let pkh = crate::core::keys::hash160(&pubkey_bytes);
    let tru_addr = crate::core::keys::pkh_to_tru_address(&pkh);

    let order_id = "abc123order";
    let taker_base = "0x1111111111111111111111111111111111111111";

    let dom = default_relay_domain(false);
    let msg_from_addr = canonical_take_message(order_id, taker_base, &tru_addr, &dom);
    let msg_from_pubkey = canonical_take_message(order_id, taker_base, &pubkey_hex, &dom);

    assert_eq!(msg_from_addr, msg_from_pubkey);
    assert!(msg_from_addr.ends_with(&tru_addr));
}

#[test]
fn test_sign_and_recover_tru_message() {
    let secp = Secp256k1::new();
    let mut priv_bytes = [0u8; 32];
    priv_bytes[0] = 77;
    let secret_key = secp256k1::SecretKey::from_slice(&priv_bytes).unwrap();
    let pubkey = secp256k1::PublicKey::from_secret_key(&secp, &secret_key);
    let compressed = pubkey.serialize();
    let pkh = crate::core::keys::hash160(&compressed);
    let expected_tru_addr = crate::core::keys::pkh_to_tru_address(&pkh);

    let dom = default_relay_domain(false);
    let order_id = "595d624dc36418b36b86b99e6e3065095c6afb9a5e6483c489052a100639a87a";
    let cancel_msg = canonical_cancel_message(order_id, &expected_tru_addr, &dom);

    let sig = sign_tru_message(&cancel_msg, &priv_bytes).expect("signing failed");
    let recovered = recover_tru_address(&cancel_msg, &sig).expect("recovery failed");

    assert_eq!(recovered, expected_tru_addr);

    // Test BIP-137 compressed key recovery (v = 31..34)
    let mut sig_bytes_compressed = hex::decode(&sig).unwrap();
    sig_bytes_compressed[64] += 4; // transform v from 27/28 to 31/32
    let sig_compressed = hex::encode(sig_bytes_compressed);
    let recovered_comp = recover_tru_address(&cancel_msg, &sig_compressed).expect("recovery failed with compressed v");
    assert_eq!(recovered_comp, expected_tru_addr);

    // Tampered message fails
    let tampered_msg = canonical_cancel_message("otherorderid", &expected_tru_addr, &dom);
    let tampered_res = recover_tru_address(&tampered_msg, &sig);
    assert!(tampered_res.is_err() || tampered_res.unwrap() != expected_tru_addr);
}

#[test]
fn test_sign_and_verify_solana_order_message() {
    let dummy_keypair = [99u8; 64];
    let priv_bytes: [u8; 32] = dummy_keypair[0..32].try_into().unwrap();
    let signing_key = ed25519_dalek::SigningKey::from_bytes(&priv_bytes);
    let pubkey_bytes = signing_key.verifying_key().to_bytes();
    let pubkey_b58 = crate::core::keys::base58_encode(&pubkey_bytes);

    let dom = default_relay_domain(false);
    let order_id = "solana_order_test_1";
    let maker_tru = "TLXm111111111111111111111111111111";
    let msg = canonical_order_message(
        order_id,
        "BUY_TRU",
        "solana",
        10.0,
        50.0,
        "0102030405060708090a0b0c0d0e0f1011121314",
        1728000000,
        maker_tru,
        &pubkey_b58,
        &dom,
    );

    let sig = sign_solana_message(&msg, &dummy_keypair).expect("solana signing failed");
    let is_valid =
        verify_solana_signature(&msg, &sig, &pubkey_b58).expect("verification failed");
    assert!(is_valid);

    // Tampered message verification fails
    let tampered_msg = format!("{}_tampered", msg);
    let is_valid_tampered = verify_solana_signature(&tampered_msg, &sig, &pubkey_b58)
        .expect("verification failed");
    assert!(!is_valid_tampered);

    // Cross-chain and cross-address splice changes canonical v2 payload
    let msg_base = canonical_order_message(
        order_id,
        "BUY_TRU",
        "base",
        10.0,
        50.0,
        "0102030405060708090a0b0c0d0e0f1011121314",
        1728000000,
        maker_tru,
        &pubkey_b58,
        &dom,
    );
    let msg_other_tru = canonical_order_message(
        order_id,
        "BUY_TRU",
        "solana",
        10.0,
        50.0,
        "0102030405060708090a0b0c0d0e0f1011121314",
        1728000000,
        "TLXm222222222222222222222222222222",
        &pubkey_b58,
        &dom,
    );
    assert_ne!(msg, msg_base);
    assert_ne!(msg, msg_other_tru);
}

#[test]
fn test_high_s_malleated_ecdsa_signatures_rejected() {
    let priv_bytes = [0x33u8; 32];
    let msg = "TRUSWAP_HIGH_S_TEST";
    // secp256k1 curve order N
    const N: [u8; 32] = [
        0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
        0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFE,
        0xBA, 0xAE, 0xDC, 0xE6, 0xAF, 0x48, 0xA0, 0x3B,
        0xBF, 0xD2, 0x5E, 0x8C, 0xD0, 0x36, 0x41, 0x41,
    ];
    let malleate_high_s = |sig_hex: &str| -> String {
        let mut bytes = hex::decode(sig_hex.trim_start_matches("0x")).unwrap();
        // s' = N - s (guaranteed > N/2 when s <= N/2)
        let mut borrow = 0i16;
        for i in (0..32).rev() {
            let diff = (N[i] as i16) - (bytes[32 + i] as i16) - borrow;
            if diff < 0 {
                bytes[32 + i] = (diff + 256) as u8;
                borrow = 1;
            } else {
                bytes[32 + i] = diff as u8;
                borrow = 0;
            }
        }
        // Flip parity bit in v (27 <-> 28)
        bytes[64] = if bytes[64] == 27 { 28 } else { 27 };
        hex::encode(bytes)
    };

    let eth_sig = sign_personal_message(msg, &priv_bytes).unwrap();
    assert!(recover_personal_sign_address(msg, &eth_sig).is_ok());
    let eth_high_s = malleate_high_s(&eth_sig);
    assert!(
        recover_personal_sign_address(msg, &eth_high_s).is_err(),
        "Malleated high-S EVM signature must be rejected"
    );

    let tru_sig = sign_tru_message(msg, &priv_bytes).unwrap();
    assert!(recover_tru_address(msg, &tru_sig).is_ok());
    let tru_high_s = malleate_high_s(&tru_sig);
    assert!(
        recover_tru_address(msg, &tru_high_s).is_err(),
        "Malleated high-S TRU signature must be rejected"
    );
}
