use axum::body::Body;
use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;

use super::types::{BlocksQuery, ChainBlocksBatchQuery, ExplorerSearchQuery, RelayServerContext};
use crate::tru_p2p::scanner::chain_batch::{DEFAULT_CHAIN_BATCH_LIMIT, MAX_CHAIN_BATCH_LIMIT};
use crate::api::routes::security_headers::{
    build_static_asset_response, build_strict_html_response, generate_csp_nonce,
    CSP_NONCE_PLACEHOLDER,
};
use crate::api::routes::{apply_relay_explorer_overrides, EXPLORER_HTML};

pub async fn serve_relay_css(content: &'static str) -> Response {
    build_static_asset_response("text/css; charset=utf-8", content)
}

pub async fn serve_relay_js(content: &'static str) -> Response {
    build_static_asset_response("application/javascript; charset=utf-8", content)
}

pub async fn serve_relay_explorer() -> Response {
    let nonce = generate_csp_nonce();
    let html = apply_relay_explorer_overrides(
        EXPLORER_HTML
            .replace(CSP_NONCE_PLACEHOLDER, &nonce)
            .replace("href=\"/css/", "href=\"/explorer/css/")
            .replace("src=\"/js/", "src=\"/explorer/js/")
            .replace("href=\"/favicon.ico\"", "href=\"/explorer/favicon.ico\""),
    );
    build_strict_html_response(html, &nonce, None)
}

const MAX_EXPLORER_QUERY_LEN: usize = 128;

fn check_explorer_rate_limit(
    ctx: &RelayServerContext,
    headers: &HeaderMap,
    connect_info: Option<ConnectInfo<SocketAddr>>,
) -> Option<Response> {
    let peer = connect_info
        .map(|ConnectInfo(addr)| addr)
        .unwrap_or_else(|| SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0));
    let client_ip = super::ws_ip::extract_client_ip(headers, peer);
    if let Err(msg) = ctx.guard.check_explorer_rate(client_ip) {
        return Some(
            (
                StatusCode::TOO_MANY_REQUESTS,
                axum::Json(serde_json::json!({ "error": msg })),
            )
                .into_response(),
        );
    }
    None
}

pub async fn explorer_stats_handler(
    State(ctx): State<RelayServerContext>,
    headers: HeaderMap,
    connect_info: Option<ConnectInfo<SocketAddr>>,
) -> Response {
    if let Some(resp) = check_explorer_rate_limit(&ctx, &headers, connect_info) {
        return resp;
    }
    let stats = ctx.block_scanner.get_explorer_stats().await;
    (StatusCode::OK, axum::Json(stats)).into_response()
}

pub async fn explorer_search_handler(
    State(ctx): State<RelayServerContext>,
    headers: HeaderMap,
    connect_info: Option<ConnectInfo<SocketAddr>>,
    Query(query): Query<ExplorerSearchQuery>,
) -> Response {
    if let Some(resp) = check_explorer_rate_limit(&ctx, &headers, connect_info) {
        return resp;
    }
    let q = query.q.unwrap_or_default();
    if q.trim().len() > MAX_EXPLORER_QUERY_LEN {
        return (
            StatusCode::BAD_REQUEST,
            axum::Json(serde_json::json!({ "error": "Search query exceeds maximum length (128)" })),
        )
            .into_response();
    }
    let res = ctx.block_scanner.search_explorer(&q).await;
    (StatusCode::OK, axum::Json(res)).into_response()
}

pub async fn explorer_blocks_handler(
    State(ctx): State<RelayServerContext>,
    headers: HeaderMap,
    connect_info: Option<ConnectInfo<SocketAddr>>,
    Query(query): Query<BlocksQuery>,
) -> Response {
    if let Some(resp) = check_explorer_rate_limit(&ctx, &headers, connect_info) {
        return resp;
    }
    let limit = query.limit.unwrap_or(30).clamp(1, 100);
    let blocks = ctx.block_scanner.get_recent_blocks(limit).await;
    (StatusCode::OK, axum::Json(blocks)).into_response()
}

pub async fn explorer_transactions_handler(
    State(ctx): State<RelayServerContext>,
    headers: HeaderMap,
    connect_info: Option<ConnectInfo<SocketAddr>>,
    Query(query): Query<BlocksQuery>,
) -> Response {
    if let Some(resp) = check_explorer_rate_limit(&ctx, &headers, connect_info) {
        return resp;
    }
    let limit = query.limit.unwrap_or(30).clamp(1, 100);
    let txs = ctx.block_scanner.get_recent_transactions(limit).await;
    (StatusCode::OK, axum::Json(txs)).into_response()
}

pub async fn explorer_block_details_handler(
    State(ctx): State<RelayServerContext>,
    headers: HeaderMap,
    connect_info: Option<ConnectInfo<SocketAddr>>,
    Path(query): Path<String>,
) -> Response {
    if let Some(resp) = check_explorer_rate_limit(&ctx, &headers, connect_info) {
        return resp;
    }
    if query.trim().len() > MAX_EXPLORER_QUERY_LEN {
        return (
            StatusCode::BAD_REQUEST,
            axum::Json(serde_json::json!({
                "found": false,
                "error": "Block query exceeds maximum length (128)"
            })),
        )
            .into_response();
    }
    if let Some(block) = ctx.block_scanner.get_block_by_query(&query).await {
        (
            StatusCode::OK,
            axum::Json(serde_json::json!({
                "found": true,
                "block": block
            })),
        )
            .into_response()
    } else {
        (
            StatusCode::NOT_FOUND,
            axum::Json(serde_json::json!({
                "found": false,
                "error": "Block not found in local chain index",
                "query": query
            })),
        )
            .into_response()
    }
}

