use axum::{
    extract::{Json, Query, State},
    http::{header, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};

use crate::api::handlers::types::{AbortSwapRequest, SecretQuery};
use crate::api::routes::AppState;

fn with_no_store_headers(mut resp: Response) -> Response {
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, no-cache, must-revalidate"),
    );
    resp.headers_mut()
        .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    resp
}

pub async fn get_swap_secret(
    State(state): State<AppState>,
    Query(query): Query<SecretQuery>,
) -> Response {
    let hash_param = query
        .hash160
        .as_deref()
        .unwrap_or("")
        .trim();
    let clean_hash = super::super::htlc_lock_common::normalize_hex_hash(hash_param);

    let swap_param = query
        .swap_id
        .as_deref()
        .unwrap_or("")
        .trim();
    let clean_swap_id = super::super::htlc_lock_common::normalize_hex_hash(swap_param);

    let vault = state.vault.lock().await;
    let records = vault.load_records().unwrap_or_default();
    drop(vault);

    let mut matched_record = None;
    for r in records {
        let r_hash = hex::encode(r.hash160).to_lowercase();
        let r_id = hex::encode(r.swap_id).to_lowercase();
        if (!clean_hash.is_empty() && r_hash == clean_hash)
            || (!clean_swap_id.is_empty() && r_id == clean_swap_id)
        {
            if r.status == 3 {
                return with_no_store_headers((
                    StatusCode::GONE,
                    axum::Json(serde_json::json!({
                        "success": false,
                        "error": "Swap has been aborted and secret was purged",
                        "status": r.status,
                    })),
                ).into_response());
            }
            if r.secret != [0u8; 32] {
                return with_no_store_headers((
                    StatusCode::OK,
                    axum::Json(serde_json::json!({
                        "success": true,
                        "secret": hex::encode(r.secret),
                        "hash160": r_hash,
                        "swap_id": r_id,
                        "step": r.step,
                        "status": r.status,
                        "direction": r.direction,
                        "amount_tru": crate::core::units::atoms_to_tru(r.tru_atoms),
                        "amount_usdc": crate::core::units::atomic_to_usdc(r.usdc_atomic),
                    })),
                ).into_response());
            } else {
                matched_record = Some((
                    r_hash,
                    r_id,
                    r.step,
                    r.status,
                    r.direction,
                    r.tru_atoms,
                    r.usdc_atomic,
                ));
                break;
            }
        }
    }

    let query_hash = if !clean_hash.is_empty() {
        clean_hash.clone()
    } else if let Some((ref r_hash, _, _, _, _, _, _)) = matched_record {
        r_hash.clone()
    } else {
        let all_swaps = state.orderbook.get_all_base_swap_ids().await;
        all_swaps
            .iter()
            .find(|(_, id)| crate::core::strip_0x_prefix(id).to_lowercase() == clean_swap_id)
            .map(|(h, _)| h.clone())
            .unwrap_or_default()
    };

    if !query_hash.is_empty() {
        let revealed_sec = if let Some(sec) = state.orderbook.get_secret(&query_hash).await {
            Some(sec)
        } else {
            state.block_scanner.get_swap_secret(&query_hash).await
        };

        if let Some(sec) = revealed_sec {
            let base_id = state.orderbook.get_base_swap_id(&query_hash).await.unwrap_or_default();
            let mut val = serde_json::json!({
                "success": true,
                "secret": sec,
                "hash160": query_hash,
                "swap_id": if let Some((_, ref r_id, _, _, _, _, _)) = matched_record {
                    r_id.clone()
                } else {
                    base_id
                },
            });
            if let Some((_, _, step, status, direction, tru_atoms, usdc_atomic)) = matched_record {
                if let Some(obj) = val.as_object_mut() {
                    obj.insert("step".to_string(), serde_json::json!(step));
                    obj.insert("status".to_string(), serde_json::json!(status));
                    obj.insert("direction".to_string(), serde_json::json!(direction));
                    obj.insert(
                        "amount_tru".to_string(),
                        serde_json::json!(crate::core::units::atoms_to_tru(tru_atoms)),
                    );
                    obj.insert(
                        "amount_usdc".to_string(),
                        serde_json::json!(crate::core::units::atomic_to_usdc(usdc_atomic)),
                    );
                }
            }
            return with_no_store_headers((StatusCode::OK, axum::Json(val)).into_response());
        }
    }

    with_no_store_headers((
        StatusCode::NOT_FOUND,
        axum::Json(serde_json::json!({
            "success": false,
            "error": "Swap record or revealed preimage secret not found"
        })),
    ).into_response())
}

