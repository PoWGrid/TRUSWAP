use tokio::sync::mpsc::Sender;
use crate::api::routes::AppState;
use crate::api::handlers::{build_swaps_ledger_json, build_vault_status_json};

pub async fn handle_query_action(
    action: &str,
    val: &serde_json::Value,
    state: &AppState,
    out_tx: &Sender<String>,
    is_auth: bool,
) -> bool {
    match action {
        "req_vault_status" => {
            let status = build_vault_status_json(state).await;
            let _ = out_tx
                .send(
                    serde_json::json!({
                        "type": "vault",
                        "data": status,
                    })
                    .to_string(),
                )
                .await;
            true
        }
        "req_mempool" => {
            let txs = state.block_scanner.get_mempool().await;
            let _ = out_tx
                .send(
                    serde_json::json!({
                        "type": "mempool",
                        "data": txs,
                    })
                    .to_string(),
                )
                .await;
            true
        }
        "req_swaps_ledger" => {
            let ledger = build_swaps_ledger_json(state).await;
            let _ = out_tx
                .send(
                    serde_json::json!({
                        "type": "swaps_ledger",
                        "data": ledger,
                    })
                    .to_string(),
                )
                .await;
            true
        }
        "req_automation_logs" => {
            let logs = state.tui.get_events().await;
            let _ = out_tx
                .send(
                    serde_json::json!({
                        "type": "automation_logs",
                        "data": logs,
                    })
                    .to_string(),
                )
                .await;
            true
        }
        "req_orderbook" => {
            let orders = state.orderbook.get_active_orders().await;
            let _ = out_tx
                .send(
                    serde_json::json!({
                        "type": "orderbook_snapshot",
                        "data": orders,
                    })
                    .to_string(),
                )
                .await;
            true
        }
        "req_vault_export" => {
            let export_result = if is_auth || super::verify_ws_token(val, &state.session_token) {
                crate::android::set_secure_flag(true);
                let mut vault = state.vault.lock().await;
                match vault.export_wallet() {
                    Ok(exp) => serde_json::json!({
                        "success": true,
                        "address": exp.address,
                        "pub_key_hex": exp.pub_key_hex,
                        "priv_key_hex": exp.priv_key_hex,
                        "priv_key_wif": exp.priv_key_wif,
                        "mnemonic": exp.mnemonic,
                        "base_address": exp.base_address,
                        "base_priv_key_hex": exp.base_priv_key_hex,
                        "base_mnemonic": exp.base_mnemonic,
                        "solana_address": exp.solana_address,
                        "solana_priv_key_base58": exp.solana_priv_key_base58,
                        "active_account_index": exp.active_account_index,
                        "accounts": exp.accounts,
                    }),
                    Err(e) => serde_json::json!({
                        "success": false,
                        "error": e,
                    }),
                }
            } else {
                serde_json::json!({
                    "success": false,
                    "error": "Unauthorized: Invalid session token",
                })
            };
            let _ = out_tx
                .send(
                    serde_json::json!({
                        "type": "vault_export",
                        "data": export_result,
                    })
                    .to_string(),
                )
                .await;
            true
        }
        "req_vault_accounts" => {
            let mut vault = state.vault.lock().await;
            let result = match vault.get_accounts() {
                Ok(accs) => serde_json::json!({ "success": true, "accounts": accs }),
                Err(e) => serde_json::json!({ "success": false, "error": e }),
            };
            let _ = out_tx
                .send(
                    serde_json::json!({
                        "type": "vault_accounts",
                        "data": result,
                    })
                    .to_string(),
                )
                .await;
            true
        }
        _ => false,
    }
}

