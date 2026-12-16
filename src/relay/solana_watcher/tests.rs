#[cfg(test)]
#[allow(clippy::module_inception)]
mod tests {
    use std::time::Instant;
    use crate::config::Config;
    use crate::relay::protocol::RelayOrderSide;
    use crate::relay::state::HotOrderbookState;
    use super::super::types::SolanaWatcher;

    #[test]
    fn test_derive_wss_url() {
        assert_eq!(
            SolanaWatcher::derive_wss_url("https://api.devnet.solana.com"),
            "wss://api.devnet.solana.com"
        );
        assert_eq!(
            SolanaWatcher::derive_wss_url("http://127.0.0.1:8899"),
            "ws://127.0.0.1:8899"
        );
        assert_eq!(
            SolanaWatcher::derive_wss_url("wss://custom.solana.rpc"),
            "wss://custom.solana.rpc"
        );
    }

    #[tokio::test]
    async fn test_solana_watcher_prunes_on_insufficient_sol() {
        let cfg = Config {
            solana_rpc_url: "http://127.0.0.1:9".to_string(),
            ..Config::default()
        }; // Inactive mock
        let watcher = SolanaWatcher::new(&cfg);
        let orderbook = HotOrderbookState::new();

        let sol_maker = "9xQeWvG816bUx9EPjHmaT23yvVM2ZWbrrpZb9PusVFin";
        let order = crate::relay::protocol::RelayOrder {
            order_id: "sol_test_order_1".to_string(),
            side: RelayOrderSide::BuyTru,
            amount_tru: 10.0,
            amount_usdc: 50.0,
            price: 5.0,
            hash160_hex: "0102030405060708090a0b0c0d0e0f1011121314".to_string(),
            timelock: 1800000000,
            maker_base_address: "".to_string(),
            maker_solana_address: Some(sol_maker.to_string()),
            chain: "solana".to_string(),
            maker_tru_address: "TTestAddress".to_string(),
            maker_tru_pubkey: None,
            is_matched: false,
            created_at: 1700000000,
        };
        orderbook.add_order(order).await;

        // Seed balance cache with 0 SOL
        {
            let mut cache = watcher.balance_cache.write().await;
            cache.insert(sol_maker.to_string(), (Instant::now(), 0, 1000.0, true));
        }

        watcher.verify_maker_balances(&orderbook, sol_maker).await;

        let snapshot = orderbook.get_snapshot().await;
        assert!(snapshot.is_empty(), "Order should be pruned due to 0 SOL gas/rent");
    }

    #[tokio::test]
    async fn test_solana_watcher_prunes_on_insufficient_usdc() {
        let cfg = Config {
            solana_rpc_url: "http://127.0.0.1:9".to_string(),
            ..Config::default()
        };
        let watcher = SolanaWatcher::new(&cfg);
        let orderbook = HotOrderbookState::new();

        let sol_maker = "9xQeWvG816bUx9EPjHmaT23yvVM2ZWbrrpZb9PusVFin";
        let order = crate::relay::protocol::RelayOrder {
            order_id: "sol_test_order_2".to_string(),
            side: RelayOrderSide::BuyTru,
            amount_tru: 10.0,
            amount_usdc: 150.0,
            price: 15.0,
            hash160_hex: "0102030405060708090a0b0c0d0e0f1011121314".to_string(),
            timelock: 1800000000,
            maker_base_address: "".to_string(),
            maker_solana_address: Some(sol_maker.to_string()),
            chain: "solana".to_string(),
            maker_tru_address: "TTestAddress".to_string(),
            maker_tru_pubkey: None,
            is_matched: false,
            created_at: 1700000000,
        };
        orderbook.add_order(order).await;

        // Seed balance cache with sufficient SOL (0.01 SOL) but only 50 USDC (needed 150)
        {
            let mut cache = watcher.balance_cache.write().await;
            cache.insert(sol_maker.to_string(), (Instant::now(), 10_000_000, 50.0, true));
        }

        watcher.verify_maker_balances(&orderbook, sol_maker).await;

        let snapshot = orderbook.get_snapshot().await;
        assert!(snapshot.is_empty(), "Order should be pruned due to insufficient SPL-USDC");
    }

