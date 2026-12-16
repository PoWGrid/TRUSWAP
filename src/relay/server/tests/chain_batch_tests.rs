use std::sync::Arc;

use axum::body::to_bytes;
use axum::extract::{Query, State};
use tokio::net::TcpListener;

use crate::config::Config;
use crate::relay::base_watcher::BaseWatcher;
use crate::relay::protection::ConnectionGuard;
use crate::relay::server::create_relay_router;
use crate::relay::server::explorer::explorer_chain_blocks_handler;
use crate::relay::server::types::{ChainBlocksBatchQuery, RelayServerContext};
use crate::relay::solana_watcher::SolanaWatcher;
use crate::relay::state::HotOrderbookState;
use crate::relay::utxo_guard::UtxoGuard;
use crate::tru_p2p::scanner::chain_batch::{decode_chain_batch_bytes, decode_chain_batch_gzip};
use crate::tru_p2p::scanner::pipeline::initial_sync::sync_from_relay_batches;
use crate::tru_p2p::wire::BlockProto;
use crate::tru_p2p::BlockScanner;

fn real_genesis_blocks_1_to_3() -> [BlockProto; 3] {
    [
        BlockProto {
            height: 1,
            hash: "b62fba2600030d97a06916b17694bec8d97ca14c1db682b2e57b424bd6000000".into(),
            header: "1|0000000000000000000000000000000000000000000000000000000000000000|daca4ceae9b5f0ee1bd30eaa93522666bcf37560b6a7310657eb1f7cac7ec139|1745982427|503382015|46045855".into(),
            transactions: vec![
                "daca4ceae9b5f0ee1bd30eaa93522666bcf37560b6a7310657eb1f7cac7ec139|1|1|1|0000000000000000000000000000000000000000000000000000000000000000|0|47454e455349533a313734353938323432373a30||4294967295|5000000000|76a9142004155a5d7120f6d3c792a9c881544f86ae4a7c88ac".into(),
            ],
            chain_work: 0,
            token_metadata: String::new(),
        },
        BlockProto {
            height: 2,
            hash: "422b8e88c356813d36ec5a6db9b2d26d2669ba18c25f80829f7415d0e9000000".into(),
            header: "1|b62fba2600030d97a06916b17694bec8d97ca14c1db682b2e57b424bd6000000|4f85be509c4875ccbcb1eeeb69c974d007cbc286218f65e2824c9c01c46ea840|1789333669|503382015|2156279598".into(),
            transactions: vec![
                "4f85be509c4875ccbcb1eeeb69c974d007cbc286218f65e2824c9c01c46ea840|1|1|1|0000000000000000000000000000000000000000000000000000000000000000|0|5452553a327c41492d475055f09fa7a03a30||4294967295|5000000000|76a914cd42c92496888190e761c540df8d3128bbc7d11f88ac".into(),
            ],
            chain_work: 0,
            token_metadata: String::new(),
        },
        BlockProto {
            height: 3,
            hash: "0de085a0e1b0b3d8e128774a54fede3d2f5f41ee10fa62c20e7698921a000000".into(),
            header: "1|422b8e88c356813d36ec5a6db9b2d26d2669ba18c25f80829f7415d0e9000000|fe9d400790a25a0382c1f91317f6989a68277bc2d76abe805846aee84078c570|1789333673|503382015|2159141743".into(),
            transactions: vec![
                "fe9d400790a25a0382c1f91317f6989a68277bc2d76abe805846aee84078c570|1|1|1|0000000000000000000000000000000000000000000000000000000000000000|0|5452553a337c41492d475055f09fa7a03a30||4294967295|5000000000|76a914cd42c92496888190e761c540df8d3128bbc7d11f88ac".into(),
            ],
            chain_work: 0,
            token_metadata: String::new(),
        },
    ]
}

fn build_test_relay_ctx(scanner: Arc<BlockScanner>) -> RelayServerContext {
    let cfg = Config::default();
    RelayServerContext {
        orderbook: HotOrderbookState::new(),
        guard: ConnectionGuard::new(64),
        utxo_guard: UtxoGuard::new(),
        base_watcher: BaseWatcher::new(&cfg),
        solana_watcher: SolanaWatcher::new(&cfg),
        mode_str: "Test".to_string(),
        block_scanner: scanner,
    }
}

