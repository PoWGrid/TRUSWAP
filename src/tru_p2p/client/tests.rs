use std::sync::Arc;

use super::types::TruP2PNode;
use crate::tru_p2p::wire::{create_framed_message, GetBlockRequest, MessageType};

#[tokio::test]
#[ignore = "requires live TRU seed node"]
async fn test_live_handshake_with_seed() {
    let node = Arc::new(TruP2PNode::new(vec!["137.184.68.43:21833".to_string()]));
    let handle = node.clone().start();

    for _ in 0..8 {
        tokio::time::sleep(tokio::time::Duration::from_millis(500)).await;
        if node.peer_count() > 0 && node.current_height() > 0 {
            break;
        }
    }

    let height = node.current_height();
    let peers = node.peer_count();
    node.stop();
    handle.abort();

    println!("Connected peers: {}, Chain height: {}", peers, height);
    assert!(peers >= 1, "Should connect to at least 1 seed");
    assert!(height > 0, "Should receive chain height > 0 from mainnet seed");
}

#[tokio::test]
#[ignore = "requires live TRU seed node"]
async fn test_live_get_block() {
    let node = Arc::new(TruP2PNode::new(vec!["137.184.68.43:21833".to_string()]));
    let handle = node.clone().start();

    for _ in 0..10 {
        tokio::time::sleep(tokio::time::Duration::from_millis(400)).await;
        if node.peer_count() > 0 {
            break;
        }
    }

    let mut rx = node.subscribe_blocks();
    let req = GetBlockRequest { height: 1 };
    let frame = create_framed_message(MessageType::GetBlock, &req);
    let peers = node.active_peers.lock().await;
    if let Some(peer) = peers.first() {
        let _ = peer.send(frame).await;
    }
    drop(peers);

    let received = tokio::time::timeout(tokio::time::Duration::from_secs(5), rx.recv()).await;
    node.stop();
    handle.abort();

    match received {
        Ok(Ok(blk)) => {
            println!(
                "SUCCESS received block #{} hash={} txs_count={}",
                blk.height,
                blk.hash,
                blk.transactions.len()
            );
            if let Some(first_tx) = blk.transactions.first() {
                println!("First TX raw: {}", first_tx);
            }
        }
        e => println!("Block fetch error or timeout: {:?}", e),
    }
}

#[test]
fn test_is_valid_gossip_peer_ssrf_prevention() {
    use super::types::is_valid_gossip_peer;

    // Reject loopback (127.0.0.1, ::1)
    assert!(!is_valid_gossip_peer("127.0.0.1:21833"));
    assert!(!is_valid_gossip_peer("127.0.0.1:80"));
    assert!(!is_valid_gossip_peer("[::1]:21833"));

    // Reject cloud metadata & link-local (169.254.x.x, fe80::/10)
    assert!(!is_valid_gossip_peer("169.254.169.254:80"));
    assert!(!is_valid_gossip_peer("169.254.1.1:21833"));
    assert!(!is_valid_gossip_peer("[fe80::1]:21833"));

    // Reject private IP ranges (RFC 1918 & RFC 4193)
    assert!(!is_valid_gossip_peer("10.0.0.1:21833"));
    assert!(!is_valid_gossip_peer("172.16.0.1:21833"));
    assert!(!is_valid_gossip_peer("192.168.1.100:21833"));
    assert!(!is_valid_gossip_peer("[fc00::1]:21833"));
    assert!(!is_valid_gossip_peer("[fd12:3456:789a::1]:21833"));

    // Reject unspecified and broadcast
    assert!(!is_valid_gossip_peer("0.0.0.0:21833"));
    assert!(!is_valid_gossip_peer("[::]:21833"));
    assert!(!is_valid_gossip_peer("255.255.255.255:21833"));

    // Reject invalid port or malformed
    assert!(!is_valid_gossip_peer("137.184.68.43:0"));
    assert!(!is_valid_gossip_peer("not-an-ip:21833"));
    assert!(!is_valid_gossip_peer("137.184.68.43"));

    // Reject IPv4-mapped IPv6 addresses targeting loopback, metadata, or private ranges ([H-10])
    assert!(!is_valid_gossip_peer("[::ffff:127.0.0.1]:21833"));
    assert!(!is_valid_gossip_peer("[::ffff:169.254.169.254]:80"));
    assert!(!is_valid_gossip_peer("[::ffff:10.0.0.1]:21833"));
    assert!(!is_valid_gossip_peer("[::ffff:0.0.0.0]:21833"));

    // Accept valid public IPv4 / IPv6 endpoints
    assert!(is_valid_gossip_peer("137.184.68.43:21833"));
    assert!(is_valid_gossip_peer("8.8.8.8:21833"));
    assert!(is_valid_gossip_peer("[2606:4700:4700::1111]:21833"));
}

