use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot, Notify, RwLock};

use crate::relay::protocol::ClientMessage;

pub type PendingOrderWaiters = Arc<RwLock<HashMap<String, oneshot::Sender<Result<(), String>>>>>;

/// Handle for communicating with the background Relay WebSocket connection
#[derive(Clone)]
pub struct RelayClientHandle {
    pub(crate) outbound_tx: mpsc::Sender<ClientMessage>,
    pub(crate) pending_orders: PendingOrderWaiters,
    pub(crate) is_connected: Arc<AtomicBool>,
    pub(crate) relay_url: String,
    pub(crate) backup_notify: Arc<Notify>,
}

pub struct RelayClient;

