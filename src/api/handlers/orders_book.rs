use axum::{
    extract::{Json, State},
    http::StatusCode,
    response::IntoResponse,
};

use crate::api::routes::AppState;

pub async fn get_orderbook(
    State(state): State<AppState>,
) -> impl IntoResponse {
    let orders = state.orderbook.get_active_orders().await;
    axum::Json(orders)
}

pub async fn execute_cancel_order(
    state: &AppState,
    id_val: &str,
    hash_val: &str,
) -> Result<serde_json::Value, String> {
    let clean_id = super::htlc_lock_common::normalize_hex_hash(id_val);
    let clean_hash = super::htlc_lock_common::normalize_hex_hash(hash_val);

    // 1. Validate local vault record & step guards BEFORE mutating orderbook or vault
    let meta = super::orders_book_cancel::cancel_vault_record_safely(state, &clean_id, &clean_hash).await?;
    let has_secret = meta.has_secret;
    let matched_hash160 = meta.matched_hash160;
    let matched_order_id = meta.matched_order_id;
    let matched_acc_idx = meta.matched_acc_idx;

    let r_order_id = matched_order_id.clone().unwrap_or_else(|| clean_id.clone());
    let order_opt = match state.orderbook.get_order_by_hash(&r_order_id).await {
        Some(o) => Some(o),
        None if !clean_hash.is_empty() => state.orderbook.get_order_by_hash(&clean_hash).await,
        None => None,
    };

    let is_solana = order_opt.as_ref().map(|o| {
        o.source_chain.eq_ignore_ascii_case("solana")
            || o.chain.as_deref().unwrap_or("").to_lowercase().contains("solana")
            || o.counter_chain.as_deref().unwrap_or("").to_lowercase().contains("solana")
            || o.maker_solana_address.is_some()
    }).unwrap_or(false);

    let (r_tru_addr, mut r_tru_priv, r_base_addr, mut r_base_priv, r_sol_addr, mut r_sol_priv) = {
        let mut v = state.vault.lock().await;
        let mut target_acc = matched_acc_idx.unwrap_or_else(|| v.get_active_account_index());
        if matched_acc_idx.is_none() {
            if let Some(ref o) = order_opt {
                if let Ok(accs) = v.get_accounts() {
                    for a in accs {
                        let tru_m = o.maker_tru_pubkey.as_ref().map(|pk| v.get_account_tru_key(a.index).map(|(_, _, p)| hex::encode(p).eq_ignore_ascii_case(pk)).unwrap_or(false)).unwrap_or(false);
                        let base_m = o.maker_base_address.as_ref().map(|ma| a.base_address.eq_ignore_ascii_case(ma)).unwrap_or(false);
                        let sol_m = o.maker_solana_address.as_ref().map(|ma| a.solana_address.eq_ignore_ascii_case(ma)).unwrap_or(false);
                        if tru_m || base_m || sol_m { target_acc = a.index; break; }
                    }
                }
            }
        }
        let (t_priv, t_addr) = v.get_account_tru_key(target_acc).map(|(k, a, _)| (Some(k), a)).unwrap_or_default();
        let (b_priv, b_addr) = v.get_account_base_key(target_acc).map(|(k, a)| (Some(k), a)).unwrap_or_default();
        let (s_priv, s_addr) = v.get_account_solana_key(target_acc).map(|(k, a)| (Some(k), a)).unwrap_or_default();
        (t_addr, t_priv, b_addr, b_priv, s_addr, s_priv)
    };
    let chain_str = if is_solana { "solana".to_string() } else { "base".to_string() };
    let dom = crate::relay::crypto::config_relay_domain(&state.config);

    let sig_tru = r_tru_priv.as_ref().and_then(|tpk| {
        let canon = crate::relay::crypto::canonical_cancel_message(&r_order_id, &r_tru_addr, &dom);
        crate::relay::crypto::sign_tru_message(&canon, tpk).ok()
    });
    let sig_base = r_base_priv.as_ref().and_then(|bpk| {
        let canon_b = crate::relay::crypto::canonical_cancel_message(&r_order_id, &r_base_addr, &dom);
        crate::relay::crypto::sign_personal_message(&canon_b, bpk).ok().map(|s| format!("0x{}", s))
    }).unwrap_or_default();
    let sig_solana = r_sol_priv.as_ref().and_then(|spk| {
        let canon_s = crate::relay::crypto::canonical_cancel_message(&r_order_id, &r_sol_addr, &dom);
        crate::relay::crypto::sign_solana_message(&canon_s, spk).ok()
    });

    if let Some(ref mut tpk) = r_tru_priv { zeroize::Zeroize::zeroize(tpk); }
    if let Some(ref mut bpk) = r_base_priv { zeroize::Zeroize::zeroize(bpk); }
    if let Some(ref mut spk) = r_sol_priv { zeroize::Zeroize::zeroize(spk); }

    let cancel_payload = crate::relay::protocol::SignedCancelPayload {
        order_id: r_order_id.clone(),
        maker_base_address: r_base_addr,
        maker_solana_address: if r_sol_addr.is_empty() { None } else { Some(r_sol_addr) },
        chain: chain_str,
        signature_base: sig_base,
        signature_solana: sig_solana,
        maker_tru_address: if r_tru_addr.is_empty() { None } else { Some(r_tru_addr) },
        signature_tru: sig_tru,
    };

    // 2. Ask Relay to cancel FIRST; fail closed on timeout/disconnect/rejection unless Relay confirms
    // cancellation or explicitly reports ORDER_NOT_FOUND, so local vault reservation stays intact while live on Relay.
    let cancel_res = state.relay_client.cancel_order(cancel_payload, std::time::Duration::from_secs(5)).await;
    if let Err(ref e) = cancel_res {
        let e_upper = e.to_ascii_uppercase();
        if !e_upper.contains("ORDER_NOT_FOUND") {
            tracing::warn!("[CANCEL] Relay did not confirm cancellation (keeping local reservation): {}", e);
            return Err(format!("Relay did not confirm cancellation: {}", e));
        }
        tracing::info!("[CANCEL] Relay reported order already absent ({}); finalizing local cancel", e);
    }

    if meta.pending_step1_cancel {
        super::orders_book_cancel::finalize_step1_vault_cancel(state, &clean_id, &clean_hash).await?;
    }

    // 3. Remove from local memory orderbook only after Relay + vault checks succeeded
    let mut cancelled = false;
    if !clean_id.is_empty() {
        cancelled = state.orderbook.cancel_order(&clean_id).await || cancelled;
    }
    if !clean_hash.is_empty() {
        cancelled = state.orderbook.cancel_order(&clean_hash).await || cancelled;
    }

    state
        .tui
        .log(format!(
            "Order cancelled: {} (local_success: {}, has_secret: {})",
            clean_id,
            cancelled,
            has_secret
        ))
        .await;

    let cancel_id = matched_order_id.clone().unwrap_or_else(|| clean_id.clone());
    let _ = state.ui_events.send(serde_json::json!({
        "type": "order_removed",
        "data": {
            "order_id": cancel_id,
            "hash160": matched_hash160,
        }
    }));

    Ok(serde_json::json!({
        "success": cancelled || has_secret,
        "id": matched_order_id.unwrap_or_else(|| clean_id.clone()),
        "hash160": matched_hash160,
    }))
}

