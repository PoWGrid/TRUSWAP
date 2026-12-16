use std::collections::VecDeque;
use std::io::{stdout, IsTerminal, Write};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::Mutex;

pub mod render;
pub mod types;

pub use render::render_tui;
pub use types::{TuiState, CLEANUP_DONE};

pub struct TuiManager {
    is_tty: bool,
    state: Arc<Mutex<TuiState>>,
    ui_events: Arc<tokio::sync::RwLock<Option<tokio::sync::broadcast::Sender<serde_json::Value>>>>,
}

fn sanitize_tui_text(raw: &str) -> String {
    raw.chars()
        .map(|c| {
            let is_bidi = matches!(
                c,
                '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
            );
            if c.is_control() || is_bidi {
                ' '
            } else {
                c
            }
        })
        .collect()
}

impl TuiManager {
    pub fn new(
        ui_url: String,
        base_contract: String,
        tru_vault_addr: String,
        network_name: String,
    ) -> Self {
        let is_tty = stdout().is_terminal();
        if is_tty {
            // Enter alternate screen buffer, disable wrap, clear screen, cursor home, hide cursor
            print!("\x1b[?1049h\x1b[?7l\x1b[2J\x1b[H\x1b[?25l");
            stdout().flush().ok();
        }

        let state = Arc::new(Mutex::new(TuiState {
            start_time: Instant::now(),
            ui_url: sanitize_tui_text(&ui_url),
            tru_block: 0,
            tru_balance_atoms: 0,
            tru_vault_addr: sanitize_tui_text(&tru_vault_addr),
            tru_p2p_peers: 0,
            base_contract: sanitize_tui_text(&base_contract),
            network_name: sanitize_tui_text(&network_name),
            base_orders_count: 0,
            tru_orders_count: 0,
            ws_clients_count: 0,
            last_event: "Initializing TRUSWAP runner...".to_string(),
            events: VecDeque::with_capacity(200),
        }));

        Self {
            is_tty,
            state,
            ui_events: Arc::new(tokio::sync::RwLock::new(None)),
        }
    }

    pub async fn set_ui_events(&self, tx: tokio::sync::broadcast::Sender<serde_json::Value>) {
        let mut w = self.ui_events.write().await;
        *w = Some(tx);
    }

    pub async fn get_events(&self) -> Vec<String> {
        let st = self.state.lock().await;
        st.events.iter().cloned().collect()
    }

    pub async fn log(&self, msg: String) {
        let safe_msg = sanitize_tui_text(&msg);
        let time_str = chrono::Local::now().format("%H:%M:%S").to_string();
        let entry = format!("[{}] {}", time_str, safe_msg);
        {
            let mut st = self.state.lock().await;
            st.last_event = safe_msg.clone();
            if st.events.len() >= 200 {
                st.events.pop_front();
            }
            st.events.push_back(entry.clone());
        }
        if let Some(ref tx) = *self.ui_events.read().await {
            let _ = tx.send(serde_json::json!({
                "type": "automation_log",
                "data": {
                    "entry": entry,
                    "msg": safe_msg,
                    "time": time_str
                }
            }));
        }
    }

    pub async fn update_tru_state(
        &self,
        block: u32,
        balance_atoms: u64,
        vault_addr: String,
        p2p_peers: u64,
    ) {
        let mut st = self.state.lock().await;
        st.tru_block = block;
        st.tru_balance_atoms = balance_atoms;
        st.tru_p2p_peers = p2p_peers;
        if !vault_addr.is_empty() {
            st.tru_vault_addr = sanitize_tui_text(&vault_addr);
        }
    }

    pub async fn update_orders_count(&self, base_count: usize, tru_count: usize) {
        let mut st = self.state.lock().await;
        st.base_orders_count = base_count;
        st.tru_orders_count = tru_count;
    }

    pub async fn set_ws_clients(&self, count: usize) {
        let mut st = self.state.lock().await;
        st.ws_clients_count = count;
    }

    pub async fn inc_ws_clients(&self) -> usize {
        let mut st = self.state.lock().await;
        st.ws_clients_count = st.ws_clients_count.saturating_add(1);
        st.ws_clients_count
    }

    pub async fn dec_ws_clients(&self) -> usize {
        let mut st = self.state.lock().await;
        st.ws_clients_count = st.ws_clients_count.saturating_sub(1);
        st.ws_clients_count
    }

    pub async fn render(&self) {
        if !self.is_tty || CLEANUP_DONE.load(Ordering::SeqCst) {
            return;
        }
        // Snapshot state before printing to stdout so async mutex is not held across blocking I/O.
        let snapshot = self.state.lock().await.clone();
        if CLEANUP_DONE.load(Ordering::SeqCst) {
            return;
        }
        render_tui(&snapshot);
    }

    pub fn restore_terminal() {
        if !stdout().is_terminal() {
            return;
        }
        if !CLEANUP_DONE.swap(true, Ordering::SeqCst) {
            println!("\x1b[?7h\x1b[?25h\x1b[?1049l");
            stdout().flush().ok();
        }
    }
}

impl Drop for TuiManager {
    fn drop(&mut self) {
        if self.is_tty {
            Self::restore_terminal();
        }
    }
}
