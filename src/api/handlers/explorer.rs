use axum::extract::{Json, Path, Query, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use crate::api::routes::AppState;
use super::types::{BlocksQuery, BroadcastPayload, SearchQuery};

pub async fn get_tx_details(
    Path(txid): Path<String>,
    State(state): State<AppState>,
) -> impl IntoResponse {
    let clean_txid = txid.trim().to_lowercase();
    if clean_txid.is_empty() || clean_txid.len() > 64 {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "found": false,
                "error": "Invalid transaction hash",
                "txid": clean_txid
            })),
        );
    }

    if let Some(details) = state.block_scanner.get_tx_details(&clean_txid).await {
        return (StatusCode::OK, Json(details.to_explorer_json()));
    }

    (
        StatusCode::NOT_FOUND,
        Json(serde_json::json!({
            "found": false,
            "error": "Transaction not found on TRU network or local node",
            "txid": clean_txid
        })),
    )
}

pub async fn get_blocks(
    State(state): State<AppState>,
    Query(query): Query<BlocksQuery>,
) -> Json<Vec<crate::tru_p2p::scanner::CachedTruBlock>> {
    let limit = query.limit.unwrap_or(30).clamp(1, 100);
    Json(state.block_scanner.get_recent_blocks(limit).await)
}

pub async fn get_transactions(
    State(state): State<AppState>,
    Query(query): Query<BlocksQuery>,
) -> Json<Vec<crate::tru_p2p::scanner::ExplorerFeedTx>> {
    let limit = query.limit.unwrap_or(30).clamp(1, 100);
    Json(state.block_scanner.get_recent_transactions(limit).await)
}

pub async fn get_block_details(
    State(state): State<AppState>,
    Path(query): Path<String>,
) -> impl IntoResponse {
    if let Some(block) = state.block_scanner.get_block_by_query(&query).await {
        (
            StatusCode::OK,
            Json(serde_json::json!({
                "found": true,
                "block": block
            })),
        )
    } else {
        (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({
                "found": false,
                "error": "Block not found in local chain index",
                "query": query
            })),
        )
    }
}

pub async fn get_explorer_stats(State(state): State<AppState>) -> Json<serde_json::Value> {
    Json(state.block_scanner.get_explorer_stats().await)
}

pub async fn get_explorer_search(
    State(state): State<AppState>,
    Query(query): Query<SearchQuery>,
) -> Json<serde_json::Value> {
    let q = query.q.unwrap_or_default();
    Json(state.block_scanner.search_explorer(&q).await)
}

pub async fn get_automation_logs(State(state): State<AppState>) -> Json<serde_json::Value> {
    let logs = state.tui.get_events().await;
    Json(serde_json::json!({
        "status": "ok",
        "logs": logs
    }))
}

pub async fn get_address_utxos(
    State(state): State<AppState>,
    Path(address): Path<String>,
) -> Json<serde_json::Value> {
    let utxos = state.block_scanner.get_address_utxos(&address).await;
    let total_atoms: u64 = utxos
        .iter()
        .map(|u| u["amount_atoms"].as_u64().unwrap_or(0))
        .sum();

    Json(serde_json::json!({
        "success": true,
        "address": address,
        "count": utxos.len(),
        "total_atoms": total_atoms,
        "total_tru": crate::core::units::atoms_to_tru(total_atoms),
        "utxos": utxos
    }))
}

static LAST_BROADCAST_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub async fn post_broadcast_tx(
    State(state): State<AppState>,
    Json(payload): Json<BroadcastPayload>,
) -> Result<Json<serde_json::Value>, (StatusCode, Json<serde_json::Value>)> {
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    loop {
        let prev = LAST_BROADCAST_MS.load(std::sync::atomic::Ordering::Acquire);
        if now_ms.saturating_sub(prev) < 200 {
            return Err((
                StatusCode::TOO_MANY_REQUESTS,
                Json(serde_json::json!({
                    "success": false,
                    "error": "Rate limit exceeded for raw transaction broadcast (max 5/sec)"
                })),
            ));
        }
        if LAST_BROADCAST_MS
            .compare_exchange(
                prev,
                now_ms,
                std::sync::atomic::Ordering::AcqRel,
                std::sync::atomic::Ordering::Acquire,
            )
            .is_ok()
        {
            break;
        }
    }
    let raw_hex = payload
        .raw_tx
        .or(payload.raw_tx_hex)
        .or(payload.hex)
        .unwrap_or_default()
        .trim()
        .to_string();

    if raw_hex.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "success": false,
                "error": "Missing raw_tx payload"
            })),
        ));
    }

    if raw_hex.len() > 200_000 {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "success": false,
                "error": "Transaction hex payload exceeds maximum consensus limit (100 KB)"
            })),
        ));
    }

    let raw_bytes = hex::decode(&raw_hex).map_err(|e| {
        (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "success": false,
                "error": format!("Invalid hex encoding: {}", e)
            })),
        )
    })?;

    let parsed_tx = crate::core::RawTransaction::deserialize_binary(&raw_bytes).map_err(|e| {
        (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "success": false,
                "error": format!("Failed to parse binary transaction: {}", e)
            })),
        )
    })?;

    let txid = parsed_tx.compute_txid();

    // Broadcast across TRU P2P network
    if let Err(err) = state.tru_client.broadcast_raw_tx(&txid, &raw_hex, None).await {
        return Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({
                "success": false,
                "error": format!("P2P broadcast failed: {}", err)
            })),
        ));
    }

    // Ingest into local mempool & explorer view
    state.block_scanner.add_mempool_tx(&txid, &raw_bytes).await;

    Ok(Json(serde_json::json!({
        "success": true,
        "txid": txid
    })))
}