#[tokio::test]
async fn test_relay_chain_batch_endpoint_and_client_trustless_sync() {
    let p2p_relay = Arc::new(crate::tru_p2p::client::TruP2PNode::new(vec![]));
    let relay_scanner = Arc::new(BlockScanner::new(
        p2p_relay,
        Arc::new(crate::swap::Orderbook::new()),
    ));
    relay_scanner.enable_batch_export();

    let blocks = real_genesis_blocks_1_to_3();
    let expected_tip_hash = blocks[2].hash.clone();
    relay_scanner.sync_verified_blocks_snapshot(&blocks).await;

    let ctx = build_test_relay_ctx(relay_scanner.clone());
    let direct_resp = explorer_chain_blocks_handler(
        State(ctx.clone()),
        Query(ChainBlocksBatchQuery {
            from: Some(1),
            limit: Some(2),
            format: None,
        }),
    )
    .await;
    assert_eq!(direct_resp.headers().get("x-block-count").unwrap(), "2");
    assert_eq!(direct_resp.headers().get("x-chain-tip-height").unwrap(), "3");
    let raw = to_bytes(direct_resp.into_body(), 1024 * 1024).await.unwrap();
    let decoded = decode_chain_batch_gzip(&raw).unwrap();
    assert_eq!(decoded.len(), 2);
    assert_eq!(decoded[0].height, 1);
    assert_eq!(decoded[1].height, 2);

    let pb_resp = explorer_chain_blocks_handler(
        State(ctx.clone()),
        Query(ChainBlocksBatchQuery {
            from: Some(1),
            limit: Some(2),
            format: Some("pb".to_string()),
        }),
    )
    .await;
    assert_eq!(
        pb_resp.headers().get(axum::http::header::CONTENT_TYPE).unwrap(),
        "application/vnd.truswap.chain-batch-pb+gzip"
    );
    assert_eq!(pb_resp.headers().get("x-block-count").unwrap(), "2");
    let raw_pb = to_bytes(pb_resp.into_body(), 1024 * 1024).await.unwrap();
    assert!(raw_pb.starts_with(crate::tru_p2p::scanner::chain_batch::CHAIN_BATCH_PB_MAGIC));
    let decoded_pb = decode_chain_batch_bytes(&raw_pb).unwrap();
    assert_eq!(decoded_pb, decoded);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = create_relay_router(ctx);
    let server_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let p2p_client = Arc::new(crate::tru_p2p::client::TruP2PNode::new(vec![]));
    let client_scanner = Arc::new(BlockScanner::new(
        p2p_client,
        Arc::new(crate::swap::Orderbook::new()),
    ));
    client_scanner
        .set_relay_ws_url(&format!("ws://{}/orderbook", addr))
        .await;

    let tmp_cache = std::env::temp_dir().join(format!(
        "tru_batch_ok_{}.dat",
        rand::random::<u64>()
    ));
    let mut client_blocks = Vec::new();
    let mut last_saved = 0u64;
    let verified = sync_from_relay_batches(
        &client_scanner,
        &tmp_cache,
        &mut client_blocks,
        0,
        &mut last_saved,
    )
    .await;
    let _ = std::fs::remove_file(&tmp_cache);
    server_handle.abort();

    assert_eq!(verified, 3);
    assert_eq!(client_scanner.verified_height(), 3);
    assert_eq!(client_scanner.scanned_height(), 3);
    assert_eq!(client_scanner.integrity_violations(), 0);
    assert_eq!(client_blocks.len(), 3);
    assert_eq!(client_scanner.last_verified_hash().await, expected_tip_hash);
}

