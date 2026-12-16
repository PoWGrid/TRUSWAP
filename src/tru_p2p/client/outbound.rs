use std::sync::atomic::Ordering;
use std::time::{SystemTime, UNIX_EPOCH};
use tracing::{debug, info};

use super::types::{ActivePeer, TruP2PNode};
use crate::tru_p2p::wire::{
    create_framed_message, GetBlockRequest, GetHeightRequest, Inv, MessageType, TxProto,
};

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// Selects peers capable of serving `target_height`, skipping peers with unacked requests aged 1.5s..15s.
pub(crate) fn select_block_peers(peers: &[ActivePeer], target_height: u64, now: u64) -> Vec<usize> {
    let mut healthy = Vec::new();
    let mut by_height = Vec::new();
    for (idx, p) in peers.iter().enumerate() {
        let bh = p.best_height.load(Ordering::Relaxed);
        if bh == 0 || bh >= target_height {
            by_height.push(idx);
            let unacked = p.unacked_since_ms.load(Ordering::Relaxed);
            let age = now.saturating_sub(unacked);
            if unacked == 0 || age <= 1500 {
                healthy.push(idx);
            } else if age >= 15_000 {
                p.unacked_since_ms.store(0, Ordering::Relaxed);
                healthy.push(idx);
            }
        }
    }
    if !healthy.is_empty() {
        healthy
    } else if !by_height.is_empty() {
        by_height
    } else {
        (0..peers.len()).collect()
    }
}

fn mark_peer_unacked(peer: &ActivePeer, now: u64) {
    let _ = peer
        .unacked_since_ms
        .compare_exchange(0, now, Ordering::Relaxed, Ordering::Relaxed);
}

impl TruP2PNode {
    /// Broadcasts a newly signed transaction to all active P2P peers without holding `active_peers` across channel sends.
    pub async fn broadcast_tx(&self, txid: &str, raw: &[u8]) -> Result<(), String> {
        let peer_txs: Vec<tokio::sync::mpsc::Sender<Vec<u8>>> = {
            let peers = self.active_peers.lock().await;
            if peers.is_empty() {
                return Err("No active TRU P2P peers connected to broadcast transaction".to_string());
            }
            peers.iter().map(|p| p.tx.clone()).collect()
        };

        let inv_item = format!("t:{}", txid);
        let inv_msg = Inv {
            inventory: vec![inv_item],
        };
        let inv_frame = create_framed_message(MessageType::Inv, &inv_msg);

        let tx_msg = TxProto {
            txid: txid.to_string(),
            raw: raw.to_vec(),
        };
        let tx_frame = create_framed_message(MessageType::Tx, &tx_msg);

        let peer_count = peer_txs.len();
        let mut sent_count = 0;
        for tx in peer_txs {
            let _ = tokio::time::timeout(
                std::time::Duration::from_secs(2),
                tx.send(inv_frame.clone()),
            )
            .await;
            if matches!(
                tokio::time::timeout(
                    std::time::Duration::from_secs(2),
                    tx.send(tx_frame.clone()),
                )
                .await,
                Ok(Ok(()))
            ) {
                sent_count += 1;
            }
        }

        if sent_count == 0 {
            return Err(format!(
                "Failed to deliver TX {} to any of {} connected TRU P2P peers",
                txid, peer_count
            ));
        }

        info!(
            "[TRU-P2P] Broadcasted TX {} directly to {}/{} connected peers",
            txid, sent_count, peer_count
        );
        Ok(())
    }

    /// Asynchronously requests a block at the given height from a healthy active peer.
    pub async fn send_get_block(&self, height: u64) -> bool {
        self.send_get_block_with_offset(height, 0).await
    }

