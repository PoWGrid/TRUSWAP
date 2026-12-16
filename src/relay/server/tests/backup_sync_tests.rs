use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpListener;
use tokio::sync::broadcast;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;

use crate::config::Config;
use crate::relay::base_watcher::BaseWatcher;
use crate::relay::client::sync_backups::{
    apply_backup_snapshot_to_engine, build_fetch_backup_messages, collect_dirty_backup_messages,
};
use crate::relay::protection::ConnectionGuard;
use crate::relay::protocol::{ClientMessage, RelayBroadcastEvent};
use crate::relay::server::create_relay_router;
use crate::relay::server::types::RelayServerContext;
use crate::relay::solana_watcher::SolanaWatcher;
use crate::relay::state::HotOrderbookState;
use crate::relay::utxo_guard::UtxoGuard;
use crate::swap::engine::SwapEngine;
use crate::swap::orderbook::Orderbook;
use crate::tru_p2p::BlockScanner;
use crate::tui::TuiManager;
use crate::wallet::keystore::{EncryptedVault, SwapRecord};
use crate::wallet::vault::TruLiteClient;

fn build_backup_test_engine(temp_dir: &std::path::Path) -> (Arc<SwapEngine>, Arc<Orderbook>) {
    let mut vault_raw = EncryptedVault::open(temp_dir).expect("open vault");
    vault_raw.get_or_create_wallet().expect("create wallet");
    let vault = Arc::new(tokio::sync::Mutex::new(vault_raw));
    let orderbook = Arc::new(Orderbook::new());
    let p2p = Arc::new(crate::tru_p2p::client::TruP2PNode::new(vec![]));
    let tru_client = Arc::new(TruLiteClient::new(p2p, vault.clone()));
    let tui = Arc::new(TuiManager::new(
        String::new(),
        String::new(),
        String::new(),
        "http://127.0.0.1:0".into(),
    ));
    let engine = Arc::new(SwapEngine::new(vault, tru_client, orderbook.clone(), tui));
    (engine, orderbook)
}

fn build_relay_ctx(data_dir: std::path::PathBuf) -> RelayServerContext {
    let cfg = Config {
        data_dir,
        ..Config::default()
    };
    let orderbook = HotOrderbookState::new();
    let guard = ConnectionGuard::new(100);
    let utxo_guard = UtxoGuard::new();
    let base_watcher = BaseWatcher::new(&cfg);
    let solana_watcher = SolanaWatcher::new(&cfg);
    let p2p = Arc::new(crate::tru_p2p::client::TruP2PNode::new_with_data_dir(
        vec![],
        Some(cfg.data_dir.clone()),
    ));
    let block_scanner = Arc::new(BlockScanner::new(p2p, Arc::new(Orderbook::new())));

    RelayServerContext {
        orderbook,
        guard,
        utxo_guard,
        base_watcher,
        solana_watcher,
        mode_str: "Mainnet".to_string(),
        block_scanner,
    }
}

async fn recv_matching_relay_event<S, F>(ws: &mut S, mut pred: F) -> RelayBroadcastEvent
where
    S: StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
    F: FnMut(&RelayBroadcastEvent) -> bool,
{
    for _ in 0..32 {
        let frame = tokio::time::timeout(Duration::from_secs(2), ws.next())
            .await
            .expect("ws recv timeout")
            .expect("ws stream ended")
            .expect("ws frame ok");
        if let Message::Text(txt) = frame {
            if let Ok(evt) = serde_json::from_str::<RelayBroadcastEvent>(&txt) {
                if pred(&evt) {
                    return evt;
                }
            }
        }
    }
    panic!("did not receive expected RelayBroadcastEvent");
}

