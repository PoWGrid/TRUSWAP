use std::sync::atomic::Ordering;
use std::sync::Arc;
use tracing::{debug, info};

use super::types::TruP2PNode;

impl TruP2PNode {
    /// Start the TRU P2P supervisor loop managing background peer connections.
    pub fn start(self: Arc<Self>) -> tokio::task::JoinHandle<()> {
        self.running.store(true, Ordering::SeqCst);
        let node = self.clone();

        tokio::spawn(async move {
            info!("[TRU-P2P] Starting TRU P2P client supervisor...");

            #[cfg(target_os = "android")]
            const TARGET_ACTIVE_PEERS: usize = 4;
            #[cfg(not(target_os = "android"))]
            const TARGET_ACTIVE_PEERS: usize = 8;

            while node.running.load(Ordering::Relaxed) {
                let to_connect = {
                    let known = node.known_peers.lock().await;
                    let active = node.active_endpoints.lock().await;
                    if active.len() < TARGET_ACTIVE_PEERS {
                        let mut candidates = Vec::new();
                        // 1. Always prioritize configured hardcoded seeds first!
                        for s in &node.seeds {
                            if !active.contains(s) && !candidates.contains(s) {
                                candidates.push(s.clone());
                            }
                        }
                        // 2. Then fill with other known gossiped peers
                        for p in known.iter() {
                            if candidates.len() >= TARGET_ACTIVE_PEERS {
                                break;
                            }
                            if !active.contains(p)
                                && !candidates.contains(p)
                                && super::types::is_valid_gossip_peer(p)
                            {
                                candidates.push(p.clone());
                            }
                        }
                        candidates
                    } else {
                        Vec::new()
                    }
                };

                for target in to_connect {
                    let mut active = node.active_endpoints.lock().await;
                    if active.len() >= TARGET_ACTIVE_PEERS {
                        break;
                    }
                    if active.insert(target.clone()) {
                        let node_clone = node.clone();
                        let ep = target.clone();
                        tokio::spawn(async move {
                            if let Err(e) = node_clone.run_peer_session(ep.clone()).await {
                                debug!("[TRU-P2P] Peer {} session ended: {}", ep, e);
                                // Evict failed gossiped peers so they don't block reconnects to seeds
                                if !node_clone.seeds.contains(&ep) {
                                    let mut k = node_clone.known_peers.lock().await;
                                    k.remove(&ep);
                                }
                            }
                            let mut act = node_clone.active_endpoints.lock().await;
                            act.remove(&ep);
                        });
                    }
                }

                tokio::select! {
                    _ = tokio::time::sleep(tokio::time::Duration::from_secs(10)) => {}
                    _ = node.wake_supervisor.notified() => {}
                }
            }

            info!("[TRU-P2P] P2P client stopped.");
        })
    }
}

