use axum::{
    extract::{Query, State},
    http::{HeaderMap, Uri},
    response::Response,
};

use super::types::{AppState, AuthQuery};

pub const HTML_CONTENT: &str = concat!(
    include_str!("../../ui/index/head.html"),
    include_str!("../../ui/index/wallets.html"),
    include_str!("../../ui/index/solana_wallet.html"),
    include_str!("../../ui/index/exchange.html"),
    include_str!("../../ui/index/modal_tru_vault.html"),
    include_str!("../../ui/index/modal_base_vault.html"),
    include_str!("../../ui/index/modal_solana_vault.html"),
    include_str!("../../ui/index/modal_trade.html"),
    include_str!("../../ui/index/modal_security.html"),
    include_str!("../../ui/index/footer.html")
);
pub const EXPLORER_HTML: &str = concat!(
    include_str!("../../ui/explorer/head.html"),
    include_str!("../../ui/explorer/style_hero.css"),
    include_str!("../../ui/explorer/style_feeds.css"),
    include_str!("../../ui/explorer/style_details.css"),
    include_str!("../../ui/explorer/body.html")
);
pub const DOCS_HTML: &str = concat!(
    include_str!("../../ui/docs/head.html"),
    include_str!("../../ui/docs/style_theme.css"),
    include_str!("../../ui/docs/style_layout.css"),
    include_str!("../../ui/docs/style_sidebar.css"),
    include_str!("../../ui/docs/style_content.css"),
    include_str!("../../ui/docs/style_code.css"),
    include_str!("../../ui/docs/style_responsive.css"),
    include_str!("../../ui/docs/body.html"),
    include_str!("../../ui/docs/chapters_data.js"),
    include_str!("../../ui/docs/reader.js"),
    include_str!("../../ui/docs/tail.html")
);
pub const CSS_VARIABLES: &str = include_str!("../../ui/css/variables.css");
pub const CSS_HEADER: &str = concat!(
    include_str!("../../ui/css/header/base.css"),
    "\n",
    include_str!("../../ui/css/header/telemetry.css"),
    "\n",
    include_str!("../../ui/css/header/navigation.css")
);
pub const CSS_CARDS: &str = concat!(
    include_str!("../../ui/css/cards/vault_grid.css"),
    include_str!("../../ui/css/cards/vault_balances.css"),
    include_str!("../../ui/css/cards/order_form.css"),
    include_str!("../../ui/css/cards/order_presets.css"),
    include_str!("../../ui/css/cards/orderbook_card.css"),
    include_str!("../../ui/css/cards/orderbook_depth.css"),
    include_str!("../../ui/css/cards/orderbook_actions.css"),
    include_str!("../../ui/css/cards/history_tabs.css"),
    include_str!("../../ui/css/cards/history_cards.css"),
    include_str!("../../ui/css/cards/history_details.css"),
    include_str!("../../ui/css/cards/tracker_panel.css"),
    include_str!("../../ui/css/cards/tracker_deals.css"),
    include_str!("../../ui/css/cards/mempool_table.css"),
    include_str!("../../ui/css/cards/telemetry_bar.css"),
    include_str!("../../ui/css/cards/security_cockpit.css"),
    include_str!("../../ui/css/cards/responsive_desktop.css"),
    include_str!("../../ui/css/cards/responsive_mobile.css")
);
pub const CSS_MODALS: &str = concat!(
    include_str!("../../ui/css/modals/vault_tabs.css"),
    include_str!("../../ui/css/modals/deposit_tab.css"),
    include_str!("../../ui/css/modals/withdraw_tab.css"),
    include_str!("../../ui/css/modals/export_keys.css"),
    include_str!("../../ui/css/modals/trade_overlay.css"),
    include_str!("../../ui/css/modals/order_details.css"),
    include_str!("../../ui/css/modals/audit_modal.css"),
    include_str!("../../ui/css/modals/audit_timeline.css"),
    include_str!("../../ui/css/modals/audit_console.css"),
    include_str!("../../ui/css/modals/qr_scanner.css"),
    include_str!("../../ui/css/modals/mini_dialogs.css"),
    include_str!("../../ui/css/modals/account_manager.css"),
    include_str!("../../ui/css/modals/import_seed.css")
);

