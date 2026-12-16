use tokio::sync::mpsc::Sender;
use crate::api::routes::AppState;
use crate::api::handlers::{build_vault_status_json, execute_vault_withdraw};

pub async fn handle_withdraw_action(
    action: &str,
    req_id: &str,
    payload_val: &serde_json::Value,
    state: &AppState,
    out_tx: &Sender<String>,
) -> bool {
    if action != "req_withdraw" && action != "withdraw_tru" {
        return false;
    }

    let target = payload_val
        .get("destination")
        .or_else(|| payload_val.get("target_address"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let amount = if let Some(tru) = payload_val.get("amount_tru").and_then(|v| v.as_f64()) {
        tru
    } else if let Some(atoms) = payload_val.get("amount_atoms").and_then(|v| v.as_u64()) {
        crate::core::units::atoms_to_tru(atoms)
    } else {
        0.0
    };

    let (success, txid, err_msg) = match super::parse_optional_u32_field(payload_val, "account_index") {
        Ok(acc_idx) => match execute_vault_withdraw(state, target, amount, acc_idx).await {
            Ok(t) => (true, t, String::new()),
            Err(e) => (false, String::new(), e),
        },
        Err(e) => (false, String::new(), e),
    };

    let _ = out_tx
        .send(
            serde_json::json!({
                "type": "action_result",
                "data": {
                    "action": action,
                    "req_id": req_id,
                    "success": success,
                    "txid": txid,
                    "error": if err_msg.is_empty() { None } else { Some(&err_msg) },
                }
            })
            .to_string(),
        )
        .await;

    let _ = out_tx
        .send(
            serde_json::json!({
                "type": "withdraw_result",
                "data": {
                    "req_id": req_id,
                    "success": success,
                    "txid": txid,
                    "error": if err_msg.is_empty() { None } else { Some(err_msg) },
                }
            })
            .to_string(),
        )
        .await;

    // Immediate push of updated vault status & mempool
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

