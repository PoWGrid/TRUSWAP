use super::*;

#[test]
fn test_canonical_htlc_and_validation() {
    let hash160 = [0xabu8; 20];
    let claim_pk = [0x02u8; 33];
    let refund_pk = [0x03u8; 33];
    let timelock = 1790000000;

    let script = build_canonical_htlc_script(&hash160, &claim_pk, &refund_pk, timelock);
    assert_eq!(script.len(), 103);

    let parsed = inspect_canonical_htlc_script(&script).expect("Should inspect canonical script");
    assert_eq!(parsed.hash160, hash160);
    assert_eq!(parsed.claim_pubkey, claim_pk);
    assert_eq!(parsed.refund_pubkey, refund_pk);
    assert_eq!(parsed.timelock, timelock);

    // Valid validation
    let res = validate_buyer_tru_htlc(&script, 100_000_000, &hash160, &claim_pk, 100_000_000, 1780000000);
    assert!(res.is_ok());

    // Pubkey hijacking attempt (attacker pubkey in script)
    let attacker_pk = [0x04u8; 33];
    let hijacked_res = validate_buyer_tru_htlc(&script, 100_000_000, &hash160, &attacker_pk, 100_000_000, 1780000000);
    assert_eq!(hijacked_res, Err(HtlcValidationError::ClaimPubkeyMismatch));

    // Under-funding attempt
    let underfunded_res = validate_buyer_tru_htlc(&script, 10_000, &hash160, &claim_pk, 100_000_000, 1780000000);
    assert!(matches!(underfunded_res, Err(HtlcValidationError::Underfunded { .. })));

    // Timelock expired / too short
    let timelock_res = validate_buyer_tru_htlc(&script, 100_000_000, &hash160, &claim_pk, 100_000_000, 1800000000);
    assert!(matches!(timelock_res, Err(HtlcValidationError::TimelockExpiredOrTooShort { .. })));
}

#[test]
fn test_calculate_asymmetric_timelock() {
    let now = 1_000_000;

    // 1. 5-hour first lock -> 3-hour delta, 2 hours remaining on second lock
    let first_tl = now + 18000;
    let second_tl = calculate_asymmetric_timelock(first_tl, now).expect("Should compute asymmetric timelock");
    assert_eq!(second_tl, first_tl - 10800);
    assert_eq!(second_tl - now, 7200);

    // 2. 4-hour first lock -> 2-hour delta, 2 hours remaining on second lock
    let first_tl = now + 14400;
    let second_tl = calculate_asymmetric_timelock(first_tl, now).expect("Should compute asymmetric timelock");
    assert_eq!(second_tl, first_tl - 7200);
    assert_eq!(second_tl - now, 7200);

    // 3. First lock too short (less than 3 hours remaining) -> must error
    let first_tl = now + 7200;
    assert!(calculate_asymmetric_timelock(first_tl, now).is_err());

    // 4. Already expired first lock -> must error
    let first_tl = now - 100;
    assert!(calculate_asymmetric_timelock(first_tl, now).is_err());
}

#[test]
fn test_quantum_wots_descriptor_parsing_and_resolution() {
    let mut raw_script = Vec::with_capacity(69);
    raw_script.push(0x51);
    raw_script.push(32);
    raw_script.extend_from_slice(&[0x11u8; 32]);
    raw_script.push(32);
    raw_script.extend_from_slice(&[0x22u8; 32]);
    raw_script.push(0xbb);
    raw_script.push(0x51);
    assert_eq!(raw_script.len(), 69);

    let digest = crate::core::keys::sha256(&raw_script);
    let checksum = hex::encode(&digest[..8]);
    let descriptor = format!("truq1:{}:{}", hex::encode(&raw_script), checksum);

    assert_eq!(descriptor.len(), 161);
    assert!(is_valid_tru_destination(&descriptor));

    let resolved_spk = address_to_script_pubkey(&descriptor).expect("Valid quantum descriptor");
    assert_eq!(resolved_spk, raw_script);

    let hex_spk = tru_address_to_spk(&descriptor).expect("Valid spk hex");
    assert_eq!(hex_spk, hex::encode(&raw_script));

    // Corrupted checksum must fail
    let bad_descriptor = format!("truq1:{}:0011223344556677", hex::encode(&raw_script));
    assert!(!is_valid_tru_destination(&bad_descriptor));
    assert!(address_to_script_pubkey(&bad_descriptor).is_err());
}

