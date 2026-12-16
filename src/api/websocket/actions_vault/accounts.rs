use tokio::sync::mpsc::Sender;
use crate::api::routes::AppState;
use crate::api::handlers::{
    build_vault_status_json, perform_delete_account, perform_switch_account,
};

pub async fn handle_accounts_action(
    action: &str,
    val: &serde_json::Value,
    payload_val: &serde_json::Value,
    state: &AppState,
    out_tx: &Sender<String>,
    is_auth: bool,
) -> bool {
    match action {
        "req_create_account" => {
            let name = payload_val
                .get("name")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let result = if is_auth || super::verify_ws_token(val, &state.session_token) {
                let mut vault = state.vault.lock().await;
                match vault.create_account(name) {
                    Ok(acc) => serde_json::json!({ "success": true, "account": acc }),
                    Err(e) => serde_json::json!({ "success": false, "error": e }),
                }
            } else {
                serde_json::json!({ "success": false, "error": "Unauthorized: Invalid session token" })
            };
            let _ = out_tx
                .send(
                    serde_json::json!({
                        "type": "account_created",
                        "data": result,
                    })
                    .to_string(),
                )
                .await;

            if result.get("success").and_then(|s| s.as_bool()).unwrap_or(false) {
                let accounts_res = {
                    let mut vault = state.vault.lock().await;
                    vault.get_accounts()
                };
                if let Ok(accounts) = accounts_res {
                    let _ = out_tx
                        .send(
                            serde_json::json!({
                                "type": "vault_accounts",
                                "data": { "success": true, "accounts": accounts },
                            })
                            .to_string(),
                        )
                        .await;
                }
            }
            true
        }
        "req_switch_account" => {
            let result = if is_auth || super::verify_ws_token(val, &state.session_token) {
                match super::parse_u32_field(payload_val, "index") {
                    Ok(index) => match perform_switch_account(state, index).await {
                        Ok(acc) => serde_json::json!({ "success": true, "account": acc }),
                        Err(e) => serde_json::json!({ "success": false, "error": e }),
                    },
                    Err(e) => serde_json::json!({ "success": false, "error": e }),
                }
            } else {
                serde_json::json!({ "success": false, "error": "Unauthorized: Invalid session token" })
            };
            let _ = out_tx
                .send(
                    serde_json::json!({
                        "type": "account_switched",
                        "data": result,
                    })
                    .to_string(),
                )
                .await;

            if result.get("success").and_then(|s| s.as_bool()).unwrap_or(false) {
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

                let accounts_res = {
                    let mut vault = state.vault.lock().await;
                    vault.get_accounts()
                };
                if let Ok(accounts) = accounts_res {
                    let _ = out_tx
                        .send(
                            serde_json::json!({
                                "type": "vault_accounts",
                                "data": { "success": true, "accounts": accounts },
                            })
                            .to_string(),
                        )
                        .await;
                }
            }
            true
        }
        "req_rename_account" => {
            let new_name = payload_val
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let result = if is_auth || super::verify_ws_token(val, &state.session_token) {
                match super::parse_u32_field(payload_val, "index") {
                    Ok(index) => {
                        let mut vault = state.vault.lock().await;
                        match vault.rename_account(index, new_name) {
                            Ok(acc) => serde_json::json!({ "success": true, "account": acc }),
                            Err(e) => serde_json::json!({ "success": false, "error": e }),
                        }
                    }
                    Err(e) => serde_json::json!({ "success": false, "error": e }),
                }
            } else {
                serde_json::json!({ "success": false, "error": "Unauthorized: Invalid session token" })
            };
            let _ = out_tx
                .send(
                    serde_json::json!({
                        "type": "account_renamed",
                        "data": result,
                    })
                    .to_string(),
                )
                .await;

            if result.get("success").and_then(|s| s.as_bool()).unwrap_or(false) {
                let accounts_res = {
                    let mut vault = state.vault.lock().await;
                    vault.get_accounts()
                };
                if let Ok(accounts) = accounts_res {
                    let _ = out_tx
                        .send(
                            serde_json::json!({
                                "type": "vault_accounts",
                                "data": { "success": true, "accounts": accounts },
                            })
                            .to_string(),
                        )
                        .await;
                }
            }
            true
        }
        "req_delete_account" => {
            let result = if is_auth || super::verify_ws_token(val, &state.session_token) {
                match super::parse_u32_field(payload_val, "index") {
                    Ok(index) => match perform_delete_account(state, index).await {
                        Ok(acc) => serde_json::json!({ "success": true, "active_account": acc, "deleted_index": index }),
                        Err(e) => serde_json::json!({ "success": false, "error": e }),
                    },
                    Err(e) => serde_json::json!({ "success": false, "error": e }),
                }
            } else {
                serde_json::json!({ "success": false, "error": "Unauthorized: Invalid session token" })
            };
            let _ = out_tx
                .send(
                    serde_json::json!({
                        "type": "account_deleted",
                        "data": result,
                    })
                    .to_string(),
                )
                .await;

            if result.get("success").and_then(|s| s.as_bool()).unwrap_or(false) {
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

                let accounts_res = {
                    let mut vault = state.vault.lock().await;
                    vault.get_accounts()
                };
                if let Ok(accounts) = accounts_res {
                    let _ = out_tx
                        .send(
                            serde_json::json!({
                                "type": "vault_accounts",
                                "data": { "success": true, "accounts": accounts },
                            })
                            .to_string(),
                        )
                        .await;
                }
            }
            true
        }
        _ => false,
    }
}