#[tokio::test]
async fn test_relay_chain_batch_rejects_tampered_block_fail_closed() {
    let p2p_relay = Arc::new(crate::tru_p2p::client::TruP2PNode::new(vec![]));
    let relay_scanner = Arc::new(BlockScanner::new(
        p2p_relay,
        Arc::new(crate::swap::Orderbook::new()),
    ));
    relay_scanner.enable_batch_export();

    let [b1, b2, mut b3_forged] = real_genesis_blocks_1_to_3();
    // Replace block #3 with forged prev_hash / tx so local validation fails closed
    b3_forged.transactions.push(b1.transactions[0].clone());

    relay_scanner
        .sync_verified_blocks_snapshot(&[b1, b2.clone(), b3_forged])
        .await;

    let ctx = build_test_relay_ctx(relay_scanner);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = create_relay_router(ctx);
    let server_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let p2p_client = Arc::new(crate::tru_p2p::client::TruP2PNode::new(vec![]));
    let client_scanner = Arc::new(BlockScanner::new(
        p2p_client,
        Arc::new(crate::swap::Orderbook::new()),
    ));
    client_scanner
        .set_relay_ws_url(&format!("ws://{}/orderbook", addr))
        .await;

    let tmp_cache = std::env::temp_dir().join(format!(
        "tru_batch_bad_{}.dat",
        rand::random::<u64>()
    ));
    let mut client_blocks = Vec::new();
    let mut last_saved = 0u64;
    let verified = sync_from_relay_batches(
        &client_scanner,
        &tmp_cache,
        &mut client_blocks,
        0,
        &mut last_saved,
    )
    .await;
    let _ = std::fs::remove_file(&tmp_cache);
    server_handle.abort();

    assert_eq!(verified, 2, "Only #1 and #2 must verify; forged #3 must be rejected");
    assert_eq!(client_scanner.verified_height(), 2);
    assert_eq!(client_blocks.len(), 2);
    assert_eq!(client_scanner.last_verified_hash().await, b2.hash);
    assert!(client_scanner.integrity_violations() >= 1);
}

#[tokio::test]
async fn test_relay_chain_batch_finalized_ram_cache_hit_and_invalidation() {
    let p2p_relay = Arc::new(crate::tru_p2p::client::TruP2PNode::new(vec![]));
    let relay_scanner = Arc::new(BlockScanner::new(
        p2p_relay,
        Arc::new(crate::swap::Orderbook::new()),
    ));
    relay_scanner.enable_batch_export();

    let blocks: Vec<BlockProto> = (1..=150)
        .map(|h| BlockProto {
            height: h,
            hash: format!("{:064x}", h),
            header: format!("1|00|00|1745982427|503382015|{}", h),
            transactions: vec![format!("tx_{}", h)],
            chain_work: h as u64,
            token_metadata: String::new(),
        })
        .collect();
    relay_scanner.sync_verified_blocks_snapshot(&blocks).await;

    // Finalized page (last_h = 10, tip = 150 -> last_h + 100 <= tip) should populate RAM cache.
    let (b1, count1, tip1) = relay_scanner
        .export_encoded_chain_batch(1, 10, true)
        .await
        .unwrap();
    assert_eq!(count1, 10);
    assert_eq!(tip1, 150);

    let (b2, count2, tip2) = relay_scanner
        .export_encoded_chain_batch(1, 10, true)
        .await
        .unwrap();
    assert_eq!(count2, 10);
    assert_eq!(tip2, 150);
    assert_eq!(
        b1.as_ptr(),
        b2.as_ptr(),
        "Repeat finalized batch export must reuse zero-copy Bytes from RAM cache"
    );

    // Non-finalized page near tip (last_h = 150 > tip - 100) must not hit static cache across calls.
    let (tail1, tail_count1, _) = relay_scanner
        .export_encoded_chain_batch(141, 10, true)
        .await
        .unwrap();
    let (tail2, tail_count2, _) = relay_scanner
        .export_encoded_chain_batch(141, 10, true)
        .await
        .unwrap();
    assert_eq!(tail_count1, 10);
    assert_eq!(tail_count2, 10);
    assert_ne!(
        tail1.as_ptr(),
        tail2.as_ptr(),
        "Near-tip batch must not be cached before 100 confirmations"
    );

    // Truncating verified blocks must clear the RAM batch cache.
    relay_scanner.truncate_verified_blocks_snapshot(120).await;
    let (b3, _, tip3) = relay_scanner
        .export_encoded_chain_batch(1, 10, true)
        .await
        .unwrap();
    assert_eq!(tip3, 120);
    assert_ne!(
        b1.as_ptr(),
        b3.as_ptr(),
        "Truncate must invalidate cached batch Bytes"
    );
}
