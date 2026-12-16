pub mod accounts;
pub mod query;
pub mod seed;
pub mod withdraw;

use subtle::ConstantTimeEq;
use tokio::sync::mpsc::Sender;
use crate::api::routes::AppState;

/// Verifies a WebSocket action token in constant time (checks top-level or `payload.token`).
pub(crate) fn verify_ws_token(val: &serde_json::Value, expected_token: &str) -> bool {
    if expected_token.is_empty() {
        return false;
    }
    let payload = val.get("payload").unwrap_or(&serde_json::Value::Null);
    let token = val
        .get("token")
        .or_else(|| payload.get("token"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    token.len() == expected_token.len()
        && bool::from(token.as_bytes().ct_eq(expected_token.as_bytes()))
}

/// Parses a required non-negative 32-bit unsigned integer JSON field without truncation or default-0 aliasing.
pub(crate) fn parse_u32_field(obj: &serde_json::Value, key: &str) -> Result<u32, String> {
    let raw = obj
        .get(key)
        .and_then(|v| v.as_u64())
        .ok_or_else(|| format!("Missing or invalid '{}' (expected non-negative 32-bit integer)", key))?;
    u32::try_from(raw)
        .map_err(|_| format!("Invalid '{}': value exceeds maximum u32 index", key))
}

/// Parses an optional non-negative 32-bit unsigned integer JSON field, rejecting out-of-range or mistyped values.
pub(in crate::api::websocket) fn parse_optional_u32_field(
    obj: &serde_json::Value,
    key: &str,
) -> Result<Option<u32>, String> {
    match obj.get(key) {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(v) => {
            let raw = v
                .as_u64()
                .ok_or_else(|| format!("Invalid '{}' (expected non-negative 32-bit integer)", key))?;
            u32::try_from(raw)
                .map(Some)
                .map_err(|_| format!("Invalid '{}': value exceeds maximum u32 index", key))
        }
    }
}

pub async fn handle_vault_action(
    action: &str,
    req_id: &str,
    val: &serde_json::Value,
    payload_val: &serde_json::Value,
    state: &AppState,
    out_tx: &Sender<String>,
    is_auth: bool,
) -> bool {
    if query::handle_query_action(action, val, state, out_tx, is_auth).await {
        return true;
    }
    if accounts::handle_accounts_action(action, val, payload_val, state, out_tx, is_auth).await {
        return true;
    }
    if seed::handle_seed_action(action, val, payload_val, state, out_tx, is_auth).await {
        return true;
    }
    if withdraw::handle_withdraw_action(action, req_id, payload_val, state, out_tx).await {
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_verify_ws_token_constant_time_and_payload_fallback() {
        let top = serde_json::json!({ "token": "secret123" });
        let nested = serde_json::json!({ "payload": { "token": "secret123" } });
        let wrong = serde_json::json!({ "token": "secret124" });
        let short = serde_json::json!({ "token": "sec" });

        assert!(verify_ws_token(&top, "secret123"));
        assert!(verify_ws_token(&nested, "secret123"));
        assert!(!verify_ws_token(&wrong, "secret123"));
        assert!(!verify_ws_token(&short, "secret123"));
        assert!(!verify_ws_token(&top, ""));
    }

    #[test]
    fn test_parse_u32_field_rejects_truncation_and_missing() {
        assert_eq!(parse_u32_field(&serde_json::json!({ "index": 3 }), "index"), Ok(3));
        assert!(parse_u32_field(&serde_json::json!({}), "index").is_err());
        assert!(parse_u32_field(&serde_json::json!({ "index": -1 }), "index").is_err());
        assert!(parse_u32_field(&serde_json::json!({ "index": 4_294_967_296u64 }), "index").is_err());

        assert_eq!(parse_optional_u32_field(&serde_json::json!({}), "account_index"), Ok(None));
        assert_eq!(
            parse_optional_u32_field(&serde_json::json!({ "account_index": null }), "account_index"),
            Ok(None)
        );
        assert_eq!(
            parse_optional_u32_field(&serde_json::json!({ "account_index": 2 }), "account_index"),
            Ok(Some(2))
        );
        assert!(
            parse_optional_u32_field(
                &serde_json::json!({ "account_index": 4_294_967_296u64 }),
                "account_index"
            )
            .is_err()
        );
    }
}