#[tokio::test]
async fn test_e2ee_backup_upload_restart_and_seed_restore_end_to_end() {
    let base_tmp = std::env::temp_dir().join(format!("truswap_bkp_e2e_{}", rand::random::<u64>()));
    let relay_dir = base_tmp.join("relay");
    let dev_a_dir = base_tmp.join("dev_a");
    let dev_b_dir = base_tmp.join("dev_b");
    let attacker_dir = base_tmp.join("attacker");
    let backup_file = relay_dir.join("swap_backups.dat");

    let mnemonic = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";

    // Device A: restore mnemonic & record an active buyer swap with preimage + lock hints
    let (engine_a, ob_a) = build_backup_test_engine(&dev_a_dir);
    {
        let mut v = engine_a.vault.lock().await;
        v.import_seed_phrase(mnemonic, Some(0), Some("Primary".into()))
            .expect("import mnemonic on dev A");
        let rec = SwapRecord {
            swap_id: [0x41u8; 32],
            secret: [0x7du8; 32],
            hash160: [0x2bu8; 20],
            direction: 2,
            step: 3,
            status: 0,
            tru_atoms: 250_000_000,
            usdc_atomic: 3_750_000,
            timelock: 1_950_000_000,
            created_at: 1_850_000_000,
            beneficiary: "0x1111111111111111111111111111111111111111".to_string(),
            account_index: 1,
        };
        v.save_records(&[rec]).expect("save dev A record");
    }
    let clean_hash = hex::encode([0x2bu8; 20]);
    ob_a.record_base_swap_id(&clean_hash, &format!("0x{}", hex::encode([0x41u8; 32]))).await;
    ob_a.record_base_lock_tx(&clean_hash, &format!("0x{}", hex::encode([0x99u8; 32]))).await;

    // Start Relay #1 backed by `backup_file`
    let now_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let ctx1 = build_relay_ctx(relay_dir.clone());
    ctx1.orderbook
        .backup_store
        .attach_and_load(backup_file.clone(), now_secs)
        .await
        .expect("attach store 1");

    let listener1 = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr1 = listener1.local_addr().unwrap();
    let router1 = create_relay_router(ctx1);
    let srv1 = tokio::spawn(async move {
        let _ = axum::serve(
            listener1,
            router1.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });

    // Connect Device A and push encrypted backup
    let (mut ws_a, _) = connect_async(format!("ws://{}/orderbook", addr1))
        .await
        .expect("connect dev A");

    let mut state = crate::relay::client::sync_backups::BackupSyncState::default();
    let msgs = collect_dirty_backup_messages(&engine_a, &mut state).await;
    assert_eq!(msgs.len(), 1);
    ws_a.send(Message::Text(serde_json::to_string(&msgs[0]).unwrap()))
        .await
        .unwrap();

    let ack_evt = recv_matching_relay_event(&mut ws_a, |evt| {
        matches!(evt, RelayBroadcastEvent::SwapBackupAck { .. })
    })
    .await;
    assert!(matches!(ack_evt, RelayBroadcastEvent::SwapBackupAck { .. }));

    // Attacker tries fetching with victim's owner address signed by attacker's key -> rejected
    let (engine_att, _) = build_backup_test_engine(&attacker_dir);
    let victim_addr = {
        let mut v = engine_a.vault.lock().await;
        v.get_address().unwrap()
    };
    let mut forged_msgs = build_fetch_backup_messages(&engine_att).await;
    let ClientMessage::FetchSwapBackups(mut forged_fetch) = forged_msgs.pop().unwrap() else {
        panic!("expected FetchSwapBackups");
    };
    forged_fetch.owner_address = victim_addr;

    let (mut ws_att, _) = connect_async(format!("ws://{}/orderbook", addr1))
        .await
        .expect("connect attacker");
    ws_att
        .send(Message::Text(
            serde_json::to_string(&ClientMessage::FetchSwapBackups(forged_fetch)).unwrap(),
        ))
        .await
        .unwrap();
    let err_evt = recv_matching_relay_event(&mut ws_att, |evt| {
        matches!(evt, RelayBroadcastEvent::Error { .. })
    })
    .await;
    assert!(
        matches!(err_evt, RelayBroadcastEvent::Error { ref code, .. } if code == "BACKUP_FETCH_REJECTED"),
        "Forged backup fetch must be rejected, got: {:?}",
        err_evt
    );

    srv1.abort();

    // Restart Relay #2 loading persisted encrypted backups from `swap_backups.dat`
    assert!(backup_file.exists(), "Relay must persist encrypted backups to disk");
    let ctx2 = build_relay_ctx(relay_dir.clone());
    let loaded = ctx2
        .orderbook
        .backup_store
        .attach_and_load(backup_file.clone(), now_secs)
        .await
        .expect("reload backup store");
    assert!(loaded >= 1);

    let listener2 = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr2 = listener2.local_addr().unwrap();
    let router2 = create_relay_router(ctx2);
    let srv2 = tokio::spawn(async move {
        let _ = axum::serve(
            listener2,
            router2.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });

    // Wiped Device B imports the SAME mnemonic (now landing on account_index 1 locally) & pulls from Relay #2
    let (engine_b, ob_b) = build_backup_test_engine(&dev_b_dir);
    {
        let mut v = engine_b.vault.lock().await;
        v.import_seed_phrase(mnemonic, Some(0), Some("Restored".into()))
            .expect("restore mnemonic on dev B");
        assert!(v.load_records().unwrap().is_empty());
    }

    let (mut ws_b, _) = connect_async(format!("ws://{}/orderbook", addr2))
        .await
        .expect("connect dev B");

    let (ui_tx, _) = broadcast::channel(8);
    let fetch_msgs = build_fetch_backup_messages(&engine_b).await;
    assert!(!fetch_msgs.is_empty());

    let mut total_restored = 0usize;
    for fm in fetch_msgs {
        ws_b.send(Message::Text(serde_json::to_string(&fm).unwrap()))
            .await
            .unwrap();
        let evt = recv_matching_relay_event(&mut ws_b, |evt| {
            matches!(evt, RelayBroadcastEvent::SwapBackupsSnapshot { .. })
        })
        .await;
        if let RelayBroadcastEvent::SwapBackupsSnapshot {
            owner_address,
            entries,
        } = evt
        {
            total_restored +=
                apply_backup_snapshot_to_engine(&owner_address, &entries, &engine_b, &ui_tx).await;
        }
    }

    assert_eq!(total_restored, 1, "Restored device must recover 1 SwapRecord");
    let restored_recs = engine_b.vault.lock().await.load_records().unwrap();
    assert_eq!(restored_recs.len(), 1);
    assert_eq!(restored_recs[0].secret, [0x7du8; 32]);
    assert_eq!(restored_recs[0].hash160, [0x2bu8; 20]);
    assert_eq!(restored_recs[0].usdc_atomic, 3_750_000);
    assert_eq!(
        ob_b.get_base_swap_id(&clean_hash).await.as_deref(),
        Some(format!("0x{}", hex::encode([0x41u8; 32])).as_str())
    );

    srv2.abort();
    let _ = std::fs::remove_dir_all(&base_tmp);
}