    #[tokio::test]
    async fn test_solana_watcher_two_sided_maker_keeps_sell_order() {
        let cfg = Config {
            solana_rpc_url: "http://127.0.0.1:9".to_string(),
            ..Config::default()
        };
        let watcher = SolanaWatcher::new(&cfg);
        let orderbook = HotOrderbookState::new();

        let sol_maker = "9xQeWvG816bUx9EPjHmaT23yvVM2ZWbrrpZb9PusVFin";
        let buy_order = crate::relay::protocol::RelayOrder {
            order_id: "sol_buy_order".to_string(),
            side: RelayOrderSide::BuyTru,
            amount_tru: 10.0,
            amount_usdc: 150.0,
            price: 15.0,
            hash160_hex: "0102030405060708090a0b0c0d0e0f1011121314".to_string(),
            timelock: 1800000000,
            maker_base_address: "".to_string(),
            maker_solana_address: Some(sol_maker.to_string()),
            chain: "solana".to_string(),
            maker_tru_address: "TTestAddress".to_string(),
            maker_tru_pubkey: None,
            is_matched: false,
            created_at: 1700000000,
        };
        let sell_order = crate::relay::protocol::RelayOrder {
            order_id: "sol_sell_order".to_string(),
            side: RelayOrderSide::SellTru,
            amount_tru: 10.0,
            amount_usdc: 150.0,
            price: 15.0,
            hash160_hex: "a1a2a3a4a5a6a7a8a9aaabacadaeaf1011121314".to_string(),
            timelock: 1800000000,
            maker_base_address: "".to_string(),
            maker_solana_address: Some(sol_maker.to_string()),
            chain: "solana".to_string(),
            maker_tru_address: "TTestAddress".to_string(),
            maker_tru_pubkey: None,
            is_matched: false,
            created_at: 1700000000,
        };
        orderbook.add_order(buy_order).await;
        orderbook.add_order(sell_order).await;

        // Seed with 1_000_000 lamports (0.001 SOL): above 900k claim rent floor, but below 5.5M buy lock rent
        {
            let mut cache = watcher.balance_cache.write().await;
            cache.insert(sol_maker.to_string(), (Instant::now(), 1_000_000, 200.0, true));
        }

        watcher.verify_maker_balances(&orderbook, sol_maker).await;

        let snapshot = orderbook.get_snapshot().await;
        assert_eq!(snapshot.len(), 1, "Only buy order should be pruned, sell order must be kept");
        assert_eq!(snapshot[0].order_id, "sol_sell_order");
    }

    #[tokio::test]
    async fn test_solana_address_base58_validation() {
        let cfg = Config {
            solana_rpc_url: "http://127.0.0.1:9".to_string(),
            ..Config::default()
        };
        let watcher = SolanaWatcher::new(&cfg);

        // Invalid base58 characters (0, O, I, l)
        let invalid_b58 = "00000000000000000000000000000000000000000000";
        assert!(watcher.get_balances_batch(invalid_b58).await.is_err());

        // Invalid length
        assert!(watcher.get_balances_batch("short").await.is_err());

        // Zero address (11111111111111111111111111111111)
        let zero_addr = "11111111111111111111111111111111";
        assert!(watcher.get_balances_batch(zero_addr).await.is_err());
    }

    #[test]
    fn test_parse_spendable_spl_usdc_skips_frozen_and_wrong_mint() {
        use super::super::balances::parse_spendable_spl_usdc_atomic;
        let expected_mint = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v";
        let accounts = vec![
            serde_json::json!({
                "account": { "data": { "parsed": { "info": {
                    "mint": expected_mint,
                    "state": "frozen",
                    "tokenAmount": { "amount": "500000000", "uiAmount": 500.0 }
                }}}}
            }),
            serde_json::json!({
                "account": { "data": { "parsed": { "info": {
                    "mint": "WrongMint111111111111111111111111111111111",
                    "state": "initialized",
                    "tokenAmount": { "amount": "200000000", "uiAmount": 200.0 }
                }}}}
            }),
            serde_json::json!({
                "account": { "data": { "parsed": { "info": {
                    "mint": expected_mint,
                    "state": "initialized",
                    "tokenAmount": { "amount": "12500000", "uiAmount": 12.5 }
                }}}}
            }),
        ];
        assert_eq!(parse_spendable_spl_usdc_atomic(&accounts, expected_mint), 12_500_000);
    }

