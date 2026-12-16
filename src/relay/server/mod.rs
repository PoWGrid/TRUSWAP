pub mod backup;
pub mod cancel;
pub mod explorer;
pub mod heartbeat;
pub mod submit;
pub mod take;
pub mod types;
pub mod ws;
mod ws_ip;

#[cfg(test)]
mod tests;

pub use backup::{handle_fetch_swap_backups, handle_upsert_swap_backup};
pub use cancel::handle_cancel_order;
pub use explorer::*;
pub use submit::handle_submit_order;
pub use take::handle_take_order;
pub use types::*;
pub use ws::*;

use axum::routing::get;
use axum::Router;

use crate::api::routes::{
    CSS_CARDS, CSS_HEADER, CSS_MODALS, CSS_VARIABLES,
    JS_CONFIG, JS_EXPLORER,
};

/// Creates the Axum router for the TRUSwap Relay service
pub fn create_relay_router(ctx: RelayServerContext) -> Router {
    let ob = ctx.orderbook.clone();
    let bs = ctx.block_scanner.clone();
    tokio::spawn(async move {
        ob.set_block_scanner(bs).await;
    });

    let http_routes = Router::new()
        .route("/favicon.ico", get(crate::api::routes::serve_favicon))
        // Health
        .route("/orderbook/health", get(ws::health_handler))
        .route("/health", get(ws::health_handler))
        // Post-Quantum Explorer UI & Assets
        .route("/explorer", get(explorer::serve_relay_explorer))
        .route("/explorer/", get(explorer::serve_relay_explorer))
        .route("/explorer/favicon.ico", get(crate::api::routes::serve_favicon))
        .route("/explorer/css/variables.css", get(|| explorer::serve_relay_css(CSS_VARIABLES)))
        .route("/explorer/css/header.css", get(|| explorer::serve_relay_css(CSS_HEADER)))
        .route("/explorer/css/cards.css", get(|| explorer::serve_relay_css(CSS_CARDS)))
        .route("/explorer/css/modals.css", get(|| explorer::serve_relay_css(CSS_MODALS)))
        .route("/explorer/js/config.js", get(|| explorer::serve_relay_js(JS_CONFIG)))
        .route("/explorer/js/explorer.js", get(|| explorer::serve_relay_js(JS_EXPLORER)))
        .route("/css/variables.css", get(|| explorer::serve_relay_css(CSS_VARIABLES)))
        .route("/css/header.css", get(|| explorer::serve_relay_css(CSS_HEADER)))
        .route("/css/cards.css", get(|| explorer::serve_relay_css(CSS_CARDS)))
        .route("/css/modals.css", get(|| explorer::serve_relay_css(CSS_MODALS)))
        .route("/js/config.js", get(|| explorer::serve_relay_js(JS_CONFIG)))
        .route("/js/explorer.js", get(|| explorer::serve_relay_js(JS_EXPLORER)))
        // Scoped Explorer APIs
        .route("/explorer/api/stats", get(explorer::explorer_stats_handler))
        .route("/explorer/api/explorer/stats", get(explorer::explorer_stats_handler))
        .route("/explorer/api/search", get(explorer::explorer_search_handler))
        .route("/explorer/api/explorer/search", get(explorer::explorer_search_handler))
        .route("/explorer/api/blocks", get(explorer::explorer_blocks_handler))
        .route("/explorer/api/chain/blocks", get(explorer::explorer_chain_blocks_http_handler))
        .route("/explorer/api/transactions", get(explorer::explorer_transactions_handler))
        .route("/explorer/api/block/:query", get(explorer::explorer_block_details_handler))
        .route("/explorer/api/tx/:txid", get(explorer::explorer_tx_details_handler))
        .route("/explorer/api/mempool", get(explorer::explorer_mempool_handler))
        // Unscoped Fallback Explorer APIs
        .route("/api/explorer/stats", get(explorer::explorer_stats_handler))
        .route("/api/explorer/search", get(explorer::explorer_search_handler))
        .route("/api/blocks", get(explorer::explorer_blocks_handler))
        .route("/api/chain/blocks", get(explorer::explorer_chain_blocks_http_handler))
        .route("/api/transactions", get(explorer::explorer_transactions_handler))
        .route("/api/block/:query", get(explorer::explorer_block_details_handler))
        .route("/api/tx/:txid", get(explorer::explorer_tx_details_handler))
        .route("/api/mempool", get(explorer::explorer_mempool_handler))
        .layer(tower_http::timeout::TimeoutLayer::new(
            std::time::Duration::from_secs(15),
        ));

    Router::new()
        // Long-lived WebSocket Orderbook (excluded from HTTP TimeoutLayer)
        .route("/orderbook", get(ws::ws_orderbook_handler))
        .merge(http_routes)
        .with_state(ctx)
}