    /// Requests a block rotating across eligible peers by `offset`, broadcasting on repeated retries.
    pub async fn send_get_block_with_offset(&self, height: u64, offset: usize) -> bool {
        let req = GetBlockRequest { height };
        let frame = create_framed_message(MessageType::GetBlock, &req);
        let now = now_ms();

        let target_txs: Vec<tokio::sync::mpsc::Sender<Vec<u8>>> = {
            let peers = self.active_peers.lock().await;
            if peers.is_empty() {
                return false;
            }
            let candidates = select_block_peers(&peers, height, now);
            if offset >= 2 {
                let targets: Vec<usize> = if offset >= 4 {
                    (0..peers.len()).collect()
                } else {
                    candidates
                };
                targets
                    .into_iter()
                    .map(|idx| {
                        mark_peer_unacked(&peers[idx], now);
                        peers[idx].tx.clone()
                    })
                    .collect()
            } else {
                let idx = candidates[(height as usize).wrapping_add(offset) % candidates.len()];
                mark_peer_unacked(&peers[idx], now);
                vec![peers[idx].tx.clone()]
            }
        };

        let mut sent = false;
        for tx in target_txs {
            if tx.try_send(frame.clone()).is_ok() {
                sent = true;
            }
        }
        sent
    }

    /// Requests multiple blocks distributed evenly across healthy responsive peers.
    pub async fn send_get_blocks_batch(&self, heights: &[u64]) -> usize {
        if heights.is_empty() {
            return 0;
        }
        let now = now_ms();
        let max_h = *heights.iter().max().unwrap_or(&0);
        let (plan, cand_count, peer_count) = {
            let peers = self.active_peers.lock().await;
            if peers.is_empty() {
                return 0;
            }
            let candidates = select_block_peers(&peers, max_h, now);
            let mut plan = Vec::with_capacity(heights.len());
            for (i, &height) in heights.iter().enumerate() {
                let idx = candidates[(i + (height as usize)) % candidates.len()];
                mark_peer_unacked(&peers[idx], now);
                plan.push((height, peers[idx].tx.clone()));
            }
            (plan, candidates.len(), peers.len())
        };

        let mut dispatched = 0;
        for (height, tx) in plan {
            let req = GetBlockRequest { height };
            let frame = create_framed_message(MessageType::GetBlock, &req);
            if tx.try_send(frame).is_ok() {
                dispatched += 1;
            }
        }

        debug!(
            "[TRU-P2P] Dispatched batch of {} getblock requests across {}/{} peer(s)",
            dispatched, cand_count, peer_count
        );
        dispatched
    }

    /// Broadcasts block requests to all connected peers simultaneously
    pub async fn broadcast_get_blocks(&self, heights: &[u64]) -> usize {
        if heights.is_empty() {
            return 0;
        }
        let peer_txs: Vec<tokio::sync::mpsc::Sender<Vec<u8>>> = {
            let peers = self.active_peers.lock().await;
            if peers.is_empty() {
                return 0;
            }
            peers.iter().map(|p| p.tx.clone()).collect()
        };

        let mut frames = Vec::with_capacity(heights.len());
        for &h in heights {
            let req = GetBlockRequest { height: h };
            frames.push(create_framed_message(MessageType::GetBlock, &req));
        }

        for tx in peer_txs {
            for frame in &frames {
                let _ = tx.try_send(frame.clone());
            }
        }

        heights.len()
    }

    /// Queries the latest block height across all connected peers
    pub async fn query_height_from_peers(&self) {
        let peer_txs: Vec<tokio::sync::mpsc::Sender<Vec<u8>>> = {
            let peers = self.active_peers.lock().await;
            if peers.is_empty() {
                return;
            }
            peers.iter().map(|p| p.tx.clone()).collect()
        };
        let now_sec = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let req = GetHeightRequest {
            timestamp: now_sec,
            requester_id: "truswap-le".to_string(),
        };
        let frame = create_framed_message(MessageType::GetHeight, &req);
        for tx in peer_txs {
            let _ = tx.try_send(frame.clone());
        }
    }
}