pub const JS_CONFIG: &str = concat!(
    include_str!("../../ui/js/config/state.js"),
    "\n",
    include_str!("../../ui/js/config/networks.js"),
    "\n",
    include_str!("../../ui/js/config/modal.js"),
    "\n",
    include_str!("../../ui/js/config/utils.js")
);
pub const JS_SOCKET: &str = concat!(
    include_str!("../../ui/js/socket/handlers_vault.js"),
    "\n",
    include_str!("../../ui/js/socket/handlers_market.js"),
    "\n",
    include_str!("../../ui/js/socket/client.js")
);
pub const JS_ORDERBOOK: &str = concat!(
    include_str!("../../ui/js/orderbook/helpers.js"),
    "\n",
    include_str!("../../ui/js/orderbook/table_headers.js"),
    "\n",
    include_str!("../../ui/js/orderbook/orderbook_render.js"),
    "\n",
    include_str!("../../ui/js/orderbook/history_card_active.js"),
    "\n",
    include_str!("../../ui/js/orderbook/history_card_settled.js"),
    "\n",
    include_str!("../../ui/js/orderbook/history_ledger.js"),
    "\n",
    include_str!("../../ui/js/orderbook/tracker_card.js"),
    "\n",
    include_str!("../../ui/js/orderbook/tracker.js"),
    "\n",
    include_str!("../../ui/js/orderbook/tx_modal.js"),
    "\n",
    include_str!("../../ui/js/orderbook/views_filter.js"),
    "\n",
    include_str!("../../ui/js/orderbook/reactive_state.js"),
    "\n",
    include_str!("../../ui/js/orderbook/audit_logs.js"),
    "\n",
    include_str!("../../ui/js/orderbook/audit_modal.js"),
    "\n",
    include_str!("../../ui/js/orderbook/audit_timeline.js"),
    "\n",
    include_str!("../../ui/js/orderbook/audit_console.js")
);
pub const JS_SWAP: &str = concat!(
    include_str!("../../ui/js/swap/form.js"),
    "\n",
    include_str!("../../ui/js/swap/order_entry.js"),
    "\n",
    include_str!("../../ui/js/swap/take_order.js"),
    "\n",
    include_str!("../../ui/js/swap/settlement.js")
);
pub const JS_VAULT: &str = concat!(
    include_str!("../../ui/js/vault/tru_status.js"),
    "\n",
    include_str!("../../ui/js/vault/tru_utxo.js"),
    "\n",
    include_str!("../../ui/js/vault/tru_export.js"),
    "\n",
    include_str!("../../ui/js/vault/tru_fee.js"),
    "\n",
    include_str!("../../ui/js/vault/tru_withdraw.js"),
    "\n",
    include_str!("../../ui/js/vault/base_vault.js"),
    "\n",
    include_str!("../../ui/js/vault/base_withdraw.js"),
    "\n",
    include_str!("../../ui/js/vault/base_export.js"),
    "\n",
    include_str!("../../ui/js/vault/solana_vault.js"),
    "\n",
    include_str!("../../ui/js/vault/solana_withdraw.js"),
    "\n",
    include_str!("../../ui/js/vault/solana_export.js"),
    "\n",
    include_str!("../../ui/js/vault/qr_utils.js"),
    "\n",
    include_str!("../../ui/js/vault/qr_camera.js"),
    "\n",
    include_str!("../../ui/js/vault/qr_modal.js"),
    "\n",
    include_str!("../../ui/js/vault/account_import.js"),
    "\n",
    include_str!("../../ui/js/vault/account_list.js"),
    "\n",
    include_str!("../../ui/js/vault/account_actions.js"),
    "\n",
    include_str!("../../ui/js/vault/account_import_submit.js"),
    "\n",
    include_str!("../../ui/js/vault/account_delete.js"),
    "\n",
    include_str!("../../ui/js/vault/security_cockpit.js")
);
pub const JS_APP: &str = concat!(
    include_str!("../../ui/js/app/init.js"),
    "\n",
    include_str!("../../ui/js/app/nav.js")
);
pub const JS_QRCODE: &str = include_str!("../../ui/js/qrcode.min.js");
pub const JS_JSQR: &str = include_str!("../../ui/js/jsqr.min.js");
pub const FAVICON_ICO: &[u8] = include_bytes!("../../ui/favicon.ico");
pub const TRU_ICON_48_AVIF: &[u8] = include_bytes!("../../ui/images/tru-icon-48.avif");
pub const TRU_ICON_128_AVIF: &[u8] = include_bytes!("../../ui/images/tru-icon-128.avif");
pub const TRU_ICON_48_WEBP: &[u8] = include_bytes!("../../ui/images/tru-icon-48.webp");
pub const TRU_ICON_128_WEBP: &[u8] = include_bytes!("../../ui/images/tru-icon-128.webp");
pub const TRU_ICON_48_PNG: &[u8] = include_bytes!("../../ui/images/tru-icon-48.png");
pub const TRU_ICON_128_PNG: &[u8] = include_bytes!("../../ui/images/tru-icon-128.png");

