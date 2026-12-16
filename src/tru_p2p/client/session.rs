use prost::Message;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tracing::{debug, info, warn};

use super::types::TruP2PNode;
use crate::tru_p2p::wire::{
    create_framed_message, deserialize_frame, Addr, BlockProto, GetData, GetHeightRequest,
    HeightMessage, Inv, MessageType, Ping, Pong, TxProto, Version, HEADER_SIZE,
    MAINNET_NETWORK_ID, MAINNET_P2P_MAGIC, MAX_FRAME_PAYLOAD,
};

fn try_send_get_height(outbound_tx: &mpsc::Sender<Vec<u8>>) -> bool {
    let now_sec = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let req = GetHeightRequest {
        timestamp: now_sec,
        requester_id: "truswap-le".to_string(),
    };
    outbound_tx
        .try_send(create_framed_message(MessageType::GetHeight, &req))
        .is_ok()
}

impl TruP2PNode {
    pub(crate) async fn recompute_network_height(&self) -> u64 {
        let mut heights: Vec<u64> = {
            let peers = self.active_peers.lock().await;
            peers
                .iter()
                .map(|p| p.best_height.load(Ordering::Relaxed))
                .filter(|&h| h > 0 && h <= 5_000_000)
                .collect()
        };
        heights.sort_unstable();
        let agg = if heights.is_empty() {
            return self.current_height.load(Ordering::Relaxed);
        } else {
            // Lower median resists single/minority lying-peer height inflation
            heights[(heights.len() - 1) / 2]
        };
        self.current_height.store(agg, Ordering::Relaxed);
        agg
    }

