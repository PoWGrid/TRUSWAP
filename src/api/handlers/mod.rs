pub mod accounts;
pub mod explorer;
pub mod htlc_base;
pub(crate) mod htlc_lock_common;
pub mod mempool;
pub mod orders_book;
mod orders_book_cancel;
pub mod orders_create;
pub mod orders_take;
pub mod swaps;
pub mod types;
pub mod vault_status;
pub mod vault_withdraw;

pub use self::accounts::*;
pub use self::explorer::*;
pub use self::htlc_base::*;
pub use self::mempool::*;
pub use self::orders_book::*;
pub use self::orders_create::*;
pub use self::orders_take::*;
pub use self::swaps::*;
pub use self::types::*;
pub use self::vault_status::*;
pub use self::vault_withdraw::*;


#[cfg(test)]
mod v69_handler_tests {
    use super::htlc_lock_common::{classify_step3_cancel, normalize_hex_hash, Step3CancelAction};

    #[test]
    fn test_classify_step3_cancel_blocks_onchain_commitments() {
        assert!(matches!(
            classify_step3_cancel(true, true, 1, false, false, false, false, false),
            Step3CancelAction::ArchiveClaimed
        ));
        assert!(matches!(
            classify_step3_cancel(false, true, 1, true, false, false, false, false),
            Step3CancelAction::BlockOnchainLocked
        ));
        assert!(matches!(
            classify_step3_cancel(false, true, 2, false, true, false, false, false),
            Step3CancelAction::BlockOnchainLocked
        ));
        assert!(matches!(
            classify_step3_cancel(false, true, 2, false, false, true, false, false),
            Step3CancelAction::BlockOnchainLocked
        ));
        assert!(matches!(
            classify_step3_cancel(false, true, 2, false, false, false, true, false),
            Step3CancelAction::BlockOnchainLocked
        ));
        assert!(matches!(
            classify_step3_cancel(false, true, 2, false, false, false, false, true),
            Step3CancelAction::BlockOnchainLocked
        ));
        assert!(matches!(
            classify_step3_cancel(false, false, 2, false, false, false, false, false),
            Step3CancelAction::BlockOnchainLocked
        ));
        assert!(matches!(
            classify_step3_cancel(false, true, 2, false, false, false, false, false),
            Step3CancelAction::ArchiveUnlocked
        ));
    }

    #[test]
    fn test_normalize_hex_hash_handles_0x_and_0x_upper() {
        assert_eq!(normalize_hex_hash(" 0XAbCdEf "), "abcdef");
        assert_eq!(normalize_hex_hash("0x1234"), "1234");
    }

    #[tokio::test]
    async fn test_cancel_vault_record_safely_does_not_hold_vault_lock_across_await() {
        let temp_dir = std::env::temp_dir().join(format!("v77_cancel_lock_{}", rand::random::<u64>()));
        let mut vault_raw = crate::wallet::keystore::EncryptedVault::open(&temp_dir).unwrap();
        vault_raw.get_or_create_wallet().unwrap();
        let rec = crate::wallet::keystore::SwapRecord {
            swap_id: [0x19u8; 32],
            secret: [0x29u8; 32],
            hash160: [0x39u8; 20],
            direction: 1,
            step: 3,
            status: 0,
            tru_atoms: 100_000_000,
            usdc_atomic: 1_000_000,
            timelock: 1_900_000_000,
            created_at: 1_800_000_000,
            beneficiary: "0x1111111111111111111111111111111111111111".into(),
            account_index: 0,
        };
        vault_raw.save_records(std::slice::from_ref(&rec)).unwrap();
        let hash_hex = hex::encode(rec.hash160);
        let orderbook = std::sync::Arc::new(crate::swap::orderbook::Orderbook::new());
        orderbook.record_base_lock_tx(&hash_hex, &"ee".repeat(32)).await;

        let vault = std::sync::Arc::new(tokio::sync::Mutex::new(vault_raw));
        let p2p = std::sync::Arc::new(crate::tru_p2p::client::TruP2PNode::new(vec![]));
        let tru_client = std::sync::Arc::new(crate::wallet::vault::TruLiteClient::new(p2p.clone(), vault.clone()));
        let tui = std::sync::Arc::new(crate::tui::TuiManager::new(String::new(), String::new(), String::new(), "http://127.0.0.1:0".into()));
        let swap_engine = std::sync::Arc::new(crate::swap::engine::SwapEngine::new(vault.clone(), tru_client.clone(), orderbook.clone(), tui.clone()));
        let block_scanner = std::sync::Arc::new(crate::tru_p2p::BlockScanner::new(p2p, orderbook.clone()));
        let (tx_events, _) = tokio::sync::broadcast::channel(8);
        let (ui_events, _) = tokio::sync::broadcast::channel(8);
        let (outbound_tx, _rx) = tokio::sync::mpsc::channel(8);
        let relay_client = std::sync::Arc::new(crate::relay::client::RelayClientHandle::new_stub(
            "ws://127.0.0.1:1",
            outbound_tx,
            false,
        ));
        let (sol_tx, _) = tokio::sync::broadcast::channel(8);
        let solana_watcher = std::sync::Arc::new(crate::chains::solana::SolanaWatcher::new(
            crate::chains::types::ChainId::SolanaMainnet,
            "http://127.0.0.1:1".into(),
            "11111111111111111111111111111111".into(),
            "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v".into(),
            sol_tx,
        ));
        let state = crate::api::routes::AppState {
            config: std::sync::Arc::new(crate::config::Config::default()),
            session_token: "sess".into(),
            launch_token: "launch".into(),
            launch_token_consumed: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            orderbook,
            tru_client,
            tx_events,
            tui,
            vault,
            swap_engine,
            block_scanner,
            ui_events,
            relay_client,
            solana_watcher,
        };

        let res = super::orders_book_cancel::cancel_vault_record_safely(&state, &hex::encode(rec.swap_id), &hash_hex).await;
        assert!(res.is_err(), "step=3 with on-chain lock commitment must fail closed");
        let after = state.vault.lock().await.load_records().unwrap();
        assert_eq!(after[0].status, 0);
        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
