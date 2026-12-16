use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, mpsc, Mutex, RwLock};
use tokio_tungstenite::tungstenite::Message;

use super::{create_router, AppState};
use crate::api::handlers::execute_cancel_order;
use crate::chains::types::ChainId;
use crate::config::Config;
use crate::core::keys::hash160;
use crate::relay::client::RelayClientHandle;
use crate::relay::protocol::ClientMessage;
use crate::swap::engine::SwapEngine;
use crate::swap::orderbook::{OrderSide, Orderbook, UnifiedOrder};
use crate::tru_p2p::client::TruP2PNode;
use crate::tru_p2p::BlockScanner;
use crate::tui::TuiManager;
use crate::wallet::keystore::{EncryptedVault, SwapRecord};
use crate::wallet::vault::TruLiteClient;

type PendingMap = Arc<RwLock<HashMap<String, tokio::sync::oneshot::Sender<Result<(), String>>>>>;

fn build_v76_test_state(
    prefix: &str,
    relay_connected: bool,
) -> (AppState, mpsc::Receiver<ClientMessage>, PendingMap, PathBuf) {
    let temp_dir = std::env::temp_dir().join(format!("{}_{}", prefix, rand::random::<u64>()));
    let mut vault_raw = EncryptedVault::open(&temp_dir).expect("open vault");
    vault_raw.get_or_create_wallet().expect("init wallet");
    let vault = Arc::new(Mutex::new(vault_raw));
    let p2p = Arc::new(TruP2PNode::new(vec![]));
    let tru_client = Arc::new(TruLiteClient::new(p2p.clone(), vault.clone()));
    let orderbook = Arc::new(Orderbook::new());
    let tui = Arc::new(TuiManager::new(
        "TRUtest".into(),
        "0x00".into(),
        String::new(),
        "http://127.0.0.1:0".into(),
    ));
    let swap_engine = Arc::new(SwapEngine::new(
        vault.clone(),
        tru_client.clone(),
        orderbook.clone(),
        tui.clone(),
    ));
    let block_scanner = Arc::new(BlockScanner::new(p2p, orderbook.clone()));
    let (tx_events, _) = broadcast::channel(16);
    let (ui_events, _) = broadcast::channel(16);
    let (outbound_tx, outbound_rx) = mpsc::channel(16);
    let pending_orders: PendingMap = Arc::new(RwLock::new(HashMap::new()));
    let relay_client = Arc::new(RelayClientHandle {
        outbound_tx,
        pending_orders: pending_orders.clone(),
        is_connected: Arc::new(AtomicBool::new(relay_connected)),
        relay_url: "ws://127.0.0.1:1".into(),
        backup_notify: Arc::new(tokio::sync::Notify::new()),
    });
    let (sol_tx, _) = broadcast::channel(16);
    let solana_watcher = Arc::new(crate::chains::solana::SolanaWatcher::new(
        ChainId::SolanaMainnet,
        "http://127.0.0.1:1".into(),
        "11111111111111111111111111111111".into(),
        "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v".into(),
        sol_tx,
    ));
    let state = AppState {
        config: Arc::new(Config::default()),
        session_token: hex::encode(rand::random::<[u8; 32]>()),
        launch_token: hex::encode(rand::random::<[u8; 16]>()),
        launch_token_consumed: Arc::new(AtomicBool::new(false)),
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
    (state, outbound_rx, pending_orders, temp_dir)
}

async fn next_ws_json(
    ws: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
) -> serde_json::Value {
    let msg = tokio::time::timeout(Duration::from_secs(2), ws.next())
        .await
        .expect("ws timeout")
        .expect("ws frame")
        .expect("ws ok");
    serde_json::from_str(msg.to_text().expect("text frame")).expect("json")
}

fn mk_solana_order(id: String, hash160_hex: String, side: OrderSide, sol_addr: String, is_matched: bool) -> UnifiedOrder {
    UnifiedOrder {
        id,
        side,
        amount_tru: 1.0,
        amount_usdc: 1.0,
        hash160_hex,
        timelock: 0,
        source_chain: "Solana".to_string(),
        is_active: true,
        is_matched,
        maker_base_address: None,
        maker_solana_address: Some(sol_addr),
        maker_tru_pubkey: None,
        taker_tru_pubkey: None,
        taker_base_address: None,
        taker_solana_address: None,
        counter_chain: Some("solana".to_string()),
        chain: Some("solana".to_string()),
    }
}

#[tokio::test]
async fn test_v76_automation_logs_http_and_ws_require_auth() {
    let (state, _rx, _pending, temp_dir) = build_v76_test_state("v76_logs_auth", false);
    state
        .tui
        .log(format!("Sensitive entry: http://127.0.0.1:8899/?init_token={}", state.launch_token))
        .await;

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local_addr");
    let router = create_router(state.clone());
    let srv = tokio::spawn(async move { let _ = axum::serve(listener, router).await; });

    let client = reqwest::Client::new();
    let unauth_resp = client
        .get(format!("http://{}/api/automation/logs", addr))
        .send()
        .await
        .expect("http unauth req");
    assert_eq!(unauth_resp.status(), reqwest::StatusCode::UNAUTHORIZED);

    let auth_resp = client
        .get(format!("http://{}/api/automation/logs", addr))
        .bearer_auth(&state.session_token)
        .send()
        .await
        .expect("http auth req");
    assert_eq!(auth_resp.status(), reqwest::StatusCode::OK);

    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{}/ws", addr))
        .await
        .expect("ws connect");
    let init_val = next_ws_json(&mut ws).await;
    assert_eq!(init_val.get("type").and_then(|v| v.as_str()), Some("init"));

    ws.send(Message::Text(r#"{"action":"req_automation_logs"}"#.into()))
        .await
        .expect("ws send unauth");
    let err_val = next_ws_json(&mut ws).await;
    assert_eq!(err_val.get("type").and_then(|v| v.as_str()), Some("action_result"));
    assert_eq!(
        err_val.pointer("/data/success").and_then(|v| v.as_bool()),
        Some(false),
        "WS req_automation_logs without auth must fail: {}",
        err_val
    );
    assert!(
        err_val
            .pointer("/data/error")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .contains("Unauthorized"),
        "expected Unauthorized error, got: {}",
        err_val
    );

    ws.send(Message::Text(
        serde_json::json!({ "action": "auth", "token": state.session_token }).to_string(),
    ))
    .await
    .expect("ws send auth");
    let ack_val = next_ws_json(&mut ws).await;
    assert_eq!(ack_val.get("type").and_then(|v| v.as_str()), Some("action_result"));
    assert_eq!(ack_val.pointer("/data/success").and_then(|v| v.as_bool()), Some(true));

    ws.send(Message::Text(
        serde_json::json!({ "action": "req_automation_logs", "token": state.session_token })
            .to_string(),
    ))
    .await
    .expect("ws send auth logs");
    let mut got_logs = false;
    for _ in 0..8 {
        let frame = next_ws_json(&mut ws).await;
        if frame.get("type").and_then(|v| v.as_str()) == Some("automation_logs") {
            got_logs = true;
            break;
        }
    }
    assert!(got_logs, "authenticated WS req_automation_logs must return automation_logs");

    srv.abort();
    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[tokio::test]
async fn test_v76_cancel_order_step3_preserves_orderbook_and_step1_preserves_solana_chain() {
    let (state, mut rx, pending, temp_dir) = build_v76_test_state("v76_cancel_order", true);
    let sol_addr = { state.vault.lock().await.get_solana_address().expect("solana addr") };

    let (s1, s2) = ([0x11u8; 32], [0x33u8; 32]);
    let (h1, h2) = (hash160(&s1), hash160(&s2));
    let (h1_hex, h2_hex) = (hex::encode(h1), hex::encode(h2));
    let (id1_hex, id2_hex) = (hex::encode([0x22u8; 32]), hex::encode([0x44u8; 32]));

    {
        let mut v = state.vault.lock().await;
        v.save_records(&[
            SwapRecord {
                swap_id: [0x22u8; 32], secret: s1, hash160: h1,
                direction: 2, step: 3, status: 0,
                tru_atoms: 100_000_000, usdc_atomic: 1_000_000,
                timelock: 2_000_000_000, created_at: 1_700_000_000,
                beneficiary: String::new(), account_index: 0,
            },
            SwapRecord {
                swap_id: [0x44u8; 32], secret: s2, hash160: h2,
                direction: 1, step: 1, status: 0,
                tru_atoms: 100_000_000, usdc_atomic: 1_000_000,
                timelock: 0, created_at: 1_700_000_000,
                beneficiary: "chain:solana".to_string(), account_index: 0,
            },
        ]).expect("save records");
    }

    state.orderbook.upsert_unified_order(mk_solana_order(
        id1_hex.clone(), h1_hex.clone(), OrderSide::BuyTruWithBaseUsdc, sol_addr.clone(), true,
    )).await;
    state.orderbook.record_base_lock_tx(&h1_hex, "5MockSolanaLockSig111").await;

    state.orderbook.upsert_unified_order(mk_solana_order(
        id2_hex.clone(), h2_hex.clone(), OrderSide::SellTruForBaseUsdc, sol_addr, false,
    )).await;

    let step3_res = execute_cancel_order(&state, &id1_hex, &h1_hex).await;
    assert!(step3_res.is_err(), "committed step 3 cancel must fail: {:?}", step3_res);
    assert!(
        state.orderbook.get_order_by_hash(&h1_hex).await.is_some(),
        "rejected step 3 cancel must preserve orderbook entry for Solana recovery"
    );

    let pending_clone = pending.clone();
    let captured = Arc::new(Mutex::new(None));
    let captured_clone = captured.clone();
    let mock_relay = tokio::spawn(async move {
        if let Some(ClientMessage::CancelOrder(p)) = rx.recv().await {
            let oid = p.order_id.clone();
            let cancel_key = format!("cancel:{}", oid.strip_prefix("0x").unwrap_or(&oid).to_lowercase());
            *captured_clone.lock().await = Some(p);
            if let Some(tx) = pending_clone
                .write()
                .await
                .remove(&cancel_key)
                .or_else(|| None)
            {
                let _ = tx.send(Ok(()));
            }
        }
    });

    let step1_res = execute_cancel_order(&state, &id2_hex, &h2_hex).await;
    assert!(step1_res.is_ok(), "step 1 cancel must succeed: {:?}", step1_res);
    assert!(state.orderbook.get_order_by_hash(&h2_hex).await.is_none());
    mock_relay.await.expect("mock relay");
    let cancel_payload = captured.lock().await.clone().expect("cancel payload");
    assert_eq!(cancel_payload.chain, "solana", "step 1 cancel must keep chain=solana");

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[tokio::test]
async fn test_v76_pending_vault_swaps_ignores_precomputed_base_swap_id_without_lock_tx() {
    let (state, _rx, _pending, temp_dir) = build_v76_test_state("v76_pending_lock", false);
    let secret = [0x55u8; 32];
    let h1 = hash160(&secret);
    let h1_hex = hex::encode(h1);
    let bs_id = format!("0x{}", hex::encode([0x77u8; 32]));
    let lock_tx = format!("0x{}", hex::encode([0x88u8; 32]));

    let rec = SwapRecord {
        swap_id: [0x66u8; 32],
        secret,
        hash160: h1,
        direction: 2,
        step: 1,
        status: 0,
        tru_atoms: 25_000_000,
        usdc_atomic: 500_000,
        timelock: 2_000_000_000,
        created_at: 1_700_000_000,
        beneficiary: String::new(),
        account_index: 0,
    };

    let mut base_swap_map = HashMap::new();
    base_swap_map.insert(h1_hex.clone(), bs_id);
    let mut base_lock_tx_map = HashMap::new();
    let empty_map = HashMap::new();

    let mut enriched = Vec::new();
    crate::api::handlers::swaps::pending::append_pending_vault_swaps(
        &mut enriched,
        &state,
        std::slice::from_ref(&rec),
        &base_swap_map,
        &base_lock_tx_map,
        &empty_map,
        &empty_map,
        1_700_000_010,
    )
    .await;
    assert!(
        enriched.is_empty(),
        "unmatched step=1 offer with only precomputed base_swap_id must not enter pending swaps: {:?}",
        enriched
    );

    base_lock_tx_map.insert(h1_hex.clone(), lock_tx.clone());
    crate::api::handlers::swaps::pending::append_pending_vault_swaps(
        &mut enriched,
        &state,
        std::slice::from_ref(&rec),
        &base_swap_map,
        &base_lock_tx_map,
        &empty_map,
        &empty_map,
        1_700_000_010,
    )
    .await;
    assert_eq!(enriched.len(), 1, "verified on-chain lock tx must appear in pending swaps");
    assert_eq!(
        enriched[0].get("base_lock_tx").and_then(|v| v.as_str()),
        Some(lock_tx.as_str())
    );

    let _ = std::fs::remove_dir_all(&temp_dir);
}
