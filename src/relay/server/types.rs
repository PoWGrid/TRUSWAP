use std::sync::Arc;
use serde::Deserialize;

use crate::relay::base_watcher::BaseWatcher;
use crate::relay::protection::ConnectionGuard;
use crate::relay::solana_watcher::SolanaWatcher;
use crate::relay::state::HotOrderbookState;
use crate::relay::utxo_guard::UtxoGuard;
use crate::tru_p2p::BlockScanner;

#[derive(Clone)]
pub struct RelayServerContext {
    pub orderbook: Arc<HotOrderbookState>,
    pub guard: Arc<ConnectionGuard>,
    pub utxo_guard: Arc<UtxoGuard>,
    pub base_watcher: Arc<BaseWatcher>,
    pub solana_watcher: Arc<SolanaWatcher>,
    pub mode_str: String,
    pub block_scanner: Arc<BlockScanner>,
}

impl RelayServerContext {
    pub fn relay_domain(&self) -> String {
        crate::relay::crypto::format_relay_domain(
            self.base_watcher.is_testnet,
            &self.base_watcher.htlc_contract,
            &self.solana_watcher.program_id,
        )
    }
}

#[derive(Deserialize)]
pub struct ExplorerSearchQuery {
    pub q: Option<String>,
}

#[derive(Deserialize)]
pub struct BlocksQuery {
    pub limit: Option<usize>,
}

#[derive(Deserialize)]
pub struct ChainBlocksBatchQuery {
    pub from: Option<u64>,
    pub limit: Option<usize>,
    pub format: Option<String>,
}

/// Result alias boxing `RelayBroadcastEvent` errors to avoid large-err stack copies.
pub type RelayResult<T> = Result<T, Box<crate::relay::protocol::RelayBroadcastEvent>>;

pub(crate) fn boxed_relay_err(
    code: &str,
    message: impl Into<String>,
) -> Box<crate::relay::protocol::RelayBroadcastEvent> {
    Box::new(crate::relay::protocol::RelayBroadcastEvent::Error {
        code: code.to_string(),
        message: message.into(),
    })
}