/// Official TRU logo image variants served over strict same-origin binary endpoints.
pub const TRU_ICON_ASSETS: &[(&str, &str, &[u8])] = &[
    ("/images/tru-icon-48.avif", "image/avif", TRU_ICON_48_AVIF),
    ("/images/tru-icon-128.avif", "image/avif", TRU_ICON_128_AVIF),
    ("/images/tru-icon-48.webp", "image/webp", TRU_ICON_48_WEBP),
    ("/images/tru-icon-128.webp", "image/webp", TRU_ICON_128_WEBP),
    ("/images/tru-icon-48.png", "image/png", TRU_ICON_48_PNG),
    ("/images/tru-icon-128.png", "image/png", TRU_ICON_128_PNG),
];

pub const JS_EXPLORER: &str = concat!(
    include_str!("../../ui/js/explorer/utils.js"),
    "\n",
    include_str!("../../ui/js/explorer/tx_view.js"),
    "\n",
    include_str!("../../ui/js/explorer/block_view.js"),
    "\n",
    include_str!("../../ui/js/explorer/address_view.js"),
    "\n",
    include_str!("../../ui/js/explorer/mempool_search.js"),
    "\n",
    include_str!("../../ui/js/explorer/feeds.js"),
    "\n",
    include_str!("../../ui/js/explorer/telemetry.js")
);

pub async fn serve_binary_asset(content_type: &'static str, bytes: &'static [u8]) -> Response {
    super::security_headers::build_binary_asset_response(
        content_type,
        "public, max-age=86400",
        bytes,
    )
}

pub async fn serve_favicon() -> Response {
    serve_binary_asset("image/x-icon", FAVICON_ICO).await
}

pub async fn serve_css(content: &'static str) -> Response {
    super::security_headers::build_static_asset_response("text/css; charset=utf-8", content)
}

pub async fn serve_js(content: &'static str) -> Response {
    super::security_headers::build_static_asset_response(
        "application/javascript; charset=utf-8",
        content,
    )
}

pub async fn serve_index(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: Uri,
    Query(query): Query<AuthQuery>,
    _connect_info: Option<axum::extract::ConnectInfo<std::net::SocketAddr>>,
) -> Response {
    let is_auth = !state.session_token.is_empty()
        && (super::auth::verify_token_from_request(&headers, &uri, &state.session_token)
            || super::auth::try_consume_launch_token(&state, query.init_token.as_deref()));
    let token = if is_auth { &state.session_token } else { "" };
    let html = HTML_CONTENT.replace(
        "let sessionToken = \"\";",
        &format!("let sessionToken = \"{}\";\n    window.SERVER_SESSION_TOKEN = \"{}\";", token, token),
    );
    super::security_headers::build_index_html_response(html, &state.session_token, is_auth)
}

/// Applies relay-only CSS overrides and DOM marker so market navigation stays hidden only in `--relay` mode.
pub fn apply_relay_explorer_overrides(html: String) -> String {
    const RELAY_HIDE_STYLE: &str = "<style>\
        body[data-relay=\"true\"] #header-swap-market-btn, \
        body[data-relay=\"true\"] #footer-book-dot, \
        body[data-relay=\"true\"] #footer-book-link, \
        body[data-relay=\"true\"] .swap-market-btn, \
        body[data-relay=\"true\"] #mobile-bottom-nav, \
        body[data-relay=\"true\"] .mobile-bottom-nav, \
        body[data-relay=\"true\"] nav.mobile-bottom-nav { display: none !important; } \
        body[data-relay=\"true\"] { padding-bottom: 0 !important; } \
        @media (max-width: 768px) { body[data-relay=\"true\"] .toast-msg.explorer-toast { inset: auto 16px 20px 16px; } }\
        </style></head>";
    html.replace("</head>", RELAY_HIDE_STYLE)
        .replace("<body>", "<body data-relay=\"true\">")
}

pub async fn serve_explorer(
    State(state): State<AppState>,
) -> Response {
    let nonce = super::security_headers::generate_csp_nonce();
    let html = EXPLORER_HTML
        .replace(super::security_headers::CSP_NONCE_PLACEHOLDER, &nonce)
        .replace(
            "let sessionToken = \"\";",
            "let sessionToken = \"\";\n    window.SERVER_SESSION_TOKEN = \"\";",
        )
        .replace("href=\"/css/", "href=\"/explorer/css/")
        .replace("src=\"/js/", "src=\"/explorer/js/");
    let html = if state.config.is_relay {
        apply_relay_explorer_overrides(html)
    } else {
        html
    };
    super::security_headers::build_strict_html_response(html, &nonce, None)
}

pub async fn serve_docs() -> Response {
    let nonce = super::security_headers::generate_csp_nonce();
    let html = DOCS_HTML.replacen(super::security_headers::CSP_NONCE_PLACEHOLDER, &nonce, 1);
    super::security_headers::build_strict_html_response(html, &nonce, None)
}
