use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_tungstenite::accept_async;
use tokio_tungstenite::tungstenite::Message;

use crate::relay::client::RelayClientHandle;
use crate::relay::protocol::{ClientMessage, RelayBroadcastEvent, TakeOrderPayload};

fn sample_take_payload(order_id: &str) -> TakeOrderPayload {
    TakeOrderPayload {
        order_id: order_id.to_string(),
        taker_base_address: "0x1111111111111111111111111111111111111111".to_string(),
        taker_solana_address: None,
        chain: "base".to_string(),
        taker_tru_address: "TLXmTaker11111111111111111111111111".to_string(),
        taker_tru_pubkey: None,
        signature_base: Some("00".repeat(65)),
        signature_solana: None,
        signature_tru: None,
    }
}

#[tokio::test]
async fn test_v75_take_order_fallback_reads_order_matched_and_error() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let server_task = tokio::spawn(async move {
        // Accept #1: responds with snapshot then OrderMatched
        let (stream1, _) = listener.accept().await.unwrap();
        let mut ws1 = accept_async(stream1).await.unwrap();
        let snap = serde_json::to_string(&RelayBroadcastEvent::OrderbookSnapshot {
            orders: vec![],
            server_time: 1_800_000_000,
            mode: "Test".to_string(),
        }).unwrap();
        ws1.send(Message::Text(snap)).await.unwrap();
        if let Some(Ok(Message::Text(txt))) = ws1.next().await {
            if let Ok(ClientMessage::TakeOrder(p)) = serde_json::from_str::<ClientMessage>(&txt) {
                let matched = serde_json::to_string(&RelayBroadcastEvent::OrderMatched {
                    order_id: p.order_id,
                    taker_base: p.taker_base_address,
                    taker_solana: p.taker_solana_address,
                    chain: p.chain,
                    taker_tru: p.taker_tru_address,
                    taker_tru_pubkey: None,
                    signature_base: p.signature_base,
                    signature_solana: p.signature_solana,
                    signature_tru: p.signature_tru,
                }).unwrap();
                let _ = ws1.send(Message::Text(matched)).await;
            }
        }
        let _ = ws1.close(None).await;

        // Accept #2: responds with Relay Error
        let (stream2, _) = listener.accept().await.unwrap();
        let mut ws2 = accept_async(stream2).await.unwrap();
        if let Some(Ok(Message::Text(_))) = ws2.next().await {
            let err = serde_json::to_string(&RelayBroadcastEvent::Error {
                code: "ORDER_ALREADY_MATCHED".to_string(),
                message: "already matched".to_string(),
            }).unwrap();
            let _ = ws2.send(Message::Text(err)).await;
        }
        let _ = ws2.close(None).await;
    });

    let (tx, _rx) = mpsc::channel(4);
    let handle = RelayClientHandle::new_stub(format!("ws://{}", addr), tx, false);

    let res_ok = handle
        .take_order(sample_take_payload("ord_fb_ok"), Duration::from_millis(800))
        .await;
    assert!(res_ok.is_ok(), "Fallback take_order must succeed on OrderMatched: {:?}", res_ok);

    let res_err = handle
        .take_order(sample_take_payload("ord_fb_err"), Duration::from_millis(800))
        .await
        .unwrap_err();
    assert!(
        res_err.contains("ORDER_ALREADY_MATCHED"),
        "Fallback take_order must propagate Relay error immediately instead of timing out: {}",
        res_err
    );

    let _ = server_task.await;
}

#[tokio::test]
async fn test_v77_cancel_order_returns_err_on_channel_drop_and_timeout() {
    let (tx, mut rx) = mpsc::channel(4);
    let handle = RelayClientHandle::new_stub("ws://127.0.0.1:1", tx, true);
    let payload = crate::relay::protocol::SignedCancelPayload {
        order_id: "ord_cancel_drop".into(),
        maker_base_address: "0x1111111111111111111111111111111111111111".into(),
        maker_solana_address: None,
        chain: "base".into(),
        signature_base: "00".repeat(65),
        signature_solana: None,
        maker_tru_address: None,
        signature_tru: None,
    };

    // Case 1: pending sender dropped -> Err instead of fake Ok(())
    let pending_clone = handle.pending_orders.clone();
    let drainer = tokio::spawn(async move {
        if rx.recv().await.is_some() {
            pending_clone.write().await.clear();
        }
    });
    let drop_res = handle.cancel_order(payload.clone(), Duration::from_millis(500)).await;
    assert!(drop_res.is_err(), "dropped cancel ACK channel must return Err");
    let _ = drainer.await;

    // Case 2: timed out waiting for cancel confirmation -> Err
    let timeout_res = handle.cancel_order(payload, Duration::from_millis(30)).await;
    assert!(timeout_res.is_err(), "cancel_order timeout must return Err");
}

