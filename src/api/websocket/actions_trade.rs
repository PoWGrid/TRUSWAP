use tokio::sync::mpsc::Sender;
use tracing::info;
use crate::api::routes::AppState;
use crate::api::handlers::{
    build_swaps_ledger_json, build_vault_status_json, execute_base_gas_estimate,
    execute_cancel_order, execute_create_order, execute_take_order, execute_vault_withdraw_base,
    execute_vault_withdraw_pending_base, execute_vault_withdraw_pending_solana,
    execute_vault_withdraw_solana,
};

async fn send_res(
    out_tx: &Sender<String>,
    action: &str,
    req_id: &str,
    success: bool,
    data: Option<serde_json::Value>,
    error: Option<String>,
) {
    let _ = out_tx.send(serde_json::json!({
        "type": "action_result",
        "data": {
            "action": action,
            "req_id": req_id,
            "success": success,
            "data": data,
            "error": error,
        }
    }).to_string()).await;
}

async fn sync_vault_and_ledger(out_tx: &Sender<String>, state: &AppState) {
    let _ = out_tx.send(serde_json::json!({
        "type": "vault",
        "data": build_vault_status_json(state).await,
    }).to_string()).await;
    let _ = out_tx.send(serde_json::json!({
        "type": "swaps_ledger",
        "data": build_swaps_ledger_json(state).await,
    }).to_string()).await;
}

pub async fn handle_trade_action(
    action: &str,
    req_id: &str,
    payload_val: serde_json::Value,
    state: &AppState,
    out_tx: &Sender<String>,
) -> bool {
    match action {
        "create_order" => {
            let req_res = serde_json::from_value::<crate::api::routes::CreateOrderRequest>(payload_val);
            let (success, res_data, err_msg) = match req_res {
                Ok(req) => match execute_create_order(state, req).await {
                    Ok(data) => (true, Some(data), None),
                    Err(e) => (false, None, Some(e)),
                },
                Err(e) => (false, None, Some(format!("Invalid create_order payload: {}", e))),
            };
            send_res(out_tx, "create_order", req_id, success, res_data, err_msg).await;
            if success {
                let _ = out_tx.send(serde_json::json!({
                    "type": "orderbook_snapshot",
                    "data": state.orderbook.get_active_orders().await,
                }).to_string()).await;
                sync_vault_and_ledger(out_tx, state).await;
            }
            true
        }
        "take_order" => {
            let req_res = serde_json::from_value::<crate::api::handlers::TakeOrderRequest>(payload_val);
            let (success, res_data, err_msg) = match req_res {
                Ok(req) => match execute_take_order(state, req).await {
                    Ok(data) => (true, Some(data), None),
                    Err(e) => (false, None, Some(e)),
                },
                Err(e) => (false, None, Some(format!("Invalid take_order payload: {}", e))),
            };
            send_res(out_tx, "take_order", req_id, success, res_data, err_msg).await;
            if success {
                let _ = out_tx.send(serde_json::json!({
                    "type": "orderbook_snapshot",
                    "data": state.orderbook.get_active_orders().await,
                }).to_string()).await;
                sync_vault_and_ledger(out_tx, state).await;
            }
            true
        }
        "cancel_order" => {
            let id_val = payload_val.get("id")
                .or_else(|| payload_val.get("order_id"))
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            let hash_val = payload_val.get("hash160")
                .and_then(|v| v.as_str())
                .unwrap_or_default();

            let (success, res_data, err_msg) = match execute_cancel_order(state, id_val, hash_val).await {
                Ok(data) => (true, Some(data), None),
                Err(e) => (false, None, Some(e)),
            };
            send_res(out_tx, "cancel_order", req_id, success, res_data, err_msg).await;
            if success {
                let _ = out_tx.send(serde_json::json!({
                    "type": "orderbook_snapshot",
                    "data": state.orderbook.get_active_orders().await,
                }).to_string()).await;
                sync_vault_and_ledger(out_tx, state).await;
            }
            true
        }
        "lock_base_htlc"
        | "lock_solana_htlc"
        | "claim_base_htlc"
        | "claim_solana_htlc"
        | "claim_vault_htlc" => {
            send_res(
                out_tx,
                action,
                req_id,
                false,
                None,
                Some(
                    "MANUAL_SWAP_DISABLED: Fully autonomous settlement is active; manual lock/claim triggers are disabled."
                        .to_string(),
                ),
            )
            .await;
            true
        }
        "withdraw_base" => {
            let dest = payload_val.get("destination").and_then(|v| v.as_str()).unwrap_or("");
            let amount = payload_val.get("amount").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let asset = payload_val.get("asset").and_then(|v| v.as_str()).unwrap_or("USDC");
            dispatch_withdraw(action, req_id, &payload_val, state, out_tx, |acc_idx| {
                execute_vault_withdraw_base(state, dest, amount, asset, acc_idx)
            })
            .await
        }
        "withdraw_pending_base" => {
            dispatch_withdraw(action, req_id, &payload_val, state, out_tx, |acc_idx| {
                execute_vault_withdraw_pending_base(state, acc_idx)
            })
            .await
        }
        "withdraw_solana" => {
            let dest = payload_val.get("destination").and_then(|v| v.as_str()).unwrap_or("");
            let amount = payload_val.get("amount").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let asset = payload_val.get("asset").and_then(|v| v.as_str()).unwrap_or("USDC");
            dispatch_withdraw(action, req_id, &payload_val, state, out_tx, |acc_idx| async move {
                info!(
                    "[WS] Received withdraw_solana request: asset={}, amount={}, dest={}, acc_idx={:?}",
                    asset, amount, dest, acc_idx
                );
                execute_vault_withdraw_solana(state, dest, amount, asset, acc_idx).await
            })
            .await
        }
        "withdraw_pending_solana" => {
            let swap_id = payload_val.get("swap_id").and_then(|v| v.as_str()).unwrap_or("");
            dispatch_withdraw(action, req_id, &payload_val, state, out_tx, |acc_idx| {
                execute_vault_withdraw_pending_solana(state, swap_id, acc_idx)
            })
            .await
        }
        "get_base_gas_estimate" => {
            let asset = payload_val.get("asset").and_then(|v| v.as_str()).unwrap_or("USDC");
            let (success, res_data, err_msg) = match execute_base_gas_estimate(state, asset).await {
                Ok(d) => (true, Some(d), None),
                Err(e) => (false, None, Some(e)),
            };
            send_res(out_tx, "get_base_gas_estimate", req_id, success, res_data, err_msg).await;
            true
        }
        _ => false,
    }
}