#[test]
fn test_inspect_canonical_htlc_script_secp256k1_point_validation() {
    let hash160 = [0x55u8; 20];
    let valid_pk1 = [0x02u8; 33];
    let valid_pk2 = [0x03u8; 33];
    let mut invalid_pk = [0x00u8; 33]; // Invalid prefix 0x00
    invalid_pk[0] = 0x04; // Uncompressed prefix in 33-byte slot is also invalid

    // Valid script
    let valid_script = build_canonical_htlc_script(&hash160, &valid_pk1, &valid_pk2, 1790000000);
    assert!(inspect_canonical_htlc_script(&valid_script).is_some());

    // Invalid claim pubkey prefix
    let bad_claim_script = build_canonical_htlc_script(&hash160, &invalid_pk, &valid_pk2, 1790000000);
    assert!(inspect_canonical_htlc_script(&bad_claim_script).is_none());

    // Invalid refund pubkey prefix
    let bad_refund_script = build_canonical_htlc_script(&hash160, &valid_pk1, &invalid_pk, 1790000000);
    assert!(inspect_canonical_htlc_script(&bad_refund_script).is_none());

    // All-zero hash160 rejected
    let bad_hash_script = build_canonical_htlc_script(&[0u8; 20], &valid_pk1, &valid_pk2, 1790000000);
    assert!(inspect_canonical_htlc_script(&bad_hash_script).is_none());

    // Zero timelock rejected
    let bad_tl_script = build_canonical_htlc_script(&hash160, &valid_pk1, &valid_pk2, 0);
    assert!(inspect_canonical_htlc_script(&bad_tl_script).is_none());

    // Identical claim and refund pubkeys rejected
    let bad_ident_script = build_canonical_htlc_script(&hash160, &valid_pk1, &valid_pk1, 1790000000);
    assert!(inspect_canonical_htlc_script(&bad_ident_script).is_none());
}

#[test]
fn test_parse_quantum_descriptor_rejects_non_ascii_safely_and_strip_0x() {
    // VULN-357: Multi-byte UTF-8 input with matching byte length must not panic on byte slicing
    let utf8_payload = format!("pqh:{}", "\u{00E9}".repeat(32));
    assert!(parse_tru_quantum_descriptor(&utf8_payload).is_none());
    let utf8_wots = format!("wots:{}", "\u{00E9}".repeat(20));
    assert!(parse_tru_quantum_descriptor(&utf8_wots).is_none());

    assert_eq!(crate::core::strip_0x_prefix("  0xAbCd  "), "AbCd");
    assert_eq!(crate::core::strip_0x_prefix("  0X1234  "), "1234");
    assert_eq!(crate::core::strip_0x_prefix("  deadbeef  "), "deadbeef");
}

#[test]
fn test_normalize_first_lock_timelock_enforces_responder_window() {
    let now = 1_750_000_000u32;
    // 7201s..11099s remaining is too tight for responder MIN_FIRST_LOCK_REMAINING_SECS + confirmation buffer
    assert_eq!(normalize_first_lock_timelock(now + 7201, now), now + DEFAULT_FIRST_LOCK_TIMELOCK_SECS);
    assert_eq!(normalize_first_lock_timelock(now + 10900, now), now + DEFAULT_FIRST_LOCK_TIMELOCK_SECS);
    // >= 11100s remaining is preserved up to MAX_HTLC_TIMELOCK_SECS
    assert_eq!(normalize_first_lock_timelock(now + 14400, now), now + 14400);
    assert_eq!(normalize_first_lock_timelock(now + 31_536_000, now), now + MAX_HTLC_TIMELOCK_SECS);
}