#[tokio::test]
async fn test_take_order_multiplex_ignores_rival_order_matched() {
    use std::sync::Arc;
    use tokio::sync::broadcast;
    use crate::relay::client::handler::handle_text_frame;
    use crate::swap::engine::SwapEngine;
    use crate::swap::orderbook::Orderbook;
    use crate::tui::TuiManager;
    use crate::wallet::keystore::EncryptedVault;
    use crate::wallet::vault::TruLiteClient;

    let dir = std::env::temp_dir().join(format!("truswap_take_ack_{}", rand::random::<u64>()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut v = EncryptedVault::open(&dir).unwrap();
    v.get_or_create_wallet().unwrap();
    let vault = Arc::new(tokio::sync::Mutex::new(v));
    let p2p = Arc::new(crate::tru_p2p::client::TruP2PNode::new(vec![]));
    let ob = Arc::new(Orderbook::new());
    let tui = Arc::new(TuiManager::new(
        "TRUtest".into(),
        "0x00".into(),
        String::new(),
        "http://127.0.0.1:0".into(),
    ));
    let tru = Arc::new(TruLiteClient::new(p2p, vault.clone()));
    let engine = Arc::new(SwapEngine::new(vault, tru, ob.clone(), tui.clone()));

    let (tx, mut rx) = mpsc::channel(4);
    let handle = RelayClientHandle::new_stub("ws://127.0.0.1:1", tx, true);
    let pending_clone = handle.pending_orders.clone();
    let (ui_tx, _) = broadcast::channel(8);

    let rival_responder = tokio::spawn(async move {
        if let Some(ClientMessage::TakeOrder(p)) = rx.recv().await {
            let rival_evt = serde_json::to_string(&RelayBroadcastEvent::OrderMatched {
                order_id: p.order_id.clone(),
                taker_base: "0x9999999999999999999999999999999999999999".into(),
                taker_solana: None,
                chain: "base".into(),
                taker_tru: "TLXmRivalTaker11111111111111111111".into(),
                taker_tru_pubkey: None,
                signature_base: None,
                signature_solana: None,
                signature_tru: None,
            })
            .unwrap();
            handle_text_frame(&rival_evt, &ob, &engine, &tui, &ui_tx, &pending_clone).await;

            tokio::time::sleep(Duration::from_millis(30)).await;
            let err_evt = serde_json::to_string(&RelayBroadcastEvent::Error {
                code: "ORDER_ALREADY_MATCHED".into(),
                message: format!("Order {} is already matched", p.order_id),
            })
            .unwrap();
            handle_text_frame(&err_evt, &ob, &engine, &tui, &ui_tx, &pending_clone).await;
        }
    });

    let res = handle
        .take_order(sample_take_payload("ord_rival_race"), Duration::from_millis(800))
        .await
        .unwrap_err();
    assert!(
        res.contains("ORDER_ALREADY_MATCHED"),
        "Multiplex take_order must ignore rival OrderMatched and surface ORDER_ALREADY_MATCHED error: {}",
        res
    );

    let _ = rival_responder.await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn test_submit_order_fallback_handles_snapshot_and_duplicate_after_slow_persistent_ack() {
    use crate::relay::protocol::{RelayOrder, RelayOrderSide, SignedOrderPayload};

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let server_task = tokio::spawn(async move {
        // Conn 1: sends OrderbookSnapshot already containing order_1 (persistent submit succeeded just before fallback connected)
        let (s1, _) = listener.accept().await.unwrap();
        let mut ws1 = accept_async(s1).await.unwrap();
        let snap = serde_json::to_string(&RelayBroadcastEvent::OrderbookSnapshot {
            orders: vec![RelayOrder {
                order_id: "ord_slow_snap".into(),
                side: RelayOrderSide::SellTru,
                amount_tru: 5.0,
                amount_usdc: 25.0,
                price: 5.0,
                hash160_hex: "aa".repeat(20),
                timelock: 1_900_000_000,
                maker_tru_address: "TLXmMaker1111111111111111111111111".into(),
                maker_tru_pubkey: None,
                maker_base_address: "0x1111111111111111111111111111111111111111".into(),
                maker_solana_address: None,
                chain: "base".into(),
                created_at: 1_800_000_000,
                is_matched: false,
            }],
            server_time: 1_800_000_001,
            mode: "Test".into(),
        })
        .unwrap();
        ws1.send(Message::Text(snap)).await.unwrap();
        let _ = ws1.close(None).await;

        // Conn 2: returns DUPLICATE_ORDER after already_dispatched=true -> must treat as Ok(())
        let (s2, _) = listener.accept().await.unwrap();
        let mut ws2 = accept_async(s2).await.unwrap();
        let _ = ws2.next().await;
        let dup_err = serde_json::to_string(&RelayBroadcastEvent::Error {
            code: "DUPLICATE_ORDER".into(),
            message: "Order ID or hash160 is already active in the orderbook".into(),
        })
        .unwrap();
        ws2.send(Message::Text(dup_err)).await.unwrap();
        let _ = ws2.close(None).await;

        // Conn 3: returns DUPLICATE_ORDER when NOT previously dispatched -> must propagate Err
        let (s3, _) = listener.accept().await.unwrap();
        let mut ws3 = accept_async(s3).await.unwrap();
        let _ = ws3.next().await;
        let dup_err2 = serde_json::to_string(&RelayBroadcastEvent::Error {
            code: "DUPLICATE_ORDER".into(),
            message: "Order ID or hash160 is already active in the orderbook".into(),
        })
        .unwrap();
        ws3.send(Message::Text(dup_err2)).await.unwrap();
        let _ = ws3.close(None).await;
    });

    let mk_payload = |oid: &str| SignedOrderPayload {
        order_id: oid.into(),
        side: RelayOrderSide::SellTru,
        amount_tru: 5.0,
        amount_usdc: 25.0,
        hash160_hex: "aa".repeat(20),
        timelock: 1_900_000_000,
        maker_tru_address: "TLXmMaker1111111111111111111111111".into(),
        maker_tru_pubkey: None,
        maker_base_address: "0x1111111111111111111111111111111111111111".into(),
        maker_solana_address: None,
        chain: "base".into(),
        signature_base: "00".repeat(65),
        signature_solana: None,
        signature_tru: None,
        created_at: Some(1_800_000_000),
    };

    // Case 1: persistent WS connected, slow ACK (30ms timeout) -> fallback sees order in OrderbookSnapshot -> Ok(())
    let (tx1, mut rx1) = mpsc::channel(4);
    let h1 = RelayClientHandle::new_stub(format!("ws://{}", addr), tx1, true);
    let drain1 = tokio::spawn(async move { let _ = rx1.recv().await; });
    assert!(
        h1.submit_order_with_ack(mk_payload("ord_slow_snap"), Duration::from_millis(30))
            .await
            .is_ok()
    );
    let _ = drain1.await;

    // Case 2: persistent WS connected, slow ACK -> fallback receives DUPLICATE_ORDER -> Ok(())
    let (tx2, mut rx2) = mpsc::channel(4);
    let h2 = RelayClientHandle::new_stub(format!("ws://{}", addr), tx2, true);
    let drain2 = tokio::spawn(async move { let _ = rx2.recv().await; });
    assert!(
        h2.submit_order_with_ack(mk_payload("ord_slow_dup"), Duration::from_millis(30))
            .await
            .is_ok()
    );
    let _ = drain2.await;

    // Case 3: disconnected persistent WS -> direct probe receives DUPLICATE_ORDER -> must return Err
    let (tx3, _rx3) = mpsc::channel(4);
    let h3 = RelayClientHandle::new_stub(format!("ws://{}", addr), tx3, false);
    let err = h3
        .submit_order_with_ack(mk_payload("ord_real_dup"), Duration::from_millis(500))
        .await
        .unwrap_err();
    assert!(err.contains("DUPLICATE_ORDER"), "expected DUPLICATE_ORDER, got {}", err);

    let _ = server_task.await;
}

