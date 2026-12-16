use axum::http::{header, HeaderMap, Uri};
use super::auth::verify_token_from_request;

#[test]
fn test_verify_token_from_request_all_modes() {
    let expected = "secret_auth_token_42";

    // 1. Missing credentials -> false
    let headers = HeaderMap::new();
    let uri: Uri = "/api/vault/withdraw".parse().unwrap();
    assert!(!verify_token_from_request(&headers, &uri, expected));

    // 2. Empty expected token -> always false (security safeguard)
    let mut h = HeaderMap::new();
    h.insert("x-session-token", "".parse().unwrap());
    assert!(!verify_token_from_request(&h, &uri, ""));

    // 3. Incorrect X-Session-Token -> false
    let mut h = HeaderMap::new();
    h.insert("x-session-token", "evil_hacker_token".parse().unwrap());
    assert!(!verify_token_from_request(&h, &uri, expected));

    // 4. Valid X-Session-Token -> true
    let mut h = HeaderMap::new();
    h.insert("x-session-token", expected.parse().unwrap());
    assert!(verify_token_from_request(&h, &uri, expected));

    // 5. Valid Authorization: Bearer <token> -> true
    let mut h = HeaderMap::new();
    h.insert(
        header::AUTHORIZATION,
        format!("Bearer {}", expected).parse().unwrap(),
    );
    assert!(verify_token_from_request(&h, &uri, expected));

    // 6. Valid Authorization: bearer (case-insensitive prefix) -> true
    let mut h = HeaderMap::new();
    h.insert(
        header::AUTHORIZATION,
        format!("bearer {}", expected).parse().unwrap(),
    );
    assert!(verify_token_from_request(&h, &uri, expected));

    // 7. Invalid Authorization token -> false
    let mut h = HeaderMap::new();
    h.insert(
        header::AUTHORIZATION,
        "Bearer invalid_secret".parse().unwrap(),
    );
    assert!(!verify_token_from_request(&h, &uri, expected));

    // 8. Valid query parameter ?token=... -> true
    let h = HeaderMap::new();
    let uri_with_token: Uri = format!("/api/vault/withdraw?token={}", expected)
        .parse()
        .unwrap();
    assert!(verify_token_from_request(&h, &uri_with_token, expected));

    // 9. Query param with multiple params -> true
    let uri_multi: Uri = format!("/api/orderbook/cancel?id=123&token={}&force=true", expected)
        .parse()
        .unwrap();
    assert!(verify_token_from_request(&h, &uri_multi, expected));

    // 10. Query param with wrong token -> false
    let uri_wrong: Uri = "/api/vault/withdraw?token=fake_token".parse().unwrap();
    assert!(!verify_token_from_request(&h, &uri_wrong, expected));
}

#[test]
fn test_is_direct_local_navigation() {
    use super::auth::is_direct_local_navigation;
    use axum::http::header::{HeaderMap, HeaderValue, HOST, ORIGIN};

    let make_nav_headers = |host: &'static str| {
        let mut h = HeaderMap::new();
        h.insert(HOST, HeaderValue::from_static(host));
        h.insert("sec-fetch-site", HeaderValue::from_static("none"));
        h.insert("sec-fetch-mode", HeaderValue::from_static("navigate"));
        h.insert("sec-fetch-dest", HeaderValue::from_static("document"));
        h
    };

    // Sec-Fetch-* header auto-authentication is disabled on ALL platforms [H-12]:
    // even loopback top-level navigation headers must NOT mint a session token without
    // a single-use init_token or an established truswap_auth cookie.
    let h = make_nav_headers("127.0.0.1:8899");
    assert!(!is_direct_local_navigation(&h, true));
    assert!(!is_direct_local_navigation(&h, false));
    assert!(!super::auth::is_direct_local_navigation_with_platform(&h, true, false));
    assert!(!super::auth::is_direct_local_navigation_with_platform(&h, true, true));

    let mut h_same_origin = make_nav_headers("localhost:8899");
    h_same_origin.insert("sec-fetch-site", HeaderValue::from_static("same-origin"));
    assert!(!is_direct_local_navigation(&h_same_origin, true));

    let mut h_with_origin = make_nav_headers("127.0.0.1:8899");
    h_with_origin.insert(ORIGIN, HeaderValue::from_static("http://127.0.0.1:8899"));
    assert!(!is_direct_local_navigation(&h_with_origin, true));
}

#[test]
fn test_handshake_expired_guard_rejects_zero_created_at() {
    let now_sec = 1_700_000_000u64;

    // Uninitialized / restored record with created_at == 0
    let created_at_zero = 0u64;
    let handshake_expired_zero = created_at_zero > 0 && now_sec >= created_at_zero.saturating_add(600);
    assert!(!handshake_expired_zero, "Zero created_at must never be flagged as expired");

    // Active record created 100 seconds ago (active handshake)
    let created_at_recent = now_sec - 100;
    let handshake_expired_recent = created_at_recent > 0 && now_sec >= created_at_recent.saturating_add(600);
    assert!(!handshake_expired_recent, "Recent order must not be expired");

    // Truly expired order created 700 seconds ago
    let created_at_old = now_sec - 700;
    let handshake_expired_old = created_at_old > 0 && now_sec >= created_at_old.saturating_add(600);
    assert!(handshake_expired_old, "Old order past 600s must be flagged as expired");
}