/// Normalizes a withdraw TX hash/signature result into the WebSocket `action_result` payload shape expected by REST & WS UI handlers.
fn build_withdraw_result(
    res: Result<String, String>,
) -> (bool, Option<serde_json::Value>, Option<String>) {
    match res {
        Ok(tx_hash) => (
            true,
            Some(serde_json::json!({ "status": "ok", "tx_hash": tx_hash })),
            None,
        ),
        Err(e) => (false, None, Some(e)),
    }
}

/// Parses optional `account_index`, executes a vault withdrawal future, sends `action_result`, and syncs vault state on success.
async fn dispatch_withdraw<F, Fut>(
    action: &str,
    req_id: &str,
    payload_val: &serde_json::Value,
    state: &AppState,
    out_tx: &Sender<String>,
    exec: F,
) -> bool
where
    F: FnOnce(Option<u32>) -> Fut,
    Fut: std::future::Future<Output = Result<String, String>>,
{
    let res = match super::actions_vault::parse_optional_u32_field(payload_val, "account_index") {
        Ok(acc_idx) => exec(acc_idx).await,
        Err(e) => Err(e),
    };
    let (success, data, err_msg) = build_withdraw_result(res);
    send_res(out_tx, action, req_id, success, data, err_msg).await;
    if success {
        sync_vault_and_ledger(out_tx, state).await;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_build_withdraw_result_formats_tx_hash_object() {
        let (ok, data, err) = build_withdraw_result(Ok("0xdeadbeef".to_string()));
        assert!(ok);
        assert!(err.is_none());
        let obj = data.expect("expected json payload on success");
        assert_eq!(obj.get("status").and_then(|v| v.as_str()), Some("ok"));
        assert_eq!(obj.get("tx_hash").and_then(|v| v.as_str()), Some("0xdeadbeef"));

        let (ok, data, err) = build_withdraw_result(Err("insufficient balance".to_string()));
        assert!(!ok);
        assert!(data.is_none());
        assert_eq!(err.as_deref(), Some("insufficient balance"));
    }
}