#[test]
fn test_extract_htlc_secret_from_scriptsig_variants() {
    let secret = [0x33u8; 32];
    let h160 = hex::encode(crate::core::keys::hash160(&secret));
    let dummy_sig = vec![0x30u8; 70];

    // 1. Canonical <sig> <0x20> <secret> <OP_1 (0x51)>
    let mut s1 = vec![dummy_sig.len() as u8];
    s1.extend_from_slice(&dummy_sig);
    s1.push(0x20);
    s1.extend_from_slice(&secret);
    s1.push(0x51);
    assert_eq!(extract_htlc_secret_from_scriptsig(&hex::encode(&s1), &h160), Some(hex::encode(secret)));

    // 2. Evading opcode OP_2 (0x52) instead of OP_1 (0x51)
    let mut s2 = s1.clone();
    *s2.last_mut().unwrap() = 0x52;
    assert_eq!(extract_htlc_secret_from_scriptsig(&hex::encode(&s2), &h160), Some(hex::encode(secret)));

    // 3. Evading push OP_PUSHDATA1 (0x4c 0x20) + minimal push (0x01 0x01)
    let mut s3 = vec![dummy_sig.len() as u8];
    s3.extend_from_slice(&dummy_sig);
    s3.push(0x4c);
    s3.push(0x20);
    s3.extend_from_slice(&secret);
    s3.push(0x01);
    s3.push(0x01);
    assert_eq!(extract_htlc_secret_from_scriptsig(&hex::encode(&s3), &h160), Some(hex::encode(secret)));

    // 4. Refund branch OP_0 (0x00) must return None
    let mut s4 = s1.clone();
    *s4.last_mut().unwrap() = 0x00;
    assert_eq!(extract_htlc_secret_from_scriptsig(&hex::encode(&s4), &h160), None);

    // 5. Wrong hash160 must return None
    assert_eq!(extract_htlc_secret_from_scriptsig(&hex::encode(&s2), &"ff".repeat(20)), None);

    // 6. BIP-65 height-range timelocks (< 500_000_000) rejected when enforcing timelock bounds
    let height_script = build_canonical_htlc_script(&[0xabu8; 20], &[0x02u8; 33], &[0x03u8; 33], 100_000);
    assert!(matches!(
        validate_buyer_tru_htlc(&height_script, 100_000_000, &[0xabu8; 20], &[0x02u8; 33], 100_000_000, 1),
        Err(HtlcValidationError::TimelockExpiredOrTooShort { .. })
    ));
    assert!(calculate_asymmetric_timelock(u32::MAX, u32::MAX - 10_800).is_err());

    // 7. TRU-Core consensus parity: [0x80] is truthy (first byte != 0), trailing OP_NOP & OP_CAT split secret
    let mut s_neg_zero = vec![dummy_sig.len() as u8];
    s_neg_zero.extend_from_slice(&dummy_sig);
    s_neg_zero.push(0x20);
    s_neg_zero.extend_from_slice(&secret);
    s_neg_zero.extend_from_slice(&[0x01, 0x80]);
    assert_eq!(
        extract_htlc_secret_from_scriptsig(&hex::encode(&s_neg_zero), &h160),
        Some(hex::encode(secret)),
        "TRU-Core treats [0x80] as truthy in OP_IF; extractor must recover secret"
    );

    let mut s_nop = s1.clone();
    s_nop.push(0x61); // OP_NOP
    s_nop.push(0xbd); // OP_UPGRADE_NOP3
    assert_eq!(
        extract_htlc_secret_from_scriptsig(&hex::encode(&s_nop), &h160),
        Some(hex::encode(secret)),
        "Trailing OP_NOP/OP_UPGRADE_NOP must not hide preimage"
    );

    let mut s_cat = vec![dummy_sig.len() as u8];
    s_cat.extend_from_slice(&dummy_sig);
    s_cat.push(0x10);
    s_cat.extend_from_slice(&secret[..16]);
    s_cat.push(0x10);
    s_cat.extend_from_slice(&secret[16..]);
    s_cat.push(0x7e); // OP_CAT
    s_cat.push(0x51); // OP_1
    assert_eq!(
        extract_htlc_secret_from_scriptsig(&hex::encode(&s_cat), &h160),
        Some(hex::encode(secret)),
        "OP_CAT-spliced secret in scriptSig must be extracted"
    );
}

