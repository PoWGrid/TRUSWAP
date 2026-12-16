use std::collections::VecDeque;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

pub static CLEANUP_DONE: AtomicBool = AtomicBool::new(false);

#[derive(Clone)]
pub struct TuiState {
    pub start_time: Instant,
    pub ui_url: String,
    pub tru_block: u32,
    pub tru_balance_atoms: u64,
    pub tru_vault_addr: String,
    pub tru_p2p_peers: u64,
    pub base_contract: String,
    pub network_name: String,
    pub base_orders_count: usize,
    pub tru_orders_count: usize,
    pub ws_clients_count: usize,
    pub last_event: String,
    pub events: VecDeque<String>,
}

