use tokio::sync::mpsc::Sender;
use crate::api::routes::AppState;
use crate::api::handlers::{build_vault_status_json, perform_import_seed};

pub async fn handle_seed_action(
    action: &str,
    val: &serde_json::Value,
    payload_val: &serde_json::Value,
    state: &AppState,
    out_tx: &Sender<String>,
    is_auth: bool,
) -> bool {
    match action {
        "req_import_seed" => {
            let phrase = payload_val.get("phrase").and_then(|v| v.as_str()).unwrap_or("");
            let acc_name = payload_val
                .get("name")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let result = if is_auth || super::verify_ws_token(val, &state.session_token) {
                match super::parse_optional_u32_field(payload_val, "derivation_index") {
                    Ok(d_idx) => match perform_import_seed(state, phrase, d_idx, acc_name).await {
                        Ok((t, b, acc)) => serde_json::json!({
                            "success": true,
                            "tru_address": t,
                            "base_address": b,
                            "account": acc,
                        }),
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
                        "type": "seed_imported",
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
        "req_derive_preview" => {
            if !(is_auth || super::verify_ws_token(val, &state.session_token)) {
                let _ = out_tx
                    .send(
                        serde_json::json!({
                            "type": "derive_preview_result",
                            "data": {
                                "success": false,
                                "error": "Unauthorized: Invalid session token",
                            }
                        })
                        .to_string(),
                    )
                    .await;
                return true;
            }

            let mut phrase = payload_val
                .get("phrase")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let count = payload_val
                .get("count")
                .and_then(|v| v.as_u64())
                .map(|c| c.min(10) as u32);
            let offset = payload_val
                .get("offset")
                .and_then(|v| v.as_u64())
                .map(|o| o.min(999) as u32);
            let data = match crate::api::handlers::accounts::derive_preview_accounts(
                &mut phrase,
                offset,
                count,
            ) {
                Ok((resolved_offset, previews)) => serde_json::json!({
                    "success": true,
                    "offset": resolved_offset,
                    "accounts": previews,
                }),
                Err((_, err_msg)) => serde_json::json!({
                    "success": false,
                    "error": err_msg,
                    "offset": offset.unwrap_or(0),
                    "accounts": [],
                }),
            };
            let _ = out_tx
                .send(
                    serde_json::json!({
                        "type": "derive_preview_result",
                        "data": data,
                    })
                    .to_string(),
                )
                .await;
            true
        }
        _ => false,
    }
}