pub async fn post_cancel_order(
    State(state): State<AppState>,
    Json(payload): Json<serde_json::Value>,
) -> impl IntoResponse {
    let id_val = payload
        .get("id")
        .or_else(|| payload.get("order_id"))
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    let hash_val = payload.get("hash160").and_then(|v| v.as_str()).unwrap_or_default();
    match execute_cancel_order(&state, id_val, hash_val).await {
        Ok(v) => (StatusCode::OK, axum::Json(v)),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            axum::Json(serde_json::json!({ "success": false, "error": e })),
        ),
    }
}

pub async fn post_match_order(
    State(state): State<AppState>,
    Json(payload): Json<serde_json::Value>,
) -> impl IntoResponse {
    let order_id = payload
        .get("order_id")
        .and_then(|v| v.as_str())
        .or_else(|| payload.get("id").and_then(|v| v.as_str()))
        .unwrap_or_default();
    let hash160 = payload
        .get("hash160")
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    let taker_tru = payload
        .get("taker_tru")
        .and_then(|v| v.as_str())
        .or_else(|| payload.get("taker_tru_address").and_then(|v| v.as_str()))
        .unwrap_or_default();
    let taker_tru_pubkey = payload
        .get("taker_tru_pubkey")
        .and_then(|v| v.as_str());
    let mut taker_base = payload
        .get("taker_base")
        .and_then(|v| v.as_str())
        .or_else(|| payload.get("taker_base_address").and_then(|v| v.as_str()))
        .unwrap_or_default()
        .to_string();
    let mut taker_solana = payload
        .get("taker_solana")
        .and_then(|v| v.as_str())
        .or_else(|| payload.get("taker_solana_address").and_then(|v| v.as_str()))
        .map(|s| s.to_string());

    if !taker_base.is_empty() && !taker_base.starts_with("0x") {
        if taker_solana.is_none() {
            taker_solana = Some(taker_base.clone());
        }
        taker_base.clear();
    }
    let signature_base = payload
        .get("signature_base")
        .and_then(|v| v.as_str());
    let signature_solana = payload
        .get("signature_solana")
        .and_then(|v| v.as_str());
    let signature_tru = payload
        .get("signature_tru")
        .and_then(|v| v.as_str());

    if !taker_tru.is_empty() || !taker_base.is_empty() || taker_solana.is_some() {
        if !order_id.is_empty() {
            state.swap_engine.on_order_matched(order_id, taker_tru, taker_tru_pubkey, &taker_base, taker_solana.as_deref(), signature_base, signature_solana, signature_tru).await;
        }
        if !hash160.is_empty() {
            state.swap_engine.on_order_matched(hash160, taker_tru, taker_tru_pubkey, &taker_base, taker_solana.as_deref(), signature_base, signature_solana, signature_tru).await;
        }
        let target_str = if !hash160.is_empty() { hash160 } else { order_id };
        let short_id: String = target_str.chars().take(8).collect();
        state
            .tui
            .log(format!("Order match registered: Taker details set for 0x{}...", short_id))
            .await;
        let _ = state.ui_events.send(serde_json::json!({
            "type": "order_matched",
            "data": {
                "order_id": order_id,
                "hash160": hash160,
                "taker_base": taker_base,
                "taker_tru": taker_tru,
            }
        }));
        (
            StatusCode::OK,
            axum::Json(serde_json::json!({ "success": true })),
        )
    } else {
        (
            StatusCode::BAD_REQUEST,
            axum::Json(serde_json::json!({ "success": false, "error": "Missing taker details" })),
        )
    }
}