pub async fn explorer_tx_details_handler(
    State(ctx): State<RelayServerContext>,
    headers: HeaderMap,
    connect_info: Option<ConnectInfo<SocketAddr>>,
    Path(txid): Path<String>,
) -> Response {
    if let Some(resp) = check_explorer_rate_limit(&ctx, &headers, connect_info) {
        return resp;
    }
    let clean_txid = txid.trim().to_lowercase();
    if clean_txid.is_empty() || clean_txid.len() > 64 {
        return (
            StatusCode::BAD_REQUEST,
            axum::Json(serde_json::json!({
                "found": false,
                "error": "Invalid transaction hash",
                "txid": clean_txid
            })),
        )
            .into_response();
    }

    if let Some(details) = ctx.block_scanner.get_tx_details(&clean_txid).await {
        (StatusCode::OK, axum::Json(details.to_explorer_json())).into_response()
    } else {
        (
            StatusCode::NOT_FOUND,
            axum::Json(serde_json::json!({
                "found": false,
                "error": "Transaction not found in local mempool or confirmed blocks",
                "txid": clean_txid
            })),
        )
            .into_response()
    }
}

pub async fn explorer_mempool_handler(
    State(ctx): State<RelayServerContext>,
    headers: HeaderMap,
    connect_info: Option<ConnectInfo<SocketAddr>>,
) -> Response {
    if let Some(resp) = check_explorer_rate_limit(&ctx, &headers, connect_info) {
        return resp;
    }
    let txs = ctx.block_scanner.get_mempool().await;
    (
        StatusCode::OK,
        axum::Json(serde_json::json!({
            "success": true,
            "count": txs.len(),
            "transactions": txs,
        })),
    )
        .into_response()
}

/// Serves contiguous, locally verified canonical blocks gzipped for fast trustless client sync (direct call / internal API).
pub async fn explorer_chain_blocks_handler(
    State(ctx): State<RelayServerContext>,
    Query(query): Query<ChainBlocksBatchQuery>,
) -> Response {
    explorer_chain_blocks_http_handler(
        State(ctx),
        HeaderMap::new(),
        None,
        Query(query),
    )
    .await
}

/// HTTP handler with peer IP rate limiting and export timeout for `/explorer/api/chain/blocks`.
pub async fn explorer_chain_blocks_http_handler(
    State(ctx): State<RelayServerContext>,
    headers: HeaderMap,
    connect_info: Option<ConnectInfo<SocketAddr>>,
    Query(query): Query<ChainBlocksBatchQuery>,
) -> Response {
    let peer = connect_info
        .map(|ConnectInfo(addr)| addr)
        .unwrap_or_else(|| SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0));
    let client_ip = super::ws_ip::extract_client_ip(&headers, peer);
    if let Err(msg) = ctx.guard.check_chain_batch_rate(client_ip) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            axum::Json(serde_json::json!({ "error": msg })),
        )
            .into_response();
    }
    let _batch_permit = match ctx.guard.chain_batch_semaphore.try_acquire() {
        Ok(permit) => permit,
        Err(_) => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                axum::Json(serde_json::json!({
                    "error": "Too many concurrent chain batch exports; retry shortly"
                })),
            )
                .into_response();
        }
    };

    let from = query.from.unwrap_or(1).max(1);
    let limit = query
        .limit
        .unwrap_or(DEFAULT_CHAIN_BATCH_LIMIT)
        .clamp(1, MAX_CHAIN_BATCH_LIMIT);
    let use_pb = query
        .format
        .as_deref()
        .is_some_and(|f| f.eq_ignore_ascii_case("pb"));

    match tokio::time::timeout(
        Duration::from_secs(10),
        ctx.block_scanner.export_encoded_chain_batch(from, limit, use_pb),
    )
    .await
    {
        Ok(Ok((bytes, count, tip))) => {
            let mut resp = Response::new(Body::from(bytes));
            *resp.status_mut() = StatusCode::OK;
            let headers = resp.headers_mut();
            headers.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static(if use_pb {
                    "application/vnd.truswap.chain-batch-pb+gzip"
                } else {
                    "application/octet-stream"
                }),
            );
            headers.insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("no-store"),
            );
            if let Ok(v) = HeaderValue::from_str(&count.to_string()) {
                headers.insert("x-block-count", v);
            }
            if let Ok(v) = HeaderValue::from_str(&tip.to_string()) {
                headers.insert("x-chain-tip-height", v);
            }
            resp
        }
        Ok(Err(e)) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            axum::Json(serde_json::json!({ "error": e })),
        )
            .into_response(),
        Err(_) => (
            StatusCode::GATEWAY_TIMEOUT,
            axum::Json(serde_json::json!({ "error": "Chain batch export timed out" })),
        )
            .into_response(),
    }
}

