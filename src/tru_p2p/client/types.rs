use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use tokio::sync::{broadcast, mpsc, Mutex};

use crate::tru_p2p::wire::{BlockProto, TxProto};

/// Connected peer outbound channel paired with tip-height and block-response tracking.
#[derive(Clone)]
pub(crate) struct ActivePeer {
    pub tx: mpsc::Sender<Vec<u8>>,
    pub best_height: Arc<AtomicU64>,
    pub unacked_since_ms: Arc<AtomicU64>,
}

impl ActivePeer {
    pub fn new(
        tx: mpsc::Sender<Vec<u8>>,
        best_height: Arc<AtomicU64>,
        unacked_since_ms: Arc<AtomicU64>,
    ) -> Self {
        Self {
            tx,
            best_height,
            unacked_since_ms,
        }
    }

    #[allow(dead_code)]
    pub async fn send(&self, data: Vec<u8>) -> Result<(), mpsc::error::SendError<Vec<u8>>> {
        self.tx.send(data).await
    }

    pub fn same_channel(&self, other: &mpsc::Sender<Vec<u8>>) -> bool {
        self.tx.same_channel(other)
    }
}

pub struct TruP2PNode {
    pub seeds: Vec<String>,
    pub(crate) known_peers: Arc<Mutex<HashSet<String>>>,
    pub(crate) active_endpoints: Arc<Mutex<HashSet<String>>>,
    pub(crate) active_peers: Arc<Mutex<Vec<ActivePeer>>>,
    pub(crate) current_height: Arc<AtomicU64>,
    pub peer_count: Arc<AtomicU64>,
    pub running: Arc<AtomicBool>,
    pub wake_supervisor: Arc<tokio::sync::Notify>,
    pub tip_notify: Arc<tokio::sync::Notify>,
    pub data_dir: Option<std::path::PathBuf>,
    pub(crate) tx_broadcast_tx: broadcast::Sender<TxProto>,
    pub(crate) block_broadcast_tx: broadcast::Sender<BlockProto>,
}

impl TruP2PNode {
    pub fn new(seeds: Vec<String>) -> Self {
        Self::new_with_data_dir(seeds, None)
    }

    pub fn new_with_data_dir(seeds: Vec<String>, data_dir: Option<std::path::PathBuf>) -> Self {
        let (tx_broadcast_tx, _) = broadcast::channel(256);
        let (block_broadcast_tx, _) = broadcast::channel(4096);

        let initial_seeds = if seeds.is_empty() {
            vec![
                "137.184.68.43:21833".to_string(),
                "193.181.216.10:21833".to_string(),
            ]
        } else {
            seeds
        };

        let mut known = HashSet::new();
        for s in &initial_seeds {
            known.insert(s.clone());
        }

        // Load previously persisted peers from compressed peers.dat
        if let Some(ref dir) = data_dir {
            let cached_peers = crate::tru_p2p::peer_cache::load_cached_peers(dir);
            for p in cached_peers {
                known.insert(p);
            }
        }

        Self {
            seeds: initial_seeds,
            known_peers: Arc::new(Mutex::new(known)),
            active_endpoints: Arc::new(Mutex::new(HashSet::new())),
            active_peers: Arc::new(Mutex::new(Vec::new())),
            current_height: Arc::new(AtomicU64::new(0)),
            peer_count: Arc::new(AtomicU64::new(0)),
            running: Arc::new(AtomicBool::new(false)),
            wake_supervisor: Arc::new(tokio::sync::Notify::new()),
            tip_notify: Arc::new(tokio::sync::Notify::new()),
            data_dir,
            tx_broadcast_tx,
            block_broadcast_tx,
        }
    }

    pub fn current_height(&self) -> u64 {
        self.current_height.load(Ordering::Relaxed)
    }

    pub fn peer_count(&self) -> u64 {
        self.peer_count.load(Ordering::Relaxed)
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Relaxed)
    }

    pub fn subscribe_txs(&self) -> broadcast::Receiver<TxProto> {
        self.tx_broadcast_tx.subscribe()
    }

    pub fn subscribe_blocks(&self) -> broadcast::Receiver<BlockProto> {
        self.block_broadcast_tx.subscribe()
    }

    pub fn stop(&self) {
        self.running.store(false, Ordering::SeqCst);
    }
}

/// SEC-55: Validates gossiped peer addresses to prevent SSRF and local port probing.
/// Strictly rejects loopback, unspecified, multicast, link-local (cloud metadata), and zero-port destinations.
pub fn is_valid_gossip_peer(addr: &str) -> bool {
    let sock: std::net::SocketAddr = match addr.trim().parse() {
        Ok(s) => s,
        Err(_) => return false,
    };
    if sock.port() == 0 {
        return false;
    }
    let is_valid_v4 = |v4: std::net::Ipv4Addr| -> bool {
        if v4.is_loopback()
            || v4.is_unspecified()
            || v4.is_multicast()
            || v4.is_private()
            || v4.is_link_local()
            || v4.is_broadcast()
            || v4.octets()[0] == 0
        {
            return false;
        }
        true
    };
    match sock.ip() {
        std::net::IpAddr::V4(v4) => is_valid_v4(v4),
        std::net::IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_valid_v4(v4);
            }
            if v6.is_loopback() || v6.is_unspecified() || v6.is_multicast() {
                return false;
            }
            let segments = v6.segments();
            if (segments[0] & 0xffc0) == 0xfe80 || (segments[0] & 0xfe00) == 0xfc00 {
                return false;
            }
            true
        }
    }
}

