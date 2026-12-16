use axum::{
    middleware,
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use tower_http::cors::{Any, CorsLayer};

use crate::api::handlers::{
    get_estimate_fee, get_mempool, get_swaps_ledger, get_vault_export, get_vault_status,
    post_vault_withdraw,
};
use crate::api::websocket::ws_handler;
use super::assets::*;
use super::auth::require_auth;
use super::types::{get_startup_status, AppState, OpenBrowserPayload};

async fn handle_startup_status() -> impl IntoResponse {
    Json(get_startup_status())
}

pub(crate) fn is_cors_origin_allowed(
    origin_str: &str,
    headers: &axum::http::HeaderMap,
    bind_port: Option<u16>,
) -> bool {
    let host_ok = headers
        .get(axum::http::header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(|h| crate::api::websocket::security::is_allowed_origin(origin_str, h))
        .unwrap_or(false);
    if !host_ok {
        return false;
    }
    let Ok(url) = reqwest::Url::parse(origin_str) else {
        return false;
    };
    if (url.scheme() != "http" && url.scheme() != "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return false;
    }
    let is_loopback = matches!(
        url.host_str().map(|s| s.trim_matches(|c| c == '[' || c == ']')),
        Some("127.0.0.1" | "localhost" | "::1")
    );
    is_loopback && bind_port.map(|bp| url.port_or_known_default() == Some(bp)).unwrap_or(true)
}

pub fn create_router(state: AppState) -> Router {
    let protected_routes = Router::new()
        .route("/api/vault/status", get(get_vault_status))
        .route("/api/vault/estimate-fee", get(get_estimate_fee))
        .route("/api/vault/base-gas-estimate", get(crate::api::handlers::get_vault_base_gas_estimate))
        .route("/api/swaps/ledger", get(get_swaps_ledger))
        .route("/api/vault/withdraw", post(post_vault_withdraw))
        .route("/api/vault/withdraw-base", post(crate::api::handlers::post_vault_withdraw_base))
        .route("/api/vault/withdraw-pending-base", post(crate::api::handlers::post_vault_withdraw_pending_base))
        .route("/api/vault/withdraw-solana", post(crate::api::handlers::post_vault_withdraw_solana))
        .route("/api/vault/withdraw-pending-solana", post(crate::api::handlers::post_vault_withdraw_pending_solana))
        .route("/api/vault/export", get(get_vault_export))
        .route("/api/vault/secure_flag", post(crate::api::handlers::post_secure_flag))
        .route("/api/vault/accounts", get(crate::api::handlers::get_vault_accounts))
        .route("/api/vault/accounts/create", post(crate::api::handlers::post_create_account))
        .route("/api/vault/accounts/switch", post(crate::api::handlers::post_switch_account))
        .route("/api/vault/accounts/delete", post(crate::api::handlers::post_delete_account))
        .route("/api/vault/accounts/rename", post(crate::api::handlers::post_rename_account))
        .route("/api/vault/import_seed", post(crate::api::handlers::post_import_seed))
        .route("/api/vault/derive_preview", post(crate::api::handlers::post_derive_preview))
        .route("/api/swap/secret", get(crate::api::handlers::get_swap_secret))
        .route("/api/swap/base-status", get(crate::api::handlers::get_base_swap_status))
        .route("/api/swap/abort", post(crate::api::handlers::post_abort_swap))
        .route("/api/swap/release", post(crate::api::handlers::post_abort_swap))
        .route("/api/orderbook/create", post(crate::api::handlers::post_create_order))
        .route("/api/orderbook/import", post(crate::api::handlers::post_import_order))
        .route("/api/orderbook/cancel", post(crate::api::handlers::post_cancel_order))
        .route("/api/orderbook/match", post(crate::api::handlers::post_match_order))
        .route("/api/orderbook/take", post(crate::api::handlers::post_take_order))
        .route("/api/broadcast", post(crate::api::handlers::post_broadcast_tx))
        .route("/explorer/api/broadcast", post(crate::api::handlers::post_broadcast_tx))
        .route("/api/automation/logs", get(crate::api::handlers::get_automation_logs))
        .route("/api/open_browser", post(handle_open_browser_post))
        .route_layer(middleware::from_fn_with_state(state.clone(), require_auth));

    let bind_port: Option<u16> = state
        .config
        .bind_addr
        .trim()
        .rsplit_once(':')
        .and_then(|(_, p)| p.parse::<u16>().ok())
        .filter(|&p| p > 0);
    let cors = CorsLayer::new()
        .allow_origin(tower_http::cors::AllowOrigin::predicate(
            move |origin: &axum::http::HeaderValue, req_parts: &axum::http::request::Parts| {
                origin
                    .to_str()
                    .map(|origin_str| is_cors_origin_allowed(origin_str, &req_parts.headers, bind_port))
                    .unwrap_or(false)
            },
        ))
        .allow_methods(Any)
        .allow_headers(Any);

    let mut app = Router::new()
        .route("/api/ping", get(|| async { "pong" }))
        .route("/api/startup_status", get(handle_startup_status))
        .route("/favicon.ico", get(serve_favicon))
        .route("/", get(serve_index))
        .route("/css/variables.css", get(|| serve_css(CSS_VARIABLES)))
        .route("/css/header.css", get(|| serve_css(CSS_HEADER)))
        .route("/css/cards.css", get(|| serve_css(CSS_CARDS)))
        .route("/css/modals.css", get(|| serve_css(CSS_MODALS)))
        .route("/js/config.js", get(|| serve_js(JS_CONFIG)))
        .route("/js/socket.js", get(|| serve_js(JS_SOCKET)))
        .route("/js/orderbook.js", get(|| serve_js(JS_ORDERBOOK)))
        .route("/js/swap.js", get(|| serve_js(JS_SWAP)))
        .route("/js/vault.js", get(|| serve_js(JS_VAULT)))
        .route("/js/qrcode.min.js", get(|| serve_js(JS_QRCODE)))
        .route("/js/jsqr.min.js", get(|| serve_js(JS_JSQR)))
        .route("/js/app.js", get(|| serve_js(JS_APP)))
        .route("/ws", get(ws_handler))
        .route("/api/orderbook", get(crate::api::handlers::get_orderbook))
        .route("/api/mempool", get(get_mempool))
        .route("/api/tx/:txid", get(crate::api::handlers::get_tx_details))
        .route("/explorer", get(serve_explorer))
        .route("/explorer/", get(serve_explorer))
        .route("/explorer/favicon.ico", get(serve_favicon))
        .route("/explorer/css/variables.css", get(|| serve_css(CSS_VARIABLES)))
        .route("/explorer/css/header.css", get(|| serve_css(CSS_HEADER)))
        .route("/explorer/css/cards.css", get(|| serve_css(CSS_CARDS)))
        .route("/explorer/css/modals.css", get(|| serve_css(CSS_MODALS)))
        .route("/explorer/js/config.js", get(|| serve_js(JS_CONFIG)))
        .route("/explorer/js/explorer.js", get(|| serve_js(JS_EXPLORER)))
        .route("/explorer/api/stats", get(crate::api::handlers::get_explorer_stats))
        .route("/explorer/api/explorer/stats", get(crate::api::handlers::get_explorer_stats))
        .route("/explorer/api/search", get(crate::api::handlers::get_explorer_search))
        .route("/explorer/api/explorer/search", get(crate::api::handlers::get_explorer_search))
        .route("/explorer/api/blocks", get(crate::api::handlers::get_blocks))
        .route("/explorer/api/transactions", get(crate::api::handlers::get_transactions))
        .route("/explorer/api/block/:query", get(crate::api::handlers::get_block_details))
        .route("/explorer/api/tx/:txid", get(crate::api::handlers::get_tx_details))
        .route("/explorer/api/mempool", get(get_mempool))
        .route("/explorer/api/address/:address/utxos", get(crate::api::handlers::get_address_utxos))
        .route("/js/explorer.js", get(|| serve_js(JS_EXPLORER)))
        .route("/api/blocks", get(crate::api::handlers::get_blocks))
        .route("/api/transactions", get(crate::api::handlers::get_transactions))
        .route("/api/block/:query", get(crate::api::handlers::get_block_details))
        .route("/api/explorer/stats", get(crate::api::handlers::get_explorer_stats))
        .route("/api/explorer/search", get(crate::api::handlers::get_explorer_search))
        .route("/docs", get(serve_docs))
        .route("/docs/", get(serve_docs));

    for &(path, mime, bytes) in TRU_ICON_ASSETS {
        app = app.route(path, get(move || serve_binary_asset(mime, bytes)));
    }

    app.merge(protected_routes)
        .layer(middleware::from_fn(super::auth::require_loopback_host))
        .layer(cors)
        .layer(axum::extract::DefaultBodyLimit::max(2 * 1024 * 1024))
        .layer(tower_http::timeout::TimeoutLayer::new(std::time::Duration::from_secs(30)))
        .with_state(state)
}

async fn handle_open_browser_post(Json(payload): Json<OpenBrowserPayload>) -> impl IntoResponse {
    let url = payload.url.unwrap_or_default();
    let success = handle_open_url_request(&url);
    Json(serde_json::json!({
        "success": success,
        "url": url,
    }))
}

pub fn is_allowed_external_url(url: &str) -> bool {
    let Some(safe_url) = crate::android::sanitize_external_browser_url(url) else {
        return false;
    };

    // Strict whitelist of permitted explorer and RPC endpoints
    let allowed_domains = [
        "basescan.org",
        "sepolia.basescan.org",
        "solscan.io",
        "explorer.solana.com",
        "solana.fm",
        "solanabeach.io",
        "powgrid.xyz",
        "tru.powgrid.xyz",
        "tokenizedrealutility.com",
        "etherscan.io",
        "sepolia.etherscan.io",
        "mainnet.base.org",
        "sepolia.base.org",
        "base.drpc.org",
        "base.meowrpc.com",
        "1rpc.io",
        "base-rpc.publicnode.com",
        "base.llamarpc.com",
        "base-sepolia-rpc.publicnode.com",
        "gateway.tenderly.co",
        "base-sepolia.blockpi.network",
    ];

    if let Ok(parsed) = reqwest::Url::parse(&safe_url) {
        if parsed.scheme() != "https" {
            return false;
        }
        if let Some(host) = parsed.host_str() {
            let clean_host = host.trim_matches(|c| c == '[' || c == ']').to_ascii_lowercase();
            // Reject loopback hostnames and all raw IP literals (including 127.0.0.1, ::1, 0.0.0.0)
            if clean_host == "localhost"
                || clean_host.ends_with(".localhost")
                || clean_host.ends_with(".local")
                || clean_host.parse::<std::net::IpAddr>().is_ok()
            {
                return false;
            }
            return allowed_domains.iter().any(|d| {
                clean_host == *d || clean_host.ends_with(&format!(".{}", d))
            });
        }
    }
    false
}

pub fn handle_open_url_request(url: &str) -> bool {
    let Some(safe_url) = crate::android::sanitize_external_browser_url(url) else {
        tracing::warn!("[SECURITY] Blocked malformed external URL");
        return false;
    };
    if !is_allowed_external_url(&safe_url) {
        tracing::warn!("[SECURITY] Blocked attempt to open unwhitelisted URL: {}", safe_url);
        return false;
    }

    crate::android::open_browser_url(&safe_url)
}