    #[test]
    fn test_verify_solana_swap_account_valid_and_rejections() {
        use super::super::htlc_confirm::{verify_solana_swap_account, PendingSolanaTarget};
        use crate::core::keys::base58_decode;
        use std::collections::HashMap;

        let expected_mint = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v";
        let program_id = crate::config::SOLANA_MAINNET_HTLC_DEFAULT;
        let buyer = "9xQeWvG816bUx9EPjHmaT23yvVM2ZWbrrpZb9PusVFin";
        let seller = "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU";
        let h160 = [0x42u8; 20];

        let mut targets = HashMap::new();
        targets.insert(
            h160,
            PendingSolanaTarget {
                expected_usdc_atomic: 25_000_000,
                expected_buyer: buyer.to_string(),
                expected_seller: seller.to_string(),
            },
        );
        targets.insert(
            crate::core::keys::HASH160_ZERO_SECRET,
            PendingSolanaTarget {
                expected_usdc_atomic: 25_000_000,
                expected_buyer: buyer.to_string(),
                expected_seller: seller.to_string(),
            },
        );

        let swap_id = [0x55u8; 32];
        let (swap_pda_b58, _) =
            crate::chains::solana::pda::find_program_address(&[b"htlc_swap", &swap_id], program_id).unwrap();
        let canonical_escrow =
            crate::chains::solana::pda::find_associated_token_address(&swap_pda_b58, expected_mint).unwrap();
        let canonical_escrow_bytes = base58_decode(&canonical_escrow).unwrap();

        let build_state = |status: u8, b_addr: &str, s_addr: &str, m_addr: &str, amt: u64, tl: i64| {
            let mut data = vec![0u8; 231];
            data[0] = 1; // is_initialized
            data[1] = status;
            data[2..34].copy_from_slice(&swap_id);
            data[34..66].copy_from_slice(&base58_decode(b_addr).unwrap());
            data[66..98].copy_from_slice(&base58_decode(s_addr).unwrap());
            data[98..130].copy_from_slice(&base58_decode(m_addr).unwrap());
            data[130..162].copy_from_slice(&canonical_escrow_bytes);
            data[162..170].copy_from_slice(&amt.to_le_bytes());
            data[170..190].copy_from_slice(&h160);
            data[190..198].copy_from_slice(&tl.to_le_bytes());
            data
        };

        for ok_status in [1u8, 2, 4] {
            let valid = build_state(ok_status, buyer, seller, expected_mint, 25_000_000, 1_900_000_000);
            assert_eq!(
                verify_solana_swap_account(&valid, program_id, expected_mint, &targets),
                Some(hex::encode(h160))
            );
        }

        // Reject Refunded (3), wrong mint, wrong seller, underfunded amounts, non-canonical escrow ATA, and HASH160(0)
        let refunded = build_state(3, buyer, seller, expected_mint, 25_000_000, 1_900_000_000);
        assert!(verify_solana_swap_account(&refunded, program_id, expected_mint, &targets).is_none());

        let wrong_mint = build_state(1, buyer, seller, buyer, 25_000_000, 1_900_000_000);
        assert!(verify_solana_swap_account(&wrong_mint, program_id, expected_mint, &targets).is_none());

        let wrong_seller = build_state(1, buyer, expected_mint, expected_mint, 25_000_000, 1_900_000_000);
        assert!(verify_solana_swap_account(&wrong_seller, program_id, expected_mint, &targets).is_none());

        let underfunded = build_state(1, buyer, seller, expected_mint, 24_999_000, 1_900_000_000);
        assert!(verify_solana_swap_account(&underfunded, program_id, expected_mint, &targets).is_none());

        let mut non_canonical_escrow = build_state(1, buyer, seller, expected_mint, 25_000_000, 1_900_000_000);
        non_canonical_escrow[130] ^= 0xff;
        assert!(verify_solana_swap_account(&non_canonical_escrow, program_id, expected_mint, &targets).is_none());

        let mut zero_secret_hash = build_state(1, buyer, seller, expected_mint, 25_000_000, 1_900_000_000);
        zero_secret_hash[170..190].copy_from_slice(&crate::core::keys::HASH160_ZERO_SECRET);
        assert!(verify_solana_swap_account(&zero_secret_hash, program_id, expected_mint, &targets).is_none());
    }

