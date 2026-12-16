pub mod fee;
pub mod keys;
pub mod script;
pub mod security;
pub mod sighash;
pub mod transaction;
pub mod units;

pub use fee::*;
pub use keys::*;
pub use script::*;
pub use security::*;
pub use transaction::*;
pub use units::*;

/// Trims surrounding whitespace and strips a single `0x` or `0X` prefix, if present.
pub fn strip_0x_prefix(s: &str) -> &str {
    let t = s.trim();
    t.strip_prefix("0x")
        .or_else(|| t.strip_prefix("0X"))
        .unwrap_or(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_hash160_matches_canonical() {
        let preimage = b"TRU_ATOMIC_SWAP_SECRET_2026";
        let h160 = hash160(preimage);
        assert_eq!(h160.len(), 20);
        assert_ne!(h160, [0u8; 20]);
    }

    #[test]
    fn test_tru_genesis_address_derivation_and_roundtrip() {
        let addr = "TRU88888rDZc2EAWLBnuc5cY3CUNRd7zWk";
        let pkh = tru_address_to_pkh(addr).expect("Valid TRU address");
        assert_eq!(pkh.len(), 20);
        let derived = pkh_to_tru_address(&pkh);
        assert_eq!(derived, addr);
    }

    #[test]
    fn test_secp256k1_ephemeral_keypair_derivation() {
        let mut priv_arr = [0u8; 32];
        priv_arr[31] = 1;

        let kp = keypair_from_bytes(&priv_arr).expect("Valid secp256k1 key");
        assert_eq!(kp.address, "TLeUZDGLWnyiJVFcp3m3M1782uBsGWa8uf");
        assert_eq!(
            hex::encode(kp.pub_key),
            "0279be667ef9dcbbac55a06295ce870b07029bfcdb2dce28d959f2815b16f81798"
        );
    }

    #[test]
    fn test_exact_byte_and_fee_calculation_with_10_atoms_safety() {
        let fee_1in_1out = calculate_exact_fee_atoms(1, 1, 0);
        assert_eq!(fee_1in_1out, 194 + 10);

        let fee_1in_2out = calculate_exact_fee_atoms(1, 2, 0);
        assert_eq!(fee_1in_2out, 228 + 10);

        let fee_1in_1htlc = calculate_exact_fee_atoms(1, 1, 1);
        assert_eq!(fee_1in_1htlc, 306 + 10);
    }

    #[test]
    fn test_raw_transaction_sighash_and_signing() {
        let mut priv_arr = [0u8; 32];
        priv_arr[31] = 1;
        let kp = keypair_from_bytes(&priv_arr).unwrap();

        let mut tx = RawTransaction::new();
        tx.inputs.push(TxInput {
            txid: "258232591a9c284111966566dee1029a6f78f2ba8daf2b623f7edefda0b3035d".to_string(),
            vout: 0,
            script_sig: Vec::new(),
            sequence: 0xffffffff,
            pub_key: Vec::new(),
        });

        let dest_spk = address_to_script_pubkey(&kp.address).unwrap();
        tx.outputs.push(TxOutput {
            amount_atoms: 100_000_000,
            script_pubkey: dest_spk.clone(),
        });

        tx.sign_p2pkh_input(0, &dest_spk, &kp.priv_key, &kp.pub_key).expect("Sign p2pkh input");
        let serialized = tx.serialize_binary();
        assert!(!serialized.is_empty());
        let txid = tx.compute_txid();
        assert_eq!(txid.len(), 64);

        let roundtrip_tx = RawTransaction::deserialize_binary(&serialized).expect("Deserialize binary");
        assert_eq!(roundtrip_tx.inputs.len(), 1);
        assert_eq!(roundtrip_tx.outputs.len(), 1);
        assert_eq!(roundtrip_tx.outputs[0].amount_atoms, 100_000_000);
        assert_eq!(roundtrip_tx.compute_txid(), txid);

        let pipe_str = tx.to_pipe_string(&txid);
        assert!(pipe_str.starts_with(&format!("{}|0|1|1|", txid)));
    }

    #[test]
    fn test_raw_transaction_deserialize_binary_bounds_and_oom_protection() {
        // Zero inputs rejected
        let mut zero_inputs = Vec::new();
        zero_inputs.extend_from_slice(&1u32.to_le_bytes());
        zero_inputs.push(0); // vin_count = 0
        let res = RawTransaction::deserialize_binary(&zero_inputs);
        assert!(res.is_err());
        assert!(res.unwrap_err().contains("must be between 1 and"));

        // Construct a wire transaction claiming 1001 inputs
        let mut malformed_inputs = Vec::new();
        malformed_inputs.extend_from_slice(&1u32.to_le_bytes());
        malformed_inputs.push(0xFD);
        malformed_inputs.push(0xE9);
        malformed_inputs.push(0x03);
        malformed_inputs.extend_from_slice(&[0u8; 10]);

        let res = RawTransaction::deserialize_binary(&malformed_inputs);
        assert!(res.is_err());
        assert!(res.unwrap_err().contains("must be between 1 and"));

        // Payload claiming 5 inputs, but with only 10 bytes remaining
        let mut truncated_inputs = Vec::new();
        truncated_inputs.extend_from_slice(&1u32.to_le_bytes());
        truncated_inputs.push(5);
        truncated_inputs.extend_from_slice(&[0u8; 10]);

        let res = RawTransaction::deserialize_binary(&truncated_inputs);
        assert!(res.is_err());
        assert!(res.unwrap_err().contains("min 41 bytes per input"));

        // Helper to construct a minimal valid input (41 bytes)
        let mut one_input = Vec::new();
        one_input.push(1); // vin_count = 1
        one_input.extend_from_slice(&[1u8; 32]); // txid
        one_input.extend_from_slice(&0u32.to_le_bytes()); // vout
        one_input.push(0); // script_sig length = 0
        one_input.extend_from_slice(&0xFFFFFFFFu32.to_le_bytes()); // sequence

        // Zero outputs rejected
        let mut zero_outputs = Vec::new();
        zero_outputs.extend_from_slice(&1u32.to_le_bytes());
        zero_outputs.extend_from_slice(&one_input);
        zero_outputs.push(0); // vout_count = 0
        let res = RawTransaction::deserialize_binary(&zero_outputs);
        assert!(res.is_err());
        assert!(res.unwrap_err().contains("must be between 1 and"));

        // Payload claiming 1001 outputs
        let mut malformed_outputs = Vec::new();
        malformed_outputs.extend_from_slice(&1u32.to_le_bytes());
        malformed_outputs.extend_from_slice(&one_input);
        malformed_outputs.push(0xFD);
        malformed_outputs.push(0xE9);
        malformed_outputs.push(0x03);
        malformed_outputs.extend_from_slice(&[0u8; 10]);

        let res = RawTransaction::deserialize_binary(&malformed_outputs);
        assert!(res.is_err());
        assert!(res.unwrap_err().contains("must be between 1 and"));

        // Payload claiming 5 outputs with only 10 bytes remaining
        let mut truncated_outputs = Vec::new();
        truncated_outputs.extend_from_slice(&1u32.to_le_bytes());
        truncated_outputs.extend_from_slice(&one_input);
        truncated_outputs.push(5);
        truncated_outputs.extend_from_slice(&[0u8; 10]);

        let res = RawTransaction::deserialize_binary(&truncated_outputs);
        assert!(res.is_err());
        assert!(res.unwrap_err().contains("min 9 bytes per output"));

        // Payload with invalid metadata flag
        let mut invalid_meta = Vec::new();
        invalid_meta.extend_from_slice(&1u32.to_le_bytes());
        invalid_meta.extend_from_slice(&one_input);
        invalid_meta.push(1); // vout_count = 1
        invalid_meta.extend_from_slice(&1000u64.to_le_bytes());
        invalid_meta.push(0); // script_pubkey length = 0
        invalid_meta.extend_from_slice(&0u32.to_le_bytes());
        invalid_meta.push(2);

        let res = RawTransaction::deserialize_binary(&invalid_meta);
        assert!(res.is_err());
        assert!(res.unwrap_err().contains("Invalid transaction metadata flag"));
    }

    #[test]
    fn test_raw_transaction_out_of_bounds_sighash_and_signing() {
        let mut tx = RawTransaction::new();
        // Empty inputs
        let sighash = tx.get_sighash(0, &[1, 2, 3]);
        assert_eq!(sighash, [0u8; 32]);

        let mut priv_arr = [0u8; 32];
        priv_arr[31] = 1;
        let kp = keypair_from_bytes(&priv_arr).unwrap();
        let res = tx.sign_p2pkh_input(0, &[1, 2, 3], &kp.priv_key, &kp.pub_key);
        assert!(res.is_err());
        assert!(res.unwrap_err().contains("out of bounds"));

        // 1 input, try index 5
        tx.inputs.push(TxInput {
            txid: "00".repeat(32),
            vout: 0,
            script_sig: Vec::new(),
            sequence: 0xffffffff,
            pub_key: Vec::new(),
        });
        let sighash_oob = tx.get_sighash(5, &[1, 2, 3]);
        assert_eq!(sighash_oob, [0u8; 32]);
        let res_oob = tx.sign_p2pkh_input(5, &[1, 2, 3], &kp.priv_key, &kp.pub_key);
        assert!(res_oob.is_err());
        assert!(res_oob.unwrap_err().contains("out of bounds"));
        assert!(tx.try_get_sighash(5, &[1, 2, 3]).is_err());

        let wrong_kp = keypair_from_bytes(&[0x22u8; 32]).unwrap();
        assert!(tx.sign_p2pkh_input(0, &[1, 2, 3], &kp.priv_key, &wrong_kp.pub_key).is_err());
    }

    #[test]
    fn test_token_metadata_preserved_in_sighash_excluded_from_txid_and_canonical_varint() {
        let mut tx_plain = RawTransaction::new();
        tx_plain.inputs.push(TxInput {
            txid: "11".repeat(32),
            vout: 0,
            script_sig: Vec::new(),
            sequence: u32::MAX,
            pub_key: Vec::new(),
        });
        tx_plain.outputs.push(TxOutput {
            amount_atoms: 1_000_000,
            script_pubkey: vec![0x51],
        });

        let mut tx_meta = tx_plain.clone();
        tx_meta.token_metadata = Some(br#"{"ticker":"TEST"}"#.to_vec());

        // Wire serialize -> deserialize preserves token_metadata
        let rt = RawTransaction::deserialize_binary(&tx_meta.serialize_binary()).unwrap();
        assert_eq!(rt.token_metadata, tx_meta.token_metadata);

        // Matches TRU-Core: compute_txid() clears tokenMetadata, sighash commits to it
        assert_eq!(tx_plain.compute_txid(), tx_meta.compute_txid());
        assert_ne!(
            tx_plain.try_get_sighash(0, &[0x51]).unwrap(),
            tx_meta.try_get_sighash(0, &[0x51]).unwrap()
        );

        // Non-canonical VarInts rejected
        assert!(read_var_int(&[0xfd, 0x05, 0x00]).is_none());
        assert!(read_var_int(&[0xfe, 0xff, 0xff, 0x00, 0x00]).is_none());
        assert!(read_var_int(&[0xff, 0xff, 0xff, 0xff, 0xff, 0, 0, 0, 0]).is_none());
        assert_eq!(read_var_int(&[0xfd, 0xfd, 0x00]), Some((0xfd, 3)));
    }
}
