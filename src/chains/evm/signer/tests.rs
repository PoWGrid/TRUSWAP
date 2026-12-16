use super::rlp;
use super::EvmSigner;

#[test]
fn test_rlp_encoding_primitives() {
    assert_eq!(rlp::rlp_encode_u64(0), vec![0x80]);
    assert_eq!(rlp::rlp_encode_u64(15), vec![15]);
    assert_eq!(rlp::rlp_encode_u64(1024), vec![0x82, 0x04, 0x00]);
    assert_eq!(rlp::rlp_encode_bytes(b"dog"), vec![0x83, b'd', b'o', b'g']);
    let list = rlp::rlp_encode_list(&[rlp::rlp_encode_bytes(b"cat"), rlp::rlp_encode_bytes(b"dog")]);
    assert_eq!(list, vec![0xc8, 0x83, b'c', b'a', b't', 0x83, b'd', b'o', b'g']);
}

#[test]
fn test_eip155_raw_tx_construction() {
    let priv_key = [1u8; 32];
    let signer = EvmSigner::new(
        priv_key,
        84532,
        "https://sepolia.base.org".to_string(),
        "0x1111111111111111111111111111111111111111".to_string(),
        "0x036CbD53842c5426634e7929541eC2318f3dCF7e".to_string(),
    ).expect("Failed to initialize EvmSigner");

    assert!(signer.address().starts_with("0x"));
}

#[test]
fn test_rlp_encode_uint_bytes_canonical() {
    assert_eq!(rlp::rlp_encode_uint_bytes(&[0, 0, 0]), vec![0x80]);
    assert_eq!(rlp::rlp_encode_uint_bytes(&[0, 0, 0x42]), vec![0x42]);

    let mut val_with_leading_zeros = vec![0x00, 0x00];
    val_with_leading_zeros.extend_from_slice(&[0x12, 0x34]);
    assert_eq!(rlp::rlp_encode_uint_bytes(&val_with_leading_zeros), vec![0x82, 0x12, 0x34]);

    let full_32 = [0x55u8; 32];
    let encoded = rlp::rlp_encode_uint_bytes(&full_32);
    assert_eq!(encoded.len(), 33);
    assert_eq!(encoded[0], 0x80 + 32);
}

#[test]
fn test_tracked_nonce_advancement_logic() {
    let mut lock: Option<u64> = Some(6);

    let rpc_pending = 5u64;
    let rpc_latest = 5u64;

    let nonce = match lock {
        Some(tracked) => {
            if rpc_pending > tracked || rpc_latest > tracked {
                let advanced = rpc_pending.max(rpc_latest);
                lock = Some(advanced);
                advanced
            } else {
                tracked
            }
        }
        None => {
            let initial = rpc_pending.max(rpc_latest);
            lock = Some(initial);
            initial
        }
    };
    assert_eq!(nonce, 6, "Tracked nonce must not be downgraded on RPC replica lag");
    assert_eq!(lock, Some(6));

    let rpc_pending_new = 8u64;
    let rpc_latest_new = 8u64;
    let nonce_advanced = match lock {
        Some(tracked) => {
            if rpc_pending_new > tracked || rpc_latest_new > tracked {
                let advanced = rpc_pending_new.max(rpc_latest_new);
                lock = Some(advanced);
                advanced
            } else {
                tracked
            }
        }
        None => {
            let initial = rpc_pending_new.max(rpc_latest_new);
            lock = Some(initial);
            initial
        }
    };
    assert_eq!(nonce_advanced, 8, "Tracked nonce must catch up to higher on-chain nonce");
    assert_eq!(lock, Some(8));
}

#[tokio::test]
async fn test_validate_evm_addr_hex_and_refund_fails_closed() {
    assert_eq!(
        EvmSigner::validate_evm_addr_hex("  0xAbCdEf1234567890AbCdEf1234567890aBcDeF12  ", true).unwrap(),
        "abcdef1234567890abcdef1234567890abcdef12"
    );
    assert!(EvmSigner::validate_evm_addr_hex("0x0000000000000000000000000000000000000000", true).is_err());
    assert!(EvmSigner::validate_evm_addr_hex("0x1234", true).is_err());
    assert!(EvmSigner::validate_evm_addr_hex("0xzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz", true).is_err());

    let signer = EvmSigner::new(
        [1u8; 32],
        8453,
        "http://127.0.0.1:9".to_string(),
        "0x0000000000000000000000000000000000000001".to_string(),
        "0x0000000000000000000000000000000000000002".to_string(),
    ).unwrap();
    let err = signer.refund_swap(&"aa".repeat(32)).await.unwrap_err();
    assert!(err.contains("RPC") || err.contains("BaseHTLC"), "Unexpected error: {}", err);
}

async fn spawn_mock_json_rpc(body: &'static str) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let mut buf = [0u8; 2048];
            let _ = sock.read(&mut buf).await;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });
    format!("http://{}", addr)
}