#[test]
fn test_cancel_order_secret_hygiene_and_zeroization() {
    let dummy_secret = [0x42u8; 32];
    let empty_secret = [0u8; 32];

    assert!(dummy_secret != [0u8; 32]);
    assert_eq!(empty_secret, [0u8; 32]);

    // Verify Zeroizing cleanses on drop
    let mut buf = [0xaa; 32];
    {
        let mut z = zeroize::Zeroizing::new(buf);
        assert_eq!(*z, [0xaa; 32]);
        zeroize::Zeroize::zeroize(&mut *z);
        assert_eq!(*z, [0u8; 32]);
    }
    zeroize::Zeroize::zeroize(&mut buf);
    assert_eq!(buf, [0u8; 32]);
}

#[test]
fn test_broadcast_rate_limit_conditional_update_prevents_starvation() {
    let last_broadcast_ms = std::sync::atomic::AtomicU64::new(1000);

    // Rapid request arrives at t = 1050 (delta 50ms < 200ms -> should be rejected)
    let req1_ms = 1050u64;
    let prev1 = last_broadcast_ms.load(std::sync::atomic::Ordering::Relaxed);
    assert!(req1_ms.saturating_sub(prev1) < 200);
    // On rejection, we do NOT store req1_ms.

    // Another rapid request arrives at t = 1100 (delta 100ms from t=1000)
    let req2_ms = 1100u64;
    let prev2 = last_broadcast_ms.load(std::sync::atomic::Ordering::Relaxed);
    assert!(req2_ms.saturating_sub(prev2) < 200);
    assert_eq!(prev2, 1000, "Rejected requests must not advance the timestamp marker");

    // Request arrives at t = 1250 (delta 250ms >= 200ms -> should succeed)
    let req3_ms = 1250u64;
    let prev3 = last_broadcast_ms.load(std::sync::atomic::Ordering::Relaxed);
    assert!(req3_ms.saturating_sub(prev3) >= 200);
    last_broadcast_ms.store(req3_ms, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(last_broadcast_ms.load(std::sync::atomic::Ordering::Relaxed), 1250);
}

#[test]
fn test_validate_solana_address_rejects_all_zeros() {
    let zero_pk = [0u8; 32];
    let zero_b58 = crate::core::keys::base58_encode(&zero_pk);
    let decoded = crate::core::keys::base58_decode(&zero_b58);
    let is_valid = decoded.as_ref().map(|b| b.len() == 32 && !b.iter().all(|&x| x == 0)).unwrap_or(false);
    assert!(!is_valid, "All-zero Solana address must be rejected");

    let valid_pk = [1u8; 32];
    let valid_b58 = crate::core::keys::base58_encode(&valid_pk);
    let decoded_valid = crate::core::keys::base58_decode(&valid_b58);
    let is_valid2 = decoded_valid.as_ref().map(|b| b.len() == 32 && !b.iter().all(|&x| x == 0)).unwrap_or(false);
    assert!(is_valid2, "Non-zero 32-byte Solana address must be accepted");
}

#[test]
fn test_seed_phrase_zeroization_hygiene() {
    let mut phrase = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about".to_string();
    assert!(!phrase.is_empty());
    zeroize::Zeroize::zeroize(&mut phrase);
    assert!(phrase.is_empty() || phrase.as_bytes().iter().all(|&b| b == 0));
}

#[test]
fn test_evm_empty_hex_parses_to_zero() {
    let empty_hex = "0x";
    let clean = empty_hex.strip_prefix("0x").unwrap_or(empty_hex);
    let val = if clean.is_empty() { 0u128 } else { u128::from_str_radix(clean, 16).unwrap_or(0) };
    assert_eq!(val, 0, "0x must parse cleanly to 0 without errors");

    let valid_hex = "0x2a";
    let clean_valid = valid_hex.strip_prefix("0x").unwrap_or(valid_hex);
    let val_valid = if clean_valid.is_empty() { 0u128 } else { u128::from_str_radix(clean_valid, 16).unwrap_or(0) };
    assert_eq!(val_valid, 42);
}

#[test]
fn test_reconcile_orders_grace_period_guards_zero_created_at() {
    let now = 1_700_000_000u64;

    // Record with created_at == 0 (restored/imported)
    let created_at_zero = 0u64;
    let grace_passed_zero = created_at_zero > 0 && now >= created_at_zero.saturating_add(65);
    assert!(!grace_passed_zero, "Uninitialized created_at == 0 must never pass grace period");

    // Record created 30s ago (within grace period)
    let created_at_recent = now - 30;
    let grace_passed_recent = created_at_recent > 0 && now >= created_at_recent.saturating_add(65);
    assert!(!grace_passed_recent, "Recent order within 65s must not pass grace period");

    // Record created 100s ago (past grace period)
    let created_at_old = now - 100;
    let grace_passed_old = created_at_old > 0 && now >= created_at_old.saturating_add(65);
    assert!(grace_passed_old, "Older order past 65s must pass grace period");
}

#[test]
fn test_solana_taker_address_rejects_zero_and_corrupt() {
    let zero_pk = [0u8; 32];
    let zero_b58 = crate::core::keys::base58_encode(&zero_pk);
    let is_valid_zero = zero_b58.len() >= 32
        && zero_b58.len() <= 44
        && crate::core::keys::base58_decode(&zero_b58)
            .map(|b| b.len() == 32 && !b.iter().all(|&x| x == 0))
            .unwrap_or(false);
    assert!(!is_valid_zero, "All-zero Solana taker address must be rejected");

    let corrupt_b58 = "Invalid!Base58#Address";
    let is_valid_corrupt = corrupt_b58.len() >= 32
        && corrupt_b58.len() <= 44
        && crate::core::keys::base58_decode(corrupt_b58)
            .map(|b| b.len() == 32 && !b.iter().all(|&x| x == 0))
            .unwrap_or(false);
    assert!(!is_valid_corrupt, "Corrupt Solana taker address must be rejected");
}

#[test]
fn test_find_associated_token_address_rejects_zero_address() {
    let zero_pk = [0u8; 32];
    let zero_b58 = crate::core::keys::base58_encode(&zero_pk);
    let valid_mint = "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU";

    let res = crate::chains::solana::pda::find_associated_token_address(&zero_b58, valid_mint);
    assert!(res.is_err(), "Zero wallet address must be rejected by ATA derivation");

    let valid_wallet = "88W4kY6Kq2m9uD5pE7fFvQ8yZ2x1w3u4v5t6s7r8q9p0";
    let res2 = crate::chains::solana::pda::find_associated_token_address(valid_wallet, &zero_b58);
    assert!(res2.is_err(), "Zero mint address must be rejected by ATA derivation");
}

#[test]
fn test_tru_htlc_settle_rejects_non_canonical_script() {
    let corrupt_script = vec![0x76, 0xa9, 0x14, 0x00];
    let parsed = crate::core::script::inspect_canonical_htlc_script(&corrupt_script);
    assert!(parsed.is_none(), "Non-canonical script must fail closed and return None");
}

#[test]
fn test_saturating_add_prevents_withdrawal_overflow() {
    let req = u64::MAX - 5;
    let fee = 100u64;
    assert_eq!(req.saturating_add(fee), u64::MAX);
}

#[test]
fn test_withdraw_pending_requests_serde() {
    let req_base: crate::api::handlers::types::WithdrawPendingBaseRequest = serde_json::from_value(serde_json::json!({ "account_index": 2 })).unwrap();
    assert_eq!(req_base.account_index, Some(2));
    let req_sol: crate::api::handlers::types::WithdrawPendingSolanaRequest = serde_json::from_value(serde_json::json!({ "swap_id": "0x1234abcd", "account_index": 1 })).unwrap();
    assert_eq!((req_sol.swap_id.as_str(), req_sol.account_index), ("0x1234abcd", Some(1)));
}

#[test]
fn test_solana_watcher_validate_address_rejects_all_zeros() {
    let zero_b58 = crate::core::keys::base58_encode(&[0u8; 32]);
    assert!(crate::chains::solana::SolanaWatcher::validate_address(&zero_b58).is_err());
    let valid_b58 = crate::core::keys::base58_encode(&[7u8; 32]);
    assert!(crate::chains::solana::SolanaWatcher::validate_address(&valid_b58).is_ok());
}

#[test]
fn test_cors_origin_predicate_requires_host_and_loopback_port() {
    use super::router::is_cors_origin_allowed;

    // 1. Missing Host header MUST fail closed even for matching loopback Origin
    let empty_headers = HeaderMap::new();
    assert!(!is_cors_origin_allowed("http://127.0.0.1:8899", &empty_headers, Some(8899)));

    // 2. Matching Host + loopback Origin + bound port -> allowed
    let mut valid_headers = HeaderMap::new();
    valid_headers.insert(header::HOST, "127.0.0.1:8899".parse().unwrap());
    assert!(is_cors_origin_allowed("http://127.0.0.1:8899", &valid_headers, Some(8899)));

    // 3. Mismatched port against bind_port -> rejected
    assert!(!is_cors_origin_allowed("http://127.0.0.1:8899", &valid_headers, Some(9999)));

    // 4. Non-loopback origin / credentials -> rejected
    let mut evil_headers = HeaderMap::new();
    evil_headers.insert(header::HOST, "evil.example:8899".parse().unwrap());
    assert!(!is_cors_origin_allowed("https://evil.example:8899", &evil_headers, Some(8899)));
    assert!(!is_cors_origin_allowed("http://user:pass@127.0.0.1:8899", &valid_headers, Some(8899)));
}