#[tokio::test]
async fn test_security_h10_empty_network_id_rejected_and_median_height_resists_outlier() {
    use std::sync::atomic::AtomicU64;
    use tokio::io::AsyncWriteExt;
    use tokio::sync::mpsc;
    use super::types::ActivePeer;
    use crate::tru_p2p::wire::Version;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = tokio::spawn(async move {
        if let Ok((mut sock, _)) = listener.accept().await {
            let empty_net_ver = Version {
                version: 2025, sub_version: "bad".into(), services: 0, timestamp: 1,
                addr_recv: "127.0.0.1:1".into(), addr_from: "127.0.0.1:2".into(), nonce: 7,
                user_agent: "bad".into(), start_height: 9_999_999, future_flag: String::new(),
                network_id: String::new(),
            };
            let _ = sock.write_all(&create_framed_message(MessageType::Version, &empty_net_ver)).await;
            tokio::time::sleep(tokio::time::Duration::from_millis(200)).await;
        }
    });
    let node = Arc::new(TruP2PNode::new(vec![]));
    let _ = node.run_peer_session(addr.to_string()).await;
    assert_eq!(node.peer_count(), 0);
    assert_eq!(node.current_height(), 0, "Empty network_id peer must be rejected");
    srv.abort();

    let (tx0, _rx0) = mpsc::channel(4);
    let (tx1, _rx1) = mpsc::channel(4);
    let (tx2, _rx2) = mpsc::channel(4);
    {
        let mut peers = node.active_peers.lock().await;
        peers.push(ActivePeer::new(tx0, Arc::new(AtomicU64::new(90_000)), Arc::new(AtomicU64::new(0))));
        peers.push(ActivePeer::new(tx1, Arc::new(AtomicU64::new(90_001)), Arc::new(AtomicU64::new(0))));
        peers.push(ActivePeer::new(tx2, Arc::new(AtomicU64::new(4_999_999)), Arc::new(AtomicU64::new(0))));
    }
    let agg = node.recompute_network_height().await;
    assert_eq!(agg, 90_001, "Median peer height must ignore single lying peer outlier");
}

#[tokio::test]
async fn test_peer_session_rejects_premature_verack_and_wrong_network_id() {
    use tokio::io::AsyncWriteExt;
    use crate::tru_p2p::wire::{VerAck, Version};

    let l1 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a1 = l1.local_addr().unwrap();
    let s1 = tokio::spawn(async move {
        if let Ok((mut sock, _)) = l1.accept().await {
            let f = create_framed_message(MessageType::VerAck, &VerAck { quantum_ack: "ack".into() });
            let _ = sock.write_all(&f).await;
            tokio::time::sleep(tokio::time::Duration::from_millis(200)).await;
        }
    });
    let node1 = Arc::new(TruP2PNode::new(vec![]));
    let _ = node1.run_peer_session(a1.to_string()).await;
    assert_eq!(node1.peer_count(), 0);
    s1.abort();

    let l2 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a2 = l2.local_addr().unwrap();
    let s2 = tokio::spawn(async move {
        if let Ok((mut sock, _)) = l2.accept().await {
            let bad_ver = Version {
                version: 2025, sub_version: "bad".into(), services: 0, timestamp: 1,
                addr_recv: "127.0.0.1:1".into(), addr_from: "127.0.0.1:2".into(), nonce: 7,
                user_agent: "bad".into(), start_height: 9_999_999, future_flag: String::new(),
                network_id: "tru-testnet".into(),
            };
            let _ = sock.write_all(&create_framed_message(MessageType::Version, &bad_ver)).await;
            tokio::time::sleep(tokio::time::Duration::from_millis(200)).await;
        }
    });
    let node2 = Arc::new(TruP2PNode::new(vec![]));
    let _ = node2.run_peer_session(a2.to_string()).await;
    assert_eq!(node2.peer_count(), 0);
    assert_eq!(node2.current_height(), 0, "Rejected wrong-network peer must not alter current_height");
    s2.abort();
}

#[tokio::test]
async fn test_get_block_with_offset_rotates_and_skips_stalled_peers() {
    use std::sync::atomic::{AtomicU64, Ordering};
    use tokio::sync::mpsc;
    use super::types::ActivePeer;

    let node = TruP2PNode::new(vec![]);
    let (tx0, mut rx0) = mpsc::channel(16);
    let (tx1, mut rx1) = mpsc::channel(16);
    let (tx2, mut rx2) = mpsc::channel(16);
    let unacked0 = Arc::new(AtomicU64::new(0));
    let unacked1 = Arc::new(AtomicU64::new(0));
    let unacked2 = Arc::new(AtomicU64::new(0));

    {
        let mut peers = node.active_peers.lock().await;
        peers.push(ActivePeer::new(tx0, Arc::new(AtomicU64::new(90_000)), unacked0.clone()));
        peers.push(ActivePeer::new(tx1, Arc::new(AtomicU64::new(90_000)), unacked1.clone()));
        peers.push(ActivePeer::new(tx2, Arc::new(AtomicU64::new(1_000)), unacked2.clone()));
    }

    // Peer 2 has best_height 1_000 < 5_000, so candidates are [0, 1].
    assert!(node.send_get_block_with_offset(5_000, 0).await);
    assert!(rx0.try_recv().is_ok());
    assert!(node.send_get_block_with_offset(5_000, 1).await);
    assert!(rx1.try_recv().is_ok());
    assert!(rx2.try_recv().is_err());

    // Simulate peer 0 unacked for > 1.5s; batch skips stalled peer 0 and low-height peer 2.
    unacked0.store(unacked0.load(Ordering::Relaxed).saturating_sub(2_500), Ordering::Relaxed);
    let dispatched = node.send_get_blocks_batch(&[5_001, 5_002]).await;
    assert_eq!(dispatched, 2);
    assert!(rx0.try_recv().is_err());
    assert!(rx1.try_recv().is_ok());
    assert!(rx1.try_recv().is_ok());

    // Offset >= 2 broadcasts across eligible peers so head-of-line retry recovers quickly.
    assert!(node.send_get_block_with_offset(5_003, 2).await);
    assert!(rx1.try_recv().is_ok());
}