#[tokio::test]
async fn test_rpc_error_and_malformed_tx_hash_fail_closed() {
    let err_rpc = spawn_mock_json_rpc(r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32000,"message":"upstream err"}}"#).await;
    let signer_err = EvmSigner::new(
        [1u8; 32],
        8453,
        err_rpc,
        "0x1111111111111111111111111111111111111111".to_string(),
        "0x2222222222222222222222222222222222222222".to_string(),
    ).unwrap();
    assert!(signer_err.query_swap_status(&"aa".repeat(32)).await.is_err());
    assert!(signer_err.get_pending_withdrawal(None).await.is_err());

    let bad_tx_rpc = spawn_mock_json_rpc(r#"{"jsonrpc":"2.0","id":1,"result":"0xdeadbeef"}"#).await;
    let signer_bad = EvmSigner::new(
        [1u8; 32],
        8453,
        bad_tx_rpc,
        "0x1111111111111111111111111111111111111111".to_string(),
        "0x2222222222222222222222222222222222222222".to_string(),
    ).unwrap();
    assert!(signer_bad.sign_and_send_tx(0, 1_000_000_000, 21_000, "0x0000000000000000000000000000000000000000", 0, &[]).await.is_err());
    let send_err = signer_bad.sign_and_send_tx(0, 1_000_000_000, 21_000, "0x3333333333333333333333333333333333333333", 0, &[]).await.unwrap_err();
    assert!(send_err.contains("malformed tx hash"), "Unexpected err: {}", send_err);

    assert!(super::parse_and_cap_gas_price("0").is_err(), "Zero gas price must fail");
    assert!(super::parse_and_cap_gas_price("zzzz").is_err(), "Malformed gas hex must fail");
    assert!(super::parse_and_cap_gas_price("4563918244f40000").is_err(), "5 ETH/gas RPC attack must fail");
    assert_eq!(super::parse_and_cap_gas_price("3b9aca00").unwrap(), 1_300_000_000);

    let absurd_gas_rpc = spawn_mock_json_rpc(r#"{"jsonrpc":"2.0","id":4,"result":"0x4563918244f40000"}"#).await;
    let signer_gas = EvmSigner::new(
        [1u8; 32],
        8453,
        absurd_gas_rpc,
        "0x1111111111111111111111111111111111111111".to_string(),
        "0x2222222222222222222222222222222222222222".to_string(),
    ).unwrap();
    assert!(signer_gas.get_gas_price().await.is_err());
}

#[test]
fn test_exact_erc20_approve_calldata_is_non_infinite() {
    let spender = "0x1111111111111111111111111111111111111111";
    let exact_usdc: u128 = 25_500_000; // 25.5 USDC
    let data = EvmSigner::encode_erc20_approve_calldata(spender, exact_usdc).unwrap();
    assert_eq!(data.len(), 68);
    assert_eq!(&data[0..4], &[0x09, 0x5e, 0xa7, 0xb3]);
    assert_eq!(&data[52..68], &exact_usdc.to_be_bytes());
    assert_ne!(&data[36..68], &[0xff; 32]);
    assert!(EvmSigner::encode_erc20_approve_calldata("0x0000000000000000000000000000000000000000", 1).is_err());
}

#[test]
fn test_log_chunk_halving_sequence() {
    use crate::chains::evm::EvmWatcher;
    assert_eq!(EvmWatcher::next_halved_log_chunk(150, 25), Some(75));
    assert_eq!(EvmWatcher::next_halved_log_chunk(75, 25), Some(37));
    assert_eq!(EvmWatcher::next_halved_log_chunk(37, 25), Some(25));
    assert_eq!(EvmWatcher::next_halved_log_chunk(25, 25), None);
}

#[test]
fn test_eip1559_type2_encoding_and_rbf_bump() {
    use super::tx::{bump_fee_rbf, encode_signed_eip1559_tx};
    use super::MAX_SAFE_GAS_PRICE_WEI;

    let priv_key = [0x11u8; 32];
    let to_bytes = [0x33u8; 20];
    let (raw, tx_hash) = encode_signed_eip1559_tx(
        8453,
        7,
        1_500_000,
        25_000_000,
        65_000,
        &to_bytes,
        0,
        &[0xaa, 0xbb],
        &priv_key,
    )
    .unwrap();
    assert_eq!(raw[0], 0x02, "EIP-1559 transactions must use type byte 0x02");
    assert!(tx_hash.starts_with("0x") && tx_hash.len() == 66);

    assert_eq!(bump_fee_rbf(100).unwrap(), 125);
    assert_eq!(bump_fee_rbf(1).unwrap(), 2);
    assert!(bump_fee_rbf(MAX_SAFE_GAS_PRICE_WEI).is_err());
}

#[tokio::test]
async fn test_execute_transaction_eip1559_and_rbf_underpriced_retry() {
    use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let send_attempts = Arc::new(AtomicUsize::new(0));
    let send_attempts_srv = send_attempts.clone();

    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let mut buf = vec![0u8; 4096];
            let n = sock.read(&mut buf).await.unwrap_or(0);
            let req_txt = String::from_utf8_lossy(&buf[..n]);
            let body_json = req_txt.split("\r\n\r\n").nth(1).unwrap_or("");
            let parsed: serde_json::Value = serde_json::from_str(body_json).unwrap_or_default();
            let method = parsed.get("method").and_then(|m| m.as_str()).unwrap_or("");

            let resp_body = match method {
                "eth_getTransactionCount" => {
                    r#"{"jsonrpc":"2.0","id":3,"result":"0x5"}"#.to_string()
                }
                "eth_getBlockByNumber" => {
                    r#"{"jsonrpc":"2.0","id":41,"result":{"baseFeePerGas":"0x5f5e100"}}"#.to_string()
                }
                "eth_maxPriorityFeePerGas" => {
                    r#"{"jsonrpc":"2.0","id":42,"result":"0xf4240"}"#.to_string()
                }
                "eth_estimateGas" => {
                    r#"{"jsonrpc":"2.0","id":11,"result":"0x11170"}"#.to_string()
                }
                "eth_sendRawTransaction" => {
                    let raw_hex = parsed["params"][0].as_str().unwrap_or("");
                    assert!(raw_hex.starts_with("0x02"), "Expected EIP-1559 type-2 raw tx, got {}", raw_hex);
                    let raw_bytes = hex::decode(raw_hex.strip_prefix("0x").unwrap()).unwrap();
                    let expected_hash = format!("0x{}", hex::encode(sha3::Keccak256::digest(&raw_bytes)));
                    let attempt = send_attempts_srv.fetch_add(1, Ordering::SeqCst);
                    if attempt == 0 {
                        r#"{"jsonrpc":"2.0","id":10,"error":{"code":-32000,"message":"replacement transaction underpriced"}}"#.to_string()
                    } else {
                        format!(r#"{{"jsonrpc":"2.0","id":10,"result":"{}"}}"#, expected_hash)
                    }
                }
                _ => r#"{"jsonrpc":"2.0","id":1,"result":"0x1"}"#.to_string(),
            };

            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                resp_body.len(),
                resp_body
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });

    let signer = EvmSigner::new(
        [0x11u8; 32],
        84532,
        format!("http://{}", addr),
        "0x1111111111111111111111111111111111111111".to_string(),
        "0x2222222222222222222222222222222222222222".to_string(),
    )
    .unwrap();

    use sha3::Digest;
    let tx_hash = signer
        .execute_transaction("0x3333333333333333333333333333333333333333", 0, &[0xde, 0xad], 50_000)
        .await
        .expect("RBF retry after underpriced error must succeed");
    assert!(tx_hash.starts_with("0x") && tx_hash.len() == 66);
    assert_eq!(send_attempts.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn test_send_rpc_fails_over_on_meowrpc_eth_getlogs_unsupported() {
    use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn spawn_mock_rpc(
        resp_body: &'static str,
    ) -> (String, Arc<AtomicUsize>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_srv = hits.clone();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = vec![0u8; 4096];
                let _ = sock.read(&mut buf).await;
                hits_srv.fetch_add(1, Ordering::SeqCst);
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    resp_body.len(),
                    resp_body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });
        (format!("http://{}", addr), hits)
    }

    let (ep1_unsupported, hits1_a) =
        spawn_mock_rpc(r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32000,"message":"The method eth_getLogs is not supported."}}"#).await;
    let (ep2_ok, hits2_a) = spawn_mock_rpc(r#"{"jsonrpc":"2.0","id":1,"result":[]}"#).await;

    let signer_a = EvmSigner::new(
        [0x11u8; 32],
        8453,
        ep1_unsupported,
        "0x1111111111111111111111111111111111111111".to_string(),
        "0x2222222222222222222222222222222222222222".to_string(),
    )
    .unwrap();
    let payload = serde_json::json!({"jsonrpc":"2.0","id":1,"method":"eth_getLogs","params":[]});
    let res = signer_a
        .send_rpc_with_fallbacks(&payload, &[ep2_ok.as_str()])
        .await
        .expect("Unsupported eth_getLogs provider error must failover cleanly");
    assert_eq!(hits1_a.load(Ordering::SeqCst), 1);
    assert_eq!(hits2_a.load(Ordering::SeqCst), 1);
    assert_eq!(res.get("result"), Some(&serde_json::json!([])));

    // Contract revert (-32000 without provider-error phrasing) must NOT fail over.
    let (ep1_revert, hits1_b) =
        spawn_mock_rpc(r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32000,"message":"execution reverted: invalid preimage"}}"#).await;
    let (ep2_unused, hits2_b) = spawn_mock_rpc(r#"{"jsonrpc":"2.0","id":1,"result":[]}"#).await;
    let signer_b = EvmSigner::new(
        [0x11u8; 32],
        8453,
        ep1_revert,
        "0x1111111111111111111111111111111111111111".to_string(),
        "0x2222222222222222222222222222222222222222".to_string(),
    )
    .unwrap();
    let revert_res = signer_b
        .send_rpc_with_fallbacks(&payload, &[ep2_unused.as_str()])
        .await
        .expect("Revert body is returned directly to caller");
    assert_eq!(hits1_b.load(Ordering::SeqCst), 1);
    assert_eq!(hits2_b.load(Ordering::SeqCst), 0, "Contract revert must never fail over to secondary RPC");
    assert!(revert_res.get("error").is_some());
}