#[test]
fn test_p0_scriptsig_vm_consensus_opcodes_and_bypass_defenses() {
    let secret = [0x42u8; 32];
    let h160 = hex::encode(crate::core::keys::hash160(&secret));

    // 1. OP_CAT-spliced secret + OP_1 OP_1 OP_EQUAL as truthy branch selector (previous parser failed!)
    let mut s_eq = vec![0x46];
    s_eq.extend_from_slice(&[0x30u8; 70]);
    s_eq.push(0x10);
    s_eq.extend_from_slice(&secret[..16]);
    s_eq.push(0x10);
    s_eq.extend_from_slice(&secret[16..]);
    s_eq.push(0x7e); // OP_CAT
    s_eq.push(0x51); // OP_1
    s_eq.push(0x51); // OP_1
    s_eq.push(0x87); // OP_EQUAL -> pushes 0x01 (truthy)
    assert_eq!(
        extract_htlc_secret_from_scriptsig(&hex::encode(&s_eq), &h160),
        Some(hex::encode(secret)),
        "OP_CAT + OP_1 OP_1 OP_EQUAL claim scriptSig must extract secret"
    );

    // 2. OP_1 OP_RETURN + trailing dead OP_0 must NOT suppress secret extraction
    let mut s_ret = vec![0x46];
    s_ret.extend_from_slice(&[0x30u8; 70]);
    s_ret.push(0x20);
    s_ret.extend_from_slice(&secret);
    s_ret.push(0x51); // OP_1 (truthy claim branch)
    s_ret.push(0x6a); // OP_RETURN (early exit keeping stack [sig, secret, 0x01])
    s_ret.push(0x00); // trailing dead OP_0 bait
    assert_eq!(
        extract_htlc_secret_from_scriptsig(&hex::encode(&s_ret), &h160),
        Some(hex::encode(secret)),
        "OP_1 OP_RETURN + trailing OP_0 must recover secret"
    );

    // 3. OP_1 OP_HALT (0xfc) + trailing dead OP_0 must NOT suppress secret extraction
    let mut s_halt = vec![0x46];
    s_halt.extend_from_slice(&[0x30u8; 70]);
    s_halt.push(0x20);
    s_halt.extend_from_slice(&secret);
    s_halt.push(0x51); // OP_1 (truthy claim branch)
    s_halt.push(0xfc); // OP_HALT
    s_halt.push(0x00); // trailing dead OP_0 bait
    assert_eq!(
        extract_htlc_secret_from_scriptsig(&hex::encode(&s_halt), &h160),
        Some(hex::encode(secret)),
        "OP_1 OP_HALT + trailing OP_0 must recover secret"
    );

    // 4. OP_CAT followed by context-dependent OP_BLOCKTIME (0xb3) must recover secret from partial VM stack
    let mut s_ctx = vec![0x10];
    s_ctx.extend_from_slice(&secret[..16]);
    s_ctx.push(0x10);
    s_ctx.extend_from_slice(&secret[16..]);
    s_ctx.push(0x7e); // OP_CAT
    s_ctx.push(0xb3); // OP_BLOCKTIME (context-dependent -> Err(partial_stack))
    s_ctx.push(0x00); // trailing 0x00 bait
    assert_eq!(
        extract_htlc_secret_from_scriptsig(&hex::encode(&s_ctx), &h160),
        Some(hex::encode(secret)),
        "OP_CAT + OP_BLOCKTIME partial stack must recover spliced secret"
    );

    // 5. OP_IF / OP_ELSE / OP_ENDIF truthy branch with OP_CAT
    let mut s_if = vec![0x51, 0x63]; // OP_1 OP_IF
    s_if.push(0x10);
    s_if.extend_from_slice(&secret[..16]);
    s_if.push(0x10);
    s_if.extend_from_slice(&secret[16..]);
    s_if.push(0x7e); // OP_CAT
    s_if.push(0x67); // OP_ELSE
    s_if.push(0x00);
    s_if.push(0x68); // OP_ENDIF
    s_if.push(0x51); // OP_1
    assert_eq!(
        extract_htlc_secret_from_scriptsig(&hex::encode(&s_if), &h160),
        Some(hex::encode(secret)),
        "OP_IF/OP_ELSE/OP_ENDIF claim scriptSig must extract secret"
    );

    // 6. Legitimate refund scriptSig (`<sig> <secret_bait> OP_0`) must STILL return None!
    let mut s_refund = vec![0x46];
    s_refund.extend_from_slice(&[0x30u8; 70]);
    s_refund.push(0x20);
    s_refund.extend_from_slice(&secret);
    s_refund.push(0x00); // OP_0 (falsy refund branch)
    assert_eq!(
        extract_htlc_secret_from_scriptsig(&hex::encode(&s_refund), &h160),
        None,
        "Genuine refund branch (top of stack OP_0) must return None"
    );

    // 7. OP_1NEGATE (0x4f) is NOT implemented in TRU-Core -> eval rejects cleanly while fallback still protects raw 32B secret
    let mut s_1neg = vec![0x20];
    s_1neg.extend_from_slice(&secret);
    s_1neg.push(0x4f); // OP_1NEGATE (unsupported in TRU-Core)
    assert_eq!(
        extract_htlc_secret_from_scriptsig(&hex::encode(&s_1neg), &h160),
        Some(hex::encode(secret))
    );

    // 8. TRU-Core consensus parity: OP_SHA3 (NIST SHA3-256), OP_ADD (fixed 8-byte LE), OP_HASHBLAKE2B, and OP_GAS OP_DROP before OP_CAT
    {
        use sha3::Digest;
        let seed = b"truswap-sha3-nist-secret-seed";
        let sha3_secret: [u8; 32] = sha3::Sha3_256::digest(seed).into();
        let sha3_h160 = hex::encode(crate::core::keys::hash160(&sha3_secret));
        let mut s_sha3 = vec![seed.len() as u8];
        s_sha3.extend_from_slice(seed);
        s_sha3.push(0xf6); // OP_SHA3 (NIST SHA3-256)
        s_sha3.push(0x51); // OP_1
        assert_eq!(
            extract_htlc_secret_from_scriptsig(&hex::encode(&s_sha3), &sha3_h160),
            Some(hex::encode(sha3_secret)),
            "OP_SHA3 must use NIST SHA3-256 matching TRU-Core EVP_sha3_256"
        );

        let b2_secret = blake2b_256(seed);
        let b2_h160 = hex::encode(crate::core::keys::hash160(&b2_secret));
        let mut s_b2 = vec![seed.len() as u8];
        s_b2.extend_from_slice(seed);
        s_b2.push(0xf5); // OP_HASHBLAKE2B
        s_b2.push(0x51);
        assert_eq!(
            extract_htlc_secret_from_scriptsig(&hex::encode(&s_b2), &b2_h160),
            Some(hex::encode(b2_secret)),
            "OP_HASHBLAKE2B must compute 32-byte BLAKE2b-256"
        );

        // OP_ADD emits fixed 8-byte LE even when high bytes are 0
        let mut add_secret = [0x22u8; 32];
        add_secret[..8].copy_from_slice(&42u64.to_le_bytes());
        let add_h160 = hex::encode(crate::core::keys::hash160(&add_secret));
        let mut s_add = vec![0x01, 41, 0x51, 0x93]; // 41 + 1 -> 8-byte LE [42,0,0,0,0,0,0,0]
        s_add.push(24);
        s_add.extend_from_slice(&add_secret[8..]);
        s_add.push(0x7e); // OP_CAT -> 32-byte add_secret
        s_add.push(0x51);
        assert_eq!(
            extract_htlc_secret_from_scriptsig(&hex::encode(&s_add), &add_h160),
            Some(hex::encode(add_secret)),
            "OP_ADD must emit fixed 8-byte LE matching TRU-Core u64le"
        );

        // Context opcode OP_GAS OP_DROP BEFORE OP_CAT must NOT abort VM
        let mut s_gas = vec![0xfb, 0x75]; // OP_GAS OP_DROP
        s_gas.push(0x10);
        s_gas.extend_from_slice(&secret[..16]);
        s_gas.push(0x10);
        s_gas.extend_from_slice(&secret[16..]);
        s_gas.push(0x7e); // OP_CAT
        s_gas.push(0x51);
        assert_eq!(
            extract_htlc_secret_from_scriptsig(&hex::encode(&s_gas), &h160),
            Some(hex::encode(secret)),
            "OP_GAS OP_DROP before OP_CAT must not block secret extraction"
        );

        // P0-6 regression 1: OP_CHECKMULTISIGVERIFY pops legacy dummy element (stack stays aligned for OP_CAT)
        let mut s_msig = vec![
            0x00, // dummy
            0x01, 0xaa, // sig1
            0x51, // m=1
            0x01, 0xbb, // pub1
            0x51, // n=1
            0xaf, // OP_CHECKMULTISIGVERIFY
        ];
        s_msig.push(0x10);
        s_msig.extend_from_slice(&secret[..16]);
        s_msig.push(0x10);
        s_msig.extend_from_slice(&secret[16..]);
        s_msig.push(0x7e); // OP_CAT
        s_msig.push(0x51);
        assert_eq!(
            extract_htlc_secret_from_scriptsig(&hex::encode(&s_msig), &h160),
            Some(hex::encode(secret)),
            "OP_CHECKMULTISIGVERIFY must pop dummy element before OP_CAT"
        );

        // P0-6 regression 2: OP_CHECKWOTSVERIFY pops 4 items (root, seed, version, signature)
        let mut s_wots = vec![0x51, 0x51, 0x51, 0x51, 0xbb]; // 4 items + OP_CHECKWOTSVERIFY
        s_wots.push(0x10);
        s_wots.extend_from_slice(&secret[..16]);
        s_wots.push(0x10);
        s_wots.extend_from_slice(&secret[16..]);
        s_wots.push(0x7e); // OP_CAT
        s_wots.push(0x51);
        assert_eq!(
            extract_htlc_secret_from_scriptsig(&hex::encode(&s_wots), &h160),
            Some(hex::encode(secret)),
            "OP_CHECKWOTSVERIFY must pop 4 items before OP_CAT"
        );

        // P0-6 regression 3: OP_CHECKSIG branch inversion (invalid sig -> false in TRU-Core -> OP_NOTIF branch takes claim)
        let mut s_inv = vec![0x00, 0x00, 0xac, 0x64]; // empty sig + empty pubkey + OP_CHECKSIG + OP_NOTIF
        s_inv.push(0x10);
        s_inv.extend_from_slice(&secret[..16]);
        s_inv.push(0x10);
        s_inv.extend_from_slice(&secret[16..]);
        s_inv.push(0x7e); // OP_CAT
        s_inv.push(0x51); // OP_1
        s_inv.push(0x67); // OP_ELSE
        s_inv.push(0x00); // OP_0 bait (if VM took wrong branch, must NOT classify as proven refund!)
        s_inv.push(0x68); // OP_ENDIF
        assert_eq!(
            extract_htlc_secret_from_scriptsig(&hex::encode(&s_inv), &h160),
            Some(hex::encode(secret)),
            "Tainted OP_CHECKSIG OP_NOTIF branch must still recover spliced secret"
        );
    }
}