    #[tokio::test]
    async fn test_solana_watcher_verify_maker_balances_counts_matched_and_taker_commitments() {
        let cfg = Config {
            solana_rpc_url: "http://127.0.0.1:9".to_string(),
            ..Config::default()
        };
        let watcher = SolanaWatcher::new(&cfg);
        let orderbook = HotOrderbookState::new();
        let sol_wallet = "9xQeWvG816bUx9EPjHmaT23yvVM2ZWbrrpZb9PusVFin";
        let seller_sol = "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU";

        // Wallet holds 70 USDC, took an unconfirmed SellTru for 50 USDC, and also has an open BuyTru for 40 USDC.
        orderbook
            .add_order(crate::relay::protocol::RelayOrder {
                order_id: "sol_sell_taken".to_string(),
                side: RelayOrderSide::SellTru,
                amount_tru: 10.0,
                amount_usdc: 50.0,
                price: 5.0,
                hash160_hex: "aa".repeat(20),
                timelock: 1_900_000_000,
                maker_base_address: String::new(),
                maker_solana_address: Some(seller_sol.to_string()),
                chain: "solana".to_string(),
                maker_tru_address: "TSeller1".to_string(),
                maker_tru_pubkey: None,
                is_matched: false,
                created_at: 1_700_000_000,
            })
            .await;
        orderbook
            .match_order(
                "sol_sell_taken",
                "",
                Some(sol_wallet),
                "solana",
                "TTakerSol1",
                None,
                None,
                None,
                None,
            )
            .await
            .unwrap();

        orderbook
            .add_order(crate::relay::protocol::RelayOrder {
                order_id: "sol_buy_open_40".to_string(),
                side: RelayOrderSide::BuyTru,
                amount_tru: 8.0,
                amount_usdc: 40.0,
                price: 5.0,
                hash160_hex: "bb".repeat(20),
                timelock: 1_900_000_000,
                maker_base_address: String::new(),
                maker_solana_address: Some(sol_wallet.to_string()),
                chain: "solana".to_string(),
                maker_tru_address: "TTakerSol1".to_string(),
                maker_tru_pubkey: None,
                is_matched: false,
                created_at: 1_700_000_000,
            })
            .await;

        {
            let mut cache = watcher.balance_cache.write().await;
            cache.insert(sol_wallet.to_string(), (Instant::now(), 10_000_000, 70.0, true));
        }

        watcher.verify_maker_balances(&orderbook, sol_wallet).await;
        assert!(
            !orderbook.orders.read().await.contains_key("sol_buy_open_40"),
            "Open Solana BuyTru must be pruned when unconfirmed taker_allocations_solana reduces free USDC to 20"
        );
    }

    #[tokio::test]
    async fn test_fetch_usdc_balance_rpc_fails_closed_on_malformed_result() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let _ = stream.read(&mut buf).await;
            let body = r#"{"jsonrpc":"2.0","id":2,"result":{"value":null}}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes()).await;
        });

        let ep = format!("http://{}", addr);
        let watcher = SolanaWatcher {
            http_client: reqwest::Client::builder().no_proxy().build().unwrap(),
            rpc_url: ep.clone(),
            endpoints: vec![ep],
            wss_url: String::new(),
            usdc_mint: "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU".to_string(),
            program_id: "3JF3sEqM796hk5WFqA6EtmEwJQ9quALszsfJyvXNQKy3".to_string(),
            min_sol_lamports: super::super::types::DEFAULT_MIN_SOL_LAMPORTS,
            relay_mode: crate::config::RelayMode::default(),
            is_testnet: true,
            balance_cache: std::sync::Arc::new(tokio::sync::RwLock::new(std::collections::HashMap::new())),
            rpc_semaphore: std::sync::Arc::new(tokio::sync::Semaphore::new(4)),
            last_ws_scan_secs: std::sync::atomic::AtomicU64::new(0),
        };
        let owner = "9xQeWvG816bUx9EPjHmaT23yvVM2ZWbrrpZb9PusVFin";
        let res = watcher.fetch_usdc_balance_rpc(owner).await;
        assert!(
            res.is_err(),
            "Malformed getTokenAccountsByOwner result must fail closed (Err), not return Ok(0.0): {:?}",
            res
        );
        let _ = srv.await;
    }

    #[test]
    fn test_canonical_ata_spl_token_ignores_auxiliary_accounts() {
        use super::super::balances::parse_canonical_ata_spl_token_atomic;

        let owner = "9LcYp5JB7vpUEPVhCnYjAQjznkCgYnTY42YyWAjBVaMQ";
        let mint = "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU";
        let canonical_ata = crate::chains::solana::pda::find_associated_token_address(owner, mint).unwrap();
        let aux_account = "9xQeWvG816bUx9EPjHmaT23yvVM2ZWbrrpZb9PusVFin";

        let accounts = vec![
            serde_json::json!({
                "pubkey": aux_account,
                "account": { "data": { "parsed": { "info": {
                    "mint": mint,
                    "state": "initialized",
                    "tokenAmount": { "amount": "999000000", "uiAmount": 999.0 }
                }}}}
            }),
            serde_json::json!({
                "pubkey": canonical_ata,
                "account": { "data": { "parsed": { "info": {
                    "mint": mint,
                    "state": "initialized",
                    "tokenAmount": { "amount": "25000000", "uiAmount": 25.0 }
                }}}}
            }),
        ];
        assert_eq!(
            parse_canonical_ata_spl_token_atomic(&accounts, owner, mint),
            25_000_000,
            "Only the owner's canonical ATA balance may be counted as spendable USDC"
        );
    }
}