pub async fn post_abort_swap(
    State(state): State<AppState>,
    Json(payload): Json<AbortSwapRequest>,
) -> impl IntoResponse {
    let mut aborted = false;
    let target = payload
        .hash160
        .as_deref()
        .or(payload.swap_id.as_deref())
        .unwrap_or_default();
    let clean = super::super::htlc_lock_common::normalize_hex_hash(target);

    if !clean.is_empty() {
        aborted = state.swap_engine.abort_stuck_swap(&clean).await;
        if aborted {
            state.orderbook.purge_secret(&clean).await;
        }
    }

    if !clean.is_empty() && !aborted {
        return Json(serde_json::json!({
            "success": false,
            "aborted": false,
            "target": clean,
            "error": "Swap has an active or unverified on-chain HTLC lock; refusing destructive abort to protect secret and funds."
        }));
    }

    Json(serde_json::json!({
        "success": true,
        "aborted": aborted,
        "target": clean
    }))
}


/// Applies `mark_swap_claimed` transitions only for active/unsettled (`0` or `4`) records.
#[cfg(test)]
pub(crate) fn apply_mark_swap_claimed(
    recs: &mut [crate::wallet::keystore::SwapRecord],
    clean_id: Option<&str>,
    clean_hash: Option<&str>,
) -> bool {
    let mut modified = false;
    for r in recs {
        let matches_id = clean_id
            .map(|id| hex::encode(r.swap_id).eq_ignore_ascii_case(id))
            .unwrap_or(false);
        let matches_hash = clean_hash
            .map(|h| hex::encode(r.hash160).eq_ignore_ascii_case(h))
            .unwrap_or(false);
        if (matches_id || matches_hash) && (r.status == 0 || r.status == 4) {
            r.status = 1;
            r.step = 4;
            modified = true;
        }
    }
    modified
}

#[cfg(test)]
mod tests {
    use super::apply_mark_swap_claimed;
    use crate::wallet::keystore::SwapRecord;

    fn mk_rec(status: u8, step: u8) -> SwapRecord {
        SwapRecord {
            swap_id: [0xaa; 32],
            secret: [0; 32],
            hash160: [0xbb; 20],
            direction: 1,
            step,
            status,
            tru_atoms: 100_000_000,
            usdc_atomic: 1_000_000,
            timelock: 1_900_000_000,
            created_at: 1_700_000_000,
            beneficiary: String::new(),
            account_index: 0,
        }
    }

    #[test]
    fn test_mark_swap_claimed_preserves_terminal_statuses() {
        let hash = hex::encode([0xbb; 20]);
        let mut active = [mk_rec(0, 3)];
        assert!(apply_mark_swap_claimed(&mut active, None, Some(&hash)));
        assert_eq!((active[0].status, active[0].step), (1, 4));

        let mut pending_claim = [mk_rec(4, 3)];
        assert!(apply_mark_swap_claimed(&mut pending_claim, None, Some(&hash)));
        assert_eq!((pending_claim[0].status, pending_claim[0].step), (1, 4));

        let mut refunded = [mk_rec(2, 3)];
        assert!(!apply_mark_swap_claimed(&mut refunded, None, Some(&hash)));
        assert_eq!((refunded[0].status, refunded[0].step), (2, 3));

        let mut aborted = [mk_rec(3, 2)];
        assert!(!apply_mark_swap_claimed(&mut aborted, None, Some(&hash)));
        assert_eq!((aborted[0].status, aborted[0].step), (3, 2));
    }
}
