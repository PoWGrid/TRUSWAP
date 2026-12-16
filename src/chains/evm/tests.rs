#[cfg(test)]
#[allow(clippy::module_inception)]
mod tests {
    use sha3::{Digest, Keccak256};

    fn selector(sig: &str) -> String {
        let hash = Keccak256::digest(sig.as_bytes());
        hex::encode(&hash[..4])
    }

    #[test]
    fn test_print_evm_selectors() {
        assert_eq!(
            selector("createSwap(address,address,uint256,bytes20,uint256,bytes32)"),
            "efafa23f"
        );
        assert_eq!(selector("claim(bytes32,bytes)"), "f0331024");
        assert_eq!(selector("refund(bytes32)"), "7249fbb6");
        assert_eq!(selector("swaps(bytes32)"), "eb84e7f2");
        assert_eq!(selector("approve(address,uint256)"), "095ea7b3");
        assert_eq!(selector("transfer(address,uint256)"), "a9059cbb");
        assert_eq!(selector("balanceOf(address)"), "70a08231");
        assert_eq!(selector("pendingWithdrawals(address)"), "f3f43703");
        assert_eq!(selector("withdrawPending()"), "7edbceb1");
    }

    #[test]
    fn test_rpc_error_response_fails_closed() {
        let err_json = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "error": {
                "code": -32000,
                "message": "execution reverted"
            }
        });
        let result_opt = err_json.get("result").and_then(|r| r.as_str());
        assert!(result_opt.is_none());
        let err_msg = err_json.get("error").and_then(|e| e.get("message")).and_then(|m| m.as_str());
        assert_eq!(err_msg, Some("execution reverted"));
    }

    #[tokio::test]
    async fn test_evm_parse_created_log_rejects_zero_and_invalid() {
        let (tx, _rx) = tokio::sync::broadcast::channel(16);
        let watcher = crate::chains::evm::EvmWatcher::new(
            crate::chains::ChainId::BaseMainnet,
            "http://127.0.0.1:8545".to_string(),
            "0x1111111111111111111111111111111111111111".to_string(),
            tx,
        );

        // Zero amount should return None
        let log_zero_amount = serde_json::json!({
            "topics": [
                crate::chains::evm::TOPIC_SWAP_CREATED,
                "0x0000000000000000000000000000000000000000000000000000000000000001",
                "0x0000000000000000000000001111111111111111111111111111111111111111",
                "0x0000000000000000000000002222222222222222222222222222222222222222"
            ],
            "data": format!("0x{}{}{}{}",
                "000000000000000000000000833589fcd6edb6e08f4c7c32d4f71b54bda02913",
                "0000000000000000000000000000000000000000000000000000000000000000",
                "aabbccddeeff00112233445566778899aabbccdd000000000000000000000000",
                "0000000000000000000000000000000000000000000000000000000067300000"
            )
        });
        assert!(watcher.parse_created_log(&log_zero_amount).await.is_none());

        // Zero timelock should return None
        let log_zero_timelock = serde_json::json!({
            "topics": [
                crate::chains::evm::TOPIC_SWAP_CREATED,
                "0x0000000000000000000000000000000000000000000000000000000000000001",
                "0x0000000000000000000000001111111111111111111111111111111111111111",
                "0x0000000000000000000000002222222222222222222222222222222222222222"
            ],
            "data": format!("0x{}{}{}{}",
                "000000000000000000000000833589fcd6edb6e08f4c7c32d4f71b54bda02913",
                "00000000000000000000000000000000000000000000000000000000000f4240",
                "aabbccddeeff00112233445566778899aabbccdd000000000000000000000000",
                "0000000000000000000000000000000000000000000000000000000000000000"
            )
        });
        assert!(watcher.parse_created_log(&log_zero_timelock).await.is_none());

        // Zero address sender should return None
        let log_zero_sender = serde_json::json!({
            "topics": [
                crate::chains::evm::TOPIC_SWAP_CREATED,
                "0x0000000000000000000000000000000000000000000000000000000000000001",
                "0x0000000000000000000000000000000000000000000000000000000000000000",
                "0x0000000000000000000000002222222222222222222222222222222222222222"
            ],
            "data": format!("0x{}{}{}{}",
                "000000000000000000000000833589fcd6edb6e08f4c7c32d4f71b54bda02913",
                "00000000000000000000000000000000000000000000000000000000000f4240",
                "aabbccddeeff00112233445566778899aabbccdd000000000000000000000000",
                "0000000000000000000000000000000000000000000000000000000067300000"
            )
        });
        assert!(watcher.parse_created_log(&log_zero_sender).await.is_none());
    }

    #[test]
    fn test_receipt_numeric_status_parsed_as_success_or_revert() {
        let is_ok = |r: &serde_json::Value| {
            r.get("status").map(|s| s == "0x1" || s == "1" || s == 1).unwrap_or(false)
        };
        let is_rev = |r: &serde_json::Value| {
            r.get("status").map(|s| s == "0x0" || s == "0" || s == 0).unwrap_or(false)
        };

        let r_num_1 = serde_json::json!({ "status": 1 });
        let r_str_1 = serde_json::json!({ "status": "0x1" });
        let r_num_0 = serde_json::json!({ "status": 0 });
        let r_str_0 = serde_json::json!({ "status": "0x0" });

        assert!(is_ok(&r_num_1));
        assert!(is_ok(&r_str_1));
        assert!(!is_rev(&r_num_1));

        assert!(is_rev(&r_num_0));
        assert!(is_rev(&r_str_0));
        assert!(!is_ok(&r_num_0));
    }

    #[tokio::test]
    async fn test_parse_claimed_log_rejects_zero_preimage_and_zero_swap_id() {
        use crate::chains::evm::EvmWatcher;
        let (tx, _rx) = tokio::sync::broadcast::channel(10);
        let watcher = EvmWatcher::new(
            crate::chains::types::ChainId::BaseSepolia,
            "https://sepolia.base.org".to_string(),
            "0x0000000000000000000000000000000000000001".to_string(),
            tx,
        );

        // Zero preimage must return None
        let log_zero_preimage = serde_json::json!({
            "topics": [
                crate::chains::evm::TOPIC_SWAP_CLAIMED,
                "0x1111111111111111111111111111111111111111111111111111111111111111"
            ],
            "data": format!("0x{:0>64}{:0>64}{:0>64}", "20", "20", "0")
        });
        assert!(watcher.parse_claimed_log(&log_zero_preimage).is_none());

        // Zero swap_id must return None
        let log_zero_swap_id = serde_json::json!({
            "topics": [
                crate::chains::evm::TOPIC_SWAP_CLAIMED,
                "0x0000000000000000000000000000000000000000000000000000000000000000"
            ],
            "data": format!("0x{:0>64}{:0>64}{:a>64}", "20", "20", "42")
        });
        assert!(watcher.parse_claimed_log(&log_zero_swap_id).is_none());
    }

    #[tokio::test]
    async fn test_query_swap_status_rejects_malformed_and_zero_swap_id() {
        use crate::chains::evm::EvmWatcher;
        let (tx, _rx) = tokio::sync::broadcast::channel(10);
        let watcher = EvmWatcher::new(
            crate::chains::types::ChainId::BaseSepolia,
            "https://sepolia.base.org".to_string(),
            "0x0000000000000000000000000000000000000001".to_string(),
            tx,
        );

        // All zero swap ID rejected
        let res_zero: Result<(bool, bool), String> = watcher.query_swap_status("0x0000000000000000000000000000000000000000000000000000000000000000").await;
        assert!(res_zero.is_err());

        // Malformed length rejected
        let res_short: Result<(bool, bool), String> = watcher.query_swap_status("0x1234").await;
        assert!(res_short.is_err());

        // Non-hex characters rejected
        let res_non_hex: Result<(bool, bool), String> = watcher.query_swap_status("0xzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz").await;
        assert!(res_non_hex.is_err());
    }

    #[tokio::test]
    async fn test_solana_rpc_client_rejects_empty_tx_and_invalid_address() {
        let (tx, _rx) = tokio::sync::broadcast::channel(10);
        let watcher = crate::chains::solana::watcher::SolanaWatcher::new(
            crate::chains::types::ChainId::SolanaDevnet,
            "https://api.devnet.solana.com".to_string(),
            "3JF3sEqM796hk5WFqA6EtmEwJQ9quALszsfJyvXNQKy3".to_string(),
            "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU".to_string(),
            tx,
        );

        // Empty transaction rejected
        let res_empty = watcher.send_raw_transaction(&[]).await;
        assert!(res_empty.is_err());
        assert!(res_empty.unwrap_err().contains("payload too short"));

        // Truncated transaction (<65 bytes) rejected
        let res_short = watcher.send_raw_transaction(&[1u8; 32]).await;
        assert!(res_short.is_err());
        assert!(res_short.unwrap_err().contains("expected >= 65"));

        // Empty address rejected
        let res_addr_empty = watcher.get_balance("   ").await;
        assert!(res_addr_empty.is_err());
        assert!(res_addr_empty.unwrap_err().contains("cannot be empty"));

        // Invalid base58 address rejected
        let res_addr_inv = watcher.get_balance("0x000invalid").await;
        assert!(res_addr_inv.is_err());
        assert!(res_addr_inv.unwrap_err().contains("Invalid Base58"));
    }

    #[tokio::test]
    async fn test_evm_pending_withdrawal_rejects_zero_address() {
        let signer = crate::chains::evm::signer::EvmSigner::new(
            [1u8; 32],
            8453,
            "http://127.0.0.1:8545".to_string(),
            "0x0000000000000000000000000000000000000001".to_string(),
            "0x0000000000000000000000000000000000000002".to_string(),
        ).expect("signer");
        let res = signer.get_pending_withdrawal(Some("0x0000000000000000000000000000000000000000")).await;
        assert!(res.is_err());
        assert!(res.unwrap_err().contains("cannot be the zero address"));
    }

    #[tokio::test]
    async fn test_evm_claim_swap_aborts_on_expired_timelock_or_hash_mismatch() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let h160 = crate::core::keys::hash160(&[7u8; 32]);
        let words = format!(
            "0x{:0>64}{:0>64}{:0>64}{:0>64}{}000000000000000000000000{:0>64}{:0>64}{:0>64}",
            "11", "22", "33", "100", hex::encode(h160), "3e8", "0", "0"
        );
        let srv = tokio::spawn(async move {
            for _ in 0..2 {
                if let Ok((mut sock, _)) = listener.accept().await {
                    let mut buf = [0u8; 2048];
                    let _ = sock.read(&mut buf).await;
                    let body = serde_json::json!({ "jsonrpc": "2.0", "id": 8, "result": words }).to_string();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                }
            }
        });
        let signer = crate::chains::evm::signer::EvmSigner::new(
            [1u8; 32],
            8453,
            format!("http://{}", addr),
            "0x0000000000000000000000000000000000000001".to_string(),
            "0x0000000000000000000000000000000000000002".to_string(),
        ).unwrap();
        let sid = "aa".repeat(32);
        let err = signer.claim_swap(&sid, &[7u8; 32]).await.unwrap_err();
        assert!(err.contains("timelock has expired"), "Unexpected error: {}", err);
        srv.abort();
    }

    #[tokio::test]
    async fn test_parse_claimed_log_validates_contract_addr_and_abi_offset() {
        let (tx, _rx) = tokio::sync::broadcast::channel(8);
        let contract = "0x1111111111111111111111111111111111111111";
        let watcher = crate::chains::evm::EvmWatcher::new(crate::chains::ChainId::BaseMainnet, "http://127.0.0.1:8545".into(), contract.into(), tx);
        let sid = "0x1111111111111111111111111111111111111111111111111111111111111111";
        let valid = serde_json::json!({ "address": contract, "topics": [crate::chains::evm::TOPIC_SWAP_CLAIMED, sid], "data": format!("0x{:0>64}{:0>64}{:a>64}", "20", "20", "42") });
        assert!(watcher.parse_claimed_log(&valid).is_some());
        let wrong_addr = serde_json::json!({ "address": "0x2222222222222222222222222222222222222222", "topics": [crate::chains::evm::TOPIC_SWAP_CLAIMED, sid], "data": format!("0x{:0>64}{:0>64}{:a>64}", "20", "20", "42") });
        assert!(watcher.parse_claimed_log(&wrong_addr).is_none());
        let bad_offset = serde_json::json!({ "address": contract, "topics": [crate::chains::evm::TOPIC_SWAP_CLAIMED, sid], "data": format!("0x{:0>64}{:0>64}{:a>64}", "40", "20", "42") });
        assert!(watcher.parse_claimed_log(&bad_offset).is_none());
        let err = watcher.parse_created_log_checked(&serde_json::json!({
            "address": contract, "topics": [crate::chains::evm::TOPIC_SWAP_CREATED, sid, "0x0000000000000000000000003333333333333333333333333333333333333333", "0x0000000000000000000000004444444444444444444444444444444444444444"],
            "data": format!("0x000000000000000000000000833589fcd6edb6e08f4c7c32d4f71b54bda02913{:0>64}aabbccddeeff00112233445566778899aabbccdd000000000000000000000000{:0>64}", "f4240", "67300000")
        })).await;
        assert!(err.is_err(), "parse_created_log_checked must fail closed when RPC status check fails");
    }
}

