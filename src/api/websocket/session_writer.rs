use axum::extract::ws::{Message, WebSocket};
use futures_util::stream::SplitSink;
use futures_util::SinkExt;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::sync::broadcast::Receiver as BroadcastReceiver;
use tokio::sync::mpsc::Receiver as MpscReceiver;

use crate::api::codec::RawVaultStatus;
use crate::api::handlers::{
    build_swaps_ledger_json, build_vault_status_json, fetch_raw_vault_status,
};
use crate::api::routes::AppState;
use crate::chains::evm::BaseSwapOrder;
use crate::tru_p2p::scanner::types::MempoolEntry;

pub struct WriterInitialState {
    pub block_height: u32,
    pub verified: u32,
    pub target: u32,
    pub p2p_peers: u64,
    pub raw_vault: RawVaultStatus,
    pub mempool_txs: Vec<MempoolEntry>,
}

pub async fn run_writer_loop(
    mut sender: SplitSink<WebSocket, Message>,
    mut out_rx: MpscReceiver<String>,
    mut rx_ui: BroadcastReceiver<serde_json::Value>,
    mut rx_tx_events: BroadcastReceiver<BaseSwapOrder>,
    state_writer: AppState,
    auth_flag_writer: Arc<AtomicBool>,
    init_state: WriterInitialState,
) {
    let mut last_block_height = init_state.block_height;
    let mut last_verified = init_state.verified as u64;
    let mut last_scanned = init_state.verified as u64;
    let mut last_target = init_state.target as u64;
    let mut last_p2p_peers = init_state.p2p_peers;

    let initial_utxos_fingerprint: u64 = init_state.raw_vault.utxos.iter().fold(0u64, |acc: u64, u| {
        acc.wrapping_add(u.amount_atoms)
            .wrapping_add(u.height)
            .wrapping_add(u.vout as u64)
    });
    let mut initial_mempool_hasher = DefaultHasher::new();
    for tx in &init_state.mempool_txs {
        tx.txid.to_lowercase().hash(&mut initial_mempool_hasher);
    }
    let initial_mempool_fingerprint = initial_mempool_hasher.finish();

    let mut last_confirmed_atoms = init_state.raw_vault.confirmed_atoms;
    let mut last_unconfirmed_atoms = init_state.raw_vault.unconfirmed_atoms;
    let mut last_mempool_count = init_state.raw_vault.mempool_count;
    let mut last_utxos_count = init_state.raw_vault.utxos.len();
    let mut last_utxos_fingerprint = initial_utxos_fingerprint;
    let mut last_mempool_len = init_state.mempool_txs.len();
    let mut last_mempool_fingerprint = initial_mempool_fingerprint;
    let mut last_base_usdc: f64 = 0.0;
    let mut last_base_eth: f64 = 0.0;
    let mut last_sol_balance: f64 = 0.0;
    let mut last_sol_usdc: f64 = 0.0;
    let mut tick_counter: u64 = 0;
    let mut heartbeat_secs: u32 = 0;

    let mut ticker = tokio::time::interval(tokio::time::Duration::from_millis(250));
    loop {
        tokio::select! {
            Some(text) = out_rx.recv() => {
                if sender.send(Message::Text(text)).await.is_err() {
                    break;
                }
            }
            Ok(ui_evt) = rx_ui.recv() => {
                if !auth_flag_writer.load(Ordering::Relaxed) {
                    continue;
                }
                if sender.send(Message::Text(ui_evt.to_string())).await.is_err() {
                    break;
                }
            }
            Ok(order) = rx_tx_events.recv() => {
                if !auth_flag_writer.load(Ordering::Relaxed) {
                    continue;
                }
                let hash_hex = hex::encode(order.hash160);
                let is_counterparty_fund = {
                    let orders = state_writer.orderbook.get_active_orders().await;
                    orders.iter().any(|o| o.hash160_hex == hash_hex && o.side == crate::swap::orderbook::OrderSide::SellTruForBaseUsdc)
                };

                let progress_frame = if is_counterparty_fund {
                    serde_json::json!({
                        "type": "swap_progress",
                        "data": {
                            "step": 3,
                            "status": 0,
                            "swap_id": order.swap_id,
                            "hash160": hash_hex,
                        }
                    })
                } else {
                    serde_json::json!({
                        "type": "swap_progress",
                        "data": {
                            "step": 2,
                            "status": 0,
                            "swap_id": order.swap_id,
                            "hash160": hash_hex,
                        }
                    })
                };
                if sender.send(Message::Text(progress_frame.to_string())).await.is_err() {
                    break;
                }
            }
            _ = ticker.tick() => {
                let is_authed = auth_flag_writer.load(Ordering::Relaxed);
                let vf = state_writer.block_scanner.verified_height();
                let sc = state_writer.block_scanner.scanned_height();
                let tg = state_writer.block_scanner.target_height();
                let p2p_tip = state_writer.tru_client.p2p_node.current_height();
                let tg_effective = tg.max(p2p_tip);
                if tg_effective > tg {
                    state_writer.block_scanner.update_target_height(tg_effective);
                }
                let block_height = (vf as u32).max(tg_effective as u32);
                let block_height = if block_height > 0 {
                    block_height
                } else {
                    state_writer.tru_client.get_block_count().await
                };
                let p2p_peers = state_writer.tru_client.p2p_node.peer_count();

                tick_counter = tick_counter.wrapping_add(1);
                heartbeat_secs = heartbeat_secs.saturating_add(1);

                let (raw_v_opt, utxos_fingerprint, cur_base_eth, cur_base_usdc, cur_sol, cur_sol_usdc, vault_changed) = if is_authed {
                    let raw_v = fetch_raw_vault_status(&state_writer).await;
                    let utxos_fp: u64 = raw_v.utxos.iter().fold(0u64, |acc, u| {
                        acc.wrapping_add(u.amount_atoms)
                            .wrapping_add(u.height)
                            .wrapping_add(u.vout as u64)
                    });
                    let (b_eth, b_usdc) = if let Some(signer) = state_writer.swap_engine.evm_signer.read().await.as_ref() {
                        let eth = signer.cached_eth.read().await.unwrap_or(0.0);
                        let usdc = signer.cached_usdc.read().await.unwrap_or(0.0);
                        (eth, usdc)
                    } else {
                        (0.0, 0.0)
                    };
                    let (s_bal, s_usdc) = {
                        let mut vault = state_writer.vault.lock().await;
                        let addr = vault.get_solana_address().unwrap_or_default();
                        drop(vault);
                        if !addr.is_empty() {
                            let s = state_writer.solana_watcher.get_cached_sol_balance(&addr).await.unwrap_or(0.0);
                            let u = state_writer.solana_watcher.get_cached_spl_token_balance(&addr, &state_writer.config.solana_usdc_mint).await.unwrap_or(0.0);
                            (s, u)
                        } else {
                            (0.0, 0.0)
                        }
                    };
                    let multi_changed = (b_usdc - last_base_usdc).abs() > 0.000001
                        || (b_eth - last_base_eth).abs() > 0.0000001
                        || (s_bal - last_sol_balance).abs() > 0.0000001
                        || (s_usdc - last_sol_usdc).abs() > 0.000001;
                    let v_changed = raw_v.confirmed_atoms != last_confirmed_atoms
                        || raw_v.unconfirmed_atoms != last_unconfirmed_atoms
                        || raw_v.mempool_count != last_mempool_count
                        || raw_v.utxos.len() != last_utxos_count
                        || utxos_fp != last_utxos_fingerprint
                        || multi_changed;
                    (Some(raw_v), utxos_fp, b_eth, b_usdc, s_bal, s_usdc, v_changed)
                } else {
                    (None, 0, 0.0, 0.0, 0.0, 0.0, false)
                };

                let init_changed = block_height != last_block_height
                    || vf != last_verified
                    || sc != last_scanned
                    || tg_effective != last_target
                    || p2p_peers != last_p2p_peers
                    || raw_v_opt.as_ref().map(|r| r.confirmed_atoms != last_confirmed_atoms).unwrap_or(false);

                // Send telemetry JSON immediately when chain state changed, or once every 20 ticks (~5s) as keepalive
                if init_changed || heartbeat_secs >= 20 {
                    let init_data = if let Some(ref raw_v) = raw_v_opt {
                        serde_json::json!({
                            "type": "init",
                            "data": {
                                "block_height": block_height,
                                "confirmed_atoms": raw_v.confirmed_atoms,
                                "unconfirmed_atoms": raw_v.unconfirmed_atoms,
                                "vault_address": raw_v.address,
                                "p2p_peers": p2p_peers,
                                "verified_height": vf,
                                "target_height": tg_effective,
                            }
                        })
                    } else {
                        serde_json::json!({
                            "type": "init",
                            "data": {
                                "block_height": block_height,
                                "p2p_peers": p2p_peers,
                                "verified_height": vf,
                                "target_height": tg_effective,
                            }
                        })
                    };
                    if sender.send(Message::Text(init_data.to_string())).await.is_err() {
                        break;
                    }

                    last_block_height = block_height;
                    last_verified = vf;
                    last_scanned = sc;
                    last_target = tg_effective;
                    last_p2p_peers = p2p_peers;
                    heartbeat_secs = 0;
                }

                // Push live swaps ledger reactively on block/scan update or every 8 ticks (~2s)
                if is_authed && (init_changed || tick_counter.is_multiple_of(8)) {
                    let ledger_val = build_swaps_ledger_json(&state_writer).await;
                    let sw_frame = serde_json::json!({
                        "type": "swaps_ledger",
                        "data": ledger_val,
                    });
                    let _ = sender.send(Message::Text(sw_frame.to_string())).await;
                }

                // Send vault status JSON on balance change (TRU, Base, Solana) or periodically every 8 ticks (~2s)
                if let Some(ref raw_v) = raw_v_opt {
                    if vault_changed || tick_counter.is_multiple_of(8) {
                        let v_json = build_vault_status_json(&state_writer).await;
                        let v_msg = serde_json::json!({
                            "type": "vault",
                            "data": v_json,
                        });
                        if sender.send(Message::Text(v_msg.to_string())).await.is_err() {
                            break;
                        }
                        last_confirmed_atoms = raw_v.confirmed_atoms;
                        last_unconfirmed_atoms = raw_v.unconfirmed_atoms;
                        last_mempool_count = raw_v.mempool_count;
                        last_utxos_count = raw_v.utxos.len();
                        last_utxos_fingerprint = utxos_fingerprint;
                        last_base_usdc = cur_base_usdc;
                        last_base_eth = cur_base_eth;
                        last_sol_balance = cur_sol;
                        last_sol_usdc = cur_sol_usdc;
                    }
                }

                // Send live mempool transactions JSON immediately when mempool contents change (authenticated only)
                if is_authed {
                    let mempool_txs = state_writer.block_scanner.get_mempool().await;
                    let mut mempool_hasher = DefaultHasher::new();
                    for tx in &mempool_txs {
                        tx.txid.to_lowercase().hash(&mut mempool_hasher);
                    }
                    let mempool_fingerprint = mempool_hasher.finish();
                    let mempool_changed = mempool_txs.len() != last_mempool_len || mempool_fingerprint != last_mempool_fingerprint;
                    if mempool_changed {
                        let m_msg = serde_json::json!({
                            "type": "mempool",
                            "data": mempool_txs,
                        });
                        if sender.send(Message::Text(m_msg.to_string())).await.is_err() {
                            break;
                        }
                        last_mempool_len = mempool_txs.len();
                        last_mempool_fingerprint = mempool_fingerprint;
                    }
                }
            }
        }
    }
}
