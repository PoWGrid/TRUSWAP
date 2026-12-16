use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;

use crate::api::routes::AppState;

pub(crate) fn normalize_hex_param(raw: Option<&str>) -> String {
    let trimmed = raw.unwrap_or("").trim();
    trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .unwrap_or(trimmed)
        .to_ascii_lowercase()
}

pub(crate) async fn resolve_claim_vault_record(
    state: &AppState,
    clean_hash: &str,
    clean_swap_id: &str,
) -> (Option<String>, Option<zeroize::Zeroizing<[u8; 32]>>, u32, Option<[u8; 20]>) {
    let v = state.vault.lock().await;
    let recs = v.load_records().unwrap_or_default();
    let mut sid = if clean_swap_id.len() == 64 {
        Some(clean_swap_id.to_string())
    } else {
        None
    };
    let mut sec = None;
    let mut acc_idx = v.get_active_account_index();
    let mut exp_hash = None;

    for r in &recs {
        let r_hash = hex::encode(r.hash160);
        let r_swap = hex::encode(r.swap_id);
        if (!clean_hash.is_empty() && r_hash.eq_ignore_ascii_case(clean_hash))
            || (!clean_swap_id.is_empty() && r_swap.eq_ignore_ascii_case(clean_swap_id))
        {
            if sid.is_none() && r.swap_id != [0u8; 32] {
                sid = Some(r_swap);
            }
            if r.secret != [0u8; 32] {
                sec = Some(zeroize::Zeroizing::new(r.secret));
            }
            if r.hash160 != [0u8; 20] {
                exp_hash = Some(r.hash160);
            }
            acc_idx = r.account_index;
        }
    }
    (sid, sec, acc_idx, exp_hash)
}

/// Validates a stripped lowercase 32-byte non-zero hex identifier.
pub(crate) fn is_valid_nonzero_hex32(clean_hex: &str) -> bool {
    clean_hex.len() == 64 && !clean_hex.chars().all(|c| c == '0') && hex::decode(clean_hex).is_ok()
}

/// Queries on-chain claim/refund status of a Base HTLC swap ID via backend RPC failover.
pub async fn get_base_swap_status(
    State(state): State<AppState>,
    Query(query): Query<crate::api::handlers::types::SecretQuery>,
) -> impl IntoResponse {
    let clean_swap_id = normalize_hex_param(query.swap_id.as_deref());
    let clean_hash = normalize_hex_param(query.hash160.as_deref());
    if !is_valid_nonzero_hex32(&clean_swap_id) {
        return (
            StatusCode::BAD_REQUEST,
            axum::Json(serde_json::json!({
                "success": false,
                "error": "Invalid 32-byte hex swap_id"
            })),
        );
    }

    let (_, _, target_acc_idx, _) =
        resolve_claim_vault_record(&state, &clean_hash, &clean_swap_id).await;
    let signer = match state.swap_engine.get_evm_signer_for_account(target_acc_idx).await {
        Ok(s) => s,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                axum::Json(serde_json::json!({
                    "success": false,
                    "error": e
                })),
            );
        }
    };

    match signer.query_swap_claim_preflight(&clean_swap_id).await {
        Ok(Some((claimed, refunded, timelock, onchain_h160))) => {
            let onchain_hash_hex = hex::encode(onchain_h160);
            if claimed {
                state.orderbook.mark_base_swap_claimed(&clean_swap_id).await;
            }
            (
                StatusCode::OK,
                axum::Json(serde_json::json!({
                    "success": true,
                    "exists": true,
                    "claimed": claimed,
                    "refunded": refunded,
                    "timelock": timelock,
                    "hash160": onchain_hash_hex,
                })),
            )
        }
        Ok(None) => (
            StatusCode::OK,
            axum::Json(serde_json::json!({
                "success": true,
                "exists": false,
                "claimed": false,
                "refunded": false,
            })),
        ),
        Err(e) => (
            StatusCode::BAD_GATEWAY,
            axum::Json(serde_json::json!({
                "success": false,
                "error": e
            })),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode_secret_hex_zeroizing(s_hex: &str) -> Option<zeroize::Zeroizing<[u8; 32]>> {
        let trimmed = s_hex.trim();
        let clean = trimmed
            .strip_prefix("0x")
            .or_else(|| trimmed.strip_prefix("0X"))
            .unwrap_or(trimmed);
        let raw = zeroize::Zeroizing::new(hex::decode(clean).ok()?);
        if raw.len() != 32 {
            return None;
        }
        let mut arr = zeroize::Zeroizing::new([0u8; 32]);
        arr.copy_from_slice(&raw);
        Some(arr)
    }

    #[test]
    fn test_normalize_and_decode_secret_hex_zeroizing() {
        assert_eq!(normalize_hex_param(Some("  0XAbCd01  ")), "abcd01");
        assert_eq!(normalize_hex_param(None), "");

        let raw_hex = format!("  0X{}  ", "Ab".repeat(32));
        let decoded = decode_secret_hex_zeroizing(&raw_hex).expect("valid 32-byte secret");
        assert_eq!(*decoded, [0xabu8; 32]);

        assert!(decode_secret_hex_zeroizing("0x1234").is_none());
        assert!(decode_secret_hex_zeroizing(&"zz".repeat(32)).is_none());
        assert!(is_valid_nonzero_hex32(&"ab".repeat(32)));
        assert!(!is_valid_nonzero_hex32(&"00".repeat(32)));
        assert!(!is_valid_nonzero_hex32("1234"));
    }
}