    pub(crate) async fn run_peer_session(
        &self,
        endpoint: String,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        debug!("[TRU-P2P-LE] Connecting to seed/peer: {}", endpoint);
        let stream = tokio::time::timeout(
            tokio::time::Duration::from_secs(5),
            TcpStream::connect(&endpoint),
        )
        .await??;

        let (mut read_half, mut write_half) = stream.into_split();
        let (outbound_tx, mut outbound_rx) = mpsc::channel::<Vec<u8>>(1024);

        info!("[TRU-P2P-LE] Connected to {}", endpoint);

        let now_sec = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        let version_msg = Version {
            version: 2025,
            sub_version: concat!("TRUSWAP-LE/", env!("CARGO_PKG_VERSION")).to_string(),
            services: 0,
            timestamp: now_sec,
            addr_recv: endpoint.clone(),
            addr_from: "0.0.0.0:21833".to_string(),
            nonce: rand::random::<u64>(),
            user_agent: concat!("TRUSWAP-LE/", env!("CARGO_PKG_VERSION")).to_string(),
            start_height: self.current_height.load(Ordering::Relaxed) as u32,
            future_flag: "QuantumEncrypted=Yes;AIIntegration=High".to_string(),
            network_id: MAINNET_NETWORK_ID.to_string(),
        };

        let version_frame = create_framed_message(MessageType::Version, &version_msg);

        let run_res: Result<(), Box<dyn std::error::Error + Send + Sync>> = async {
            tokio::time::timeout(
                tokio::time::Duration::from_secs(10),
                write_half.write_all(&version_frame),
            )
            .await??;

            let mut writer_task = tokio::spawn(async move {
                while let Some(data) = outbound_rx.recv().await {
                    match tokio::time::timeout(
                        tokio::time::Duration::from_secs(10),
                        write_half.write_all(&data),
                    )
                    .await
                    {
                        Ok(Ok(())) => {}
                        _ => break,
                    }
                }
            });

            let mut read_buf = Vec::with_capacity(131072);
            let mut tmp_chunk = [0u8; 65536];
            let mut ping_ticker = tokio::time::interval(tokio::time::Duration::from_secs(25));
            let mut height_ticker = tokio::time::interval(tokio::time::Duration::from_secs(2));
            let mut handshake_complete = false;
            let mut version_received = false;
            let mut pending_version_height: Option<u64> = None;
            let peer_best_height = Arc::new(AtomicU64::new(0));
            let peer_unacked_since_ms = Arc::new(AtomicU64::new(0));
            let connected_at = tokio::time::Instant::now();
            let mut last_read_at = connected_at;

            let mut disconnect_err: Option<String> = None;

            'peer_loop: loop {
                tokio::select! {
                    writer_res = &mut writer_task => {
                        debug!("[TRU-P2P-LE] Writer task ended for {}: {:?}", endpoint, writer_res);
                        if !handshake_complete {
                            disconnect_err = Some("Writer ended before handshake completed".to_string());
                        }
                        break;
                    }
                    res = read_half.read(&mut tmp_chunk) => {
                        let n = match res {
                            Ok(n) if n > 0 => n,
                            _ => {
                                debug!("[TRU-P2P-LE] Read EOF or error on {}", endpoint);
                                if !handshake_complete {
                                    disconnect_err = Some("Peer closed before handshake completed".to_string());
                                }
                                break;
                            }
                        };
                        last_read_at = tokio::time::Instant::now();
                        read_buf.extend_from_slice(&tmp_chunk[..n]);

                        if read_buf.len() >= HEADER_SIZE {
                            if read_buf[0..4] != MAINNET_P2P_MAGIC {
                                warn!("[TRU-P2P-LE] Invalid TRU magic from {}. Dropping peer.", endpoint);
                                disconnect_err = Some("Invalid TRU P2P magic".to_string());
                                break 'peer_loop;
                            }
                            let raw_type = u32::from_le_bytes([read_buf[4], read_buf[5], read_buf[6], read_buf[7]]);
                            let Some(hdr_type) = MessageType::from_i32(raw_type as i32) else {
                                warn!("[TRU-P2P-LE] Invalid message type {} from {}. Dropping peer.", raw_type, endpoint);
                                disconnect_err = Some(format!("Invalid message type {}", raw_type));
                                break 'peer_loop;
                            };
                            let declared = u32::from_le_bytes([read_buf[8], read_buf[9], read_buf[10], read_buf[11]]) as usize;
                            let max_allowed = if !handshake_complete {
                                crate::tru_p2p::wire::MAX_CONTROL_FRAME_PAYLOAD
                            } else {
                                crate::tru_p2p::wire::max_payload_for_type(hdr_type)
                            };
                            if declared > max_allowed {
                                warn!("[TRU-P2P-LE] Payload {} for {:?} exceeds limit {} (handshake={}). Dropping {}.", declared, hdr_type, max_allowed, handshake_complete, endpoint);
                                disconnect_err = Some(format!("Oversized {:?} payload ({} > {})", hdr_type, declared, max_allowed));
                                break 'peer_loop;
                            }
                        }

                        // Allow a 128 KiB pipelining overshoot above MAX_FRAME_PAYLOAD so a full 80 MiB frame
                        // arriving in the same 64 KiB read chunk as the next frame does not disconnect an honest peer.
                        let buf_cap_limit = if !handshake_complete {
                            HEADER_SIZE + crate::tru_p2p::wire::MAX_CONTROL_FRAME_PAYLOAD + 131_072
                        } else {
                            HEADER_SIZE + MAX_FRAME_PAYLOAD + 131_072
                        };
                        if read_buf.len() > buf_cap_limit {
                            warn!("[TRU-P2P-LE] Read buffer {} exceeded allowed frame cap {} for {}. Dropping peer.", read_buf.len(), buf_cap_limit, endpoint);
                            disconnect_err = Some("Read buffer exceeded maximum allowed frame size".to_string());
                            break 'peer_loop;
                        }

                        loop {
                            let (base_msg, consumed) = match deserialize_frame(&read_buf) {
                                Ok(Some(res)) => res,
                                Ok(None) => break,
                                Err(e) => {
                                    warn!("[TRU-P2P-LE] Wire framing error from {}: {}. Dropping peer.", endpoint, e);
                                    disconnect_err = Some(format!("Wire framing error: {}", e));
                                    break 'peer_loop;
                                }
                            };
                            let _ = read_buf.drain(..consumed);

                            if read_buf.capacity() > 1024 * 1024 && read_buf.len() < 131072 {
                                read_buf.shrink_to(131072);
                            }

                            if let Some(msg_type) = MessageType::from_i32(base_msg.r#type) {
                                match msg_type {
                                    MessageType::Version => {
                                        if version_received {
                                            warn!("[TRU-P2P-LE] Rejecting duplicate VERSION from {}. Dropping peer.", endpoint);
                                            disconnect_err = Some("Duplicate VERSION message".to_string());
                                            break 'peer_loop;
                                        }
                                        if let Ok(remote_ver) = Version::decode(&base_msg.payload[..]) {
                                            if remote_ver.network_id != MAINNET_NETWORK_ID {
                                                warn!(
                                                    "[TRU-P2P-LE] Rejecting peer {} on empty or mismatched network_id '{}' (expected '{}')",
                                                    endpoint, remote_ver.network_id, MAINNET_NETWORK_ID
                                                );
                                                disconnect_err = Some(format!("Mismatched network_id '{}'", remote_ver.network_id));
                                                break 'peer_loop;
                                            }
                                            debug!(
                                                "[TRU-P2P-LE] Received VERSION from {}: subver={}, height={}",
                                                endpoint, remote_ver.sub_version, remote_ver.start_height
                                            );
                                            version_received = true;
                                            let remote_h = remote_ver.start_height as u64;
                                            if remote_h > 0 && remote_h <= 5_000_000 {
                                                peer_best_height.store(remote_h, Ordering::Relaxed);
                                                if handshake_complete {
                                                    let _ = self.recompute_network_height().await;
                                                } else {
                                                    pending_version_height = Some(remote_h);
                                                }
                                            }

                                            let verack = crate::tru_p2p::wire::VerAck { quantum_ack: "ack".to_string() };
                                            if outbound_tx.try_send(create_framed_message(MessageType::VerAck, &verack)).is_err()
                                                || !try_send_get_height(&outbound_tx)
                                            {
                                                warn!("[TRU-P2P-LE] Outbound queue saturated for {}. Dropping stalled peer.", endpoint);
                                                disconnect_err = Some("Outbound queue saturated during handshake".to_string());
                                                break 'peer_loop;
                                            }
                                        } else {
                                            disconnect_err = Some("Malformed VERSION payload".to_string());
                                            break 'peer_loop;
                                        }
                                    }
                                    MessageType::VerAck => {
                                        if !version_received {
                                            warn!("[TRU-P2P-LE] Rejecting premature VERACK before VERSION from {}", endpoint);
                                            disconnect_err = Some("Premature VERACK before VERSION".to_string());
                                            break 'peer_loop;
                                        }
                                        handshake_complete = true;
                                        if let Some(remote_h) = pending_version_height.take() {
                                            peer_best_height.store(remote_h, Ordering::Relaxed);
                                        }
                                        info!("[TRU-P2P-LE] Handshake established with {}", endpoint);
                                        {
                                            let mut peers = self.active_peers.lock().await;
                                            if !peers.iter().any(|p| p.same_channel(&outbound_tx)) {
                                                peers.push(super::types::ActivePeer::new(
                                                    outbound_tx.clone(),
                                                    peer_best_height.clone(),
                                                    peer_unacked_since_ms.clone(),
                                                ));
                                                self.peer_count.store(peers.len() as u64, Ordering::SeqCst);
                                            }
                                        }
                                        let _ = self.recompute_network_height().await;
                                    }
                                    MessageType::Ping => {
                                        if let Ok(ping) = Ping::decode(&base_msg.payload[..]) {
                                            let pong = Pong { nonce: ping.nonce };
                                            let frame = create_framed_message(MessageType::Pong, &pong);
                                            if outbound_tx.try_send(frame).is_err() {
                                                warn!("[TRU-P2P-LE] Outbound queue full responding to Ping from {}. Dropping stalled peer.", endpoint);
                                                disconnect_err = Some("Outbound queue saturated on Ping".to_string());
                                                break 'peer_loop;
                                            }
                                        }
                                    }
                                    _ if !handshake_complete => {
                                        debug!("[TRU-P2P-LE] Dropping pre-handshake message {:?} from {}", msg_type, endpoint);
                                    }
                                    MessageType::Height => {
                                        if let Ok(h) = HeightMessage::decode(&base_msg.payload[..]) {
                                            if h.height > 0 && h.height <= 5_000_000 {
                                                peer_best_height.fetch_max(h.height, Ordering::Relaxed);
                                                let prev_agg = self.current_height.load(Ordering::Relaxed);
                                                let new_agg = self.recompute_network_height().await;
                                                if new_agg > prev_agg {
                                                    info!("[TRU-P2P-LE] Tip height updated from {}: #{}", endpoint, new_agg);
                                                    self.tip_notify.notify_waiters();
                                                }
                                            }
                                        }
                                    }
                                    MessageType::Inv => {
                                        if let Ok(inv) = Inv::decode(&base_msg.payload[..]) {
                                            if inv.inventory.iter().any(|item| item.starts_with("b:"))
                                                && !try_send_get_height(&outbound_tx)
                                            {
                                                warn!("[TRU-P2P-LE] Outbound queue full for {}. Dropping stalled peer.", endpoint);
                                                disconnect_err = Some("Outbound queue saturated on Inv".to_string());
                                                break 'peer_loop;
                                            }

                                            let items: Vec<String> = inv.inventory
                                                .iter()
                                                .filter(|item| item.starts_with("b:") || item.starts_with("t:"))
                                                .take(128)
                                                .cloned()
                                                .collect();
                                            if !items.is_empty() {
                                                let get_data = GetData { inventory: items };
                                                let frame = create_framed_message(MessageType::GetData, &get_data);
                                                if outbound_tx.try_send(frame).is_err() {
                                                    warn!("[TRU-P2P-LE] Outbound queue full sending GetData to {}. Dropping stalled peer.", endpoint);
                                                    disconnect_err = Some("Outbound queue saturated on GetData".to_string());
                                                    break 'peer_loop;
                                                }
                                            }
                                        }
                                    }
                                    MessageType::Addr => {
                                        if let Ok(addr_msg) = Addr::decode(&base_msg.payload[..]) {
                                            let (new_discovered, snapshot) = {
                                                let mut known = self.known_peers.lock().await;
                                                let discovered: Vec<String> = addr_msg
                                                    .addresses
                                                    .into_iter()
                                                    .filter_map(|a| {
                                                        let t = a.trim().to_string();
                                                        if !t.is_empty() && known.len() < 2000 && super::types::is_valid_gossip_peer(&t) && known.insert(t.clone()) {
                                                            Some(t)
                                                        } else {
                                                            None
                                                        }
                                                    })
                                                    .collect();
                                                let snap = if !discovered.is_empty() {
                                                    Some(known.clone())
                                                } else {
                                                    None
                                                };
                                                (discovered, snap)
                                            };
                                            if let Some(set_snapshot) = snapshot {
                                                info!("[TRU-P2P-LE] Auto-discovered {} new peer(s) from {}", new_discovered.len(), endpoint);
                                                self.wake_supervisor.notify_one();
                                                if let Some(ref dir) = self.data_dir {
                                                    let d = dir.clone();
                                                    drop(tokio::task::spawn_blocking(move || {
                                                        let _ = crate::tru_p2p::peer_cache::save_cached_peers(&d, &set_snapshot);
                                                    }));
                                                }
                                            }
                                        }
                                    }
                                    MessageType::Tx => {
                                        if let Ok(tx) = TxProto::decode(&base_msg.payload[..]) {
                                            debug!("[TRU-P2P-LE] Incoming TX: {}", tx.txid);
                                            let _ = self.tx_broadcast_tx.send(tx);
                                        }
                                    }
                                    MessageType::Block => {
                                        if let Ok(blk) = BlockProto::decode(&base_msg.payload[..]) {
                                            peer_unacked_since_ms.store(0, Ordering::Relaxed);
                                            debug!("[TRU-P2P-LE] Incoming BLOCK: #{} {}", blk.height, blk.hash);
                                            let _ = self.block_broadcast_tx.send(blk);
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                    _ = height_ticker.tick() => {
                        if (!handshake_complete && connected_at.elapsed() > tokio::time::Duration::from_secs(10))
                            || last_read_at.elapsed() > tokio::time::Duration::from_secs(35)
                        {
                            debug!("[TRU-P2P-LE] Peer {} timed out (handshake={}, idle={}s). Dropping.", endpoint, handshake_complete, last_read_at.elapsed().as_secs());
                            disconnect_err = Some(format!("Peer timed out (handshake={})", handshake_complete));
                            break;
                        }
                        if handshake_complete && !try_send_get_height(&outbound_tx) {
                            disconnect_err = Some("Outbound queue saturated on GetHeight".to_string());
                            break;
                        }
                    }
                    _ = ping_ticker.tick() => {
                        if !handshake_complete {
                            continue;
                        }
                        let ping = Ping { nonce: rand::random::<u64>() };
                        if outbound_tx.try_send(create_framed_message(MessageType::Ping, &ping)).is_err() {
                            disconnect_err = Some("Outbound queue saturated on Ping".to_string());
                            break;
                        }
                    }
                }
            }

            writer_task.abort();
            match disconnect_err {
                Some(reason) => Err(Box::new(std::io::Error::other(reason)) as Box<dyn std::error::Error + Send + Sync>),
                None => Ok(()),
            }
        }.await;

        {
            let mut peers = self.active_peers.lock().await;
            peers.retain(|p| !p.same_channel(&outbound_tx));
            self.peer_count.store(peers.len() as u64, Ordering::SeqCst);
        }
        let _ = self.recompute_network_height().await;

        warn!("[TRU-P2P-LE] Disconnected from peer: {}", endpoint);
        run_res
    }
}

