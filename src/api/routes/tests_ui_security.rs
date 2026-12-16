use futures_util::{SinkExt, StreamExt};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use tokio::net::TcpListener;
use tokio::sync::{broadcast, mpsc, Mutex, RwLock};
use tokio_tungstenite::tungstenite::Message;

use super::assets::{
    CSS_MODALS, HTML_CONTENT, JS_APP, JS_CONFIG, JS_EXPLORER, JS_ORDERBOOK, JS_SOCKET, JS_SWAP,
    JS_VAULT,
};
use super::{create_router, AppState};
use crate::chains::types::ChainId;
use crate::config::Config;
use crate::relay::client::RelayClientHandle;
use crate::relay::protocol::ClientMessage;
use crate::swap::engine::SwapEngine;
use crate::swap::orderbook::Orderbook;
use crate::tru_p2p::client::TruP2PNode;
use crate::tru_p2p::BlockScanner;
use crate::tui::TuiManager;
use crate::wallet::keystore::EncryptedVault;
use crate::wallet::vault::TruLiteClient;

type PendingMap = Arc<RwLock<HashMap<String, tokio::sync::oneshot::Sender<Result<(), String>>>>>;

fn build_ui_sec_state(prefix: &str) -> (AppState, PathBuf) {
    let temp_dir = std::env::temp_dir().join(format!("{}_{}", prefix, rand::random::<u64>()));
    let mut vault_raw = EncryptedVault::open(&temp_dir).expect("open vault");
    vault_raw.get_or_create_wallet().expect("init wallet");
    let vault = Arc::new(Mutex::new(vault_raw));
    let p2p = Arc::new(TruP2PNode::new(vec![]));
    let tru_client = Arc::new(TruLiteClient::new(p2p.clone(), vault.clone()));
    let orderbook = Arc::new(Orderbook::new());
    let tui = Arc::new(TuiManager::new(
        "TRUtest".into(),
        "0x00".into(),
        String::new(),
        "http://127.0.0.1:0".into(),
    ));
    let swap_engine = Arc::new(SwapEngine::new(
        vault.clone(),
        tru_client.clone(),
        orderbook.clone(),
        tui.clone(),
    ));
    let block_scanner = Arc::new(BlockScanner::new(p2p, orderbook.clone()));
    let (tx_events, _) = broadcast::channel(16);
    let (ui_events, _) = broadcast::channel(16);
    let (outbound_tx, _rx): (mpsc::Sender<ClientMessage>, _) = mpsc::channel(16);
    let pending_orders: PendingMap = Arc::new(RwLock::new(HashMap::new()));
    let relay_client = Arc::new(RelayClientHandle {
        outbound_tx,
        pending_orders,
        is_connected: Arc::new(AtomicBool::new(false)),
        relay_url: "ws://127.0.0.1:1".into(),
        backup_notify: Arc::new(tokio::sync::Notify::new()),
    });
    let (sol_tx, _) = broadcast::channel(16);
    let solana_watcher = Arc::new(crate::chains::solana::SolanaWatcher::new(
        ChainId::SolanaMainnet,
        "http://127.0.0.1:1".into(),
        "11111111111111111111111111111111".into(),
        "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v".into(),
        sol_tx,
    ));
    let state = AppState {
        config: Arc::new(Config::default()),
        session_token: hex::encode(rand::random::<[u8; 32]>()),
        launch_token: hex::encode(rand::random::<[u8; 16]>()),
        launch_token_consumed: Arc::new(AtomicBool::new(false)),
        orderbook,
        tru_client,
        tx_events,
        tui,
        vault,
        swap_engine,
        block_scanner,
        ui_events,
        relay_client,
        solana_watcher,
    };
    (state, temp_dir)
}

#[test]
fn test_ui_js_bundles_prevent_inline_onclick_xss_and_stale_tokens() {
    assert!(!JS_EXPLORER.contains("escapeHtml(") || JS_EXPLORER.contains("__explorerClickDelegated"));
    for forbidden in [
        "onclick=\"inspectTx('${escapeHtml",
        "onclick=\"copyToClipboard('${escapeHtml",
        "onclick=\"inspectBlock('${escapeHtml",
        "onclick=\"inspectAddress('${escapeHtml",
        "onclick=\"inspectBlock('${b.height",
        "onclick=\"inspectBlock('${prevHeight",
        "onclick=\"inspectBlock('${nextHeight",
        "href=\"javascript:void(0)\"",
    ] {
        assert!(
            !JS_EXPLORER.contains(forbidden),
            "JS_EXPLORER still contains unsafe inline handler: {}",
            forbidden
        );
    }
    for required in [
        "__explorerClickDelegated",
        "data-inspect-tx=\"${escapeHtml(",
        "data-inspect-block=\"${escapeHtml(",
        "data-inspect-address=\"${escapeHtml(",
        "data-copy-text=\"${escapeHtml(",
        "'/api/tx/' + encodeURIComponent(cleanTxid)",
        "'/api/block/' + encodeURIComponent(cleanQ)",
    ] {
        assert!(
            JS_EXPLORER.contains(required),
            "JS_EXPLORER missing delegated/encoded safeguard: {}",
            required
        );
    }

    for forbidden in [
        "onclick=\"openTruTxModal('${escapeHtml",
        "onclick=\"copyTxToClipboard('${escapeHtml",
        "onclick=\"copyTxToClipboard('${baseLockTx",
        "onclick=\"copyTxToClipboard('${truLockTx",
        "onclick=\"openAutomationAuditModal('${cleanHash",
        "copyToClipboard('${cleanHash}'",
    ] {
        assert!(
            !JS_ORDERBOOK.contains(forbidden),
            "JS_ORDERBOOK still contains unsafe inline handler: {}",
            forbidden
        );
    }
    assert!(JS_ORDERBOOK.contains("__truTxModalClickDelegated"));
    assert!(JS_ORDERBOOK.contains("data-copy-tx=\"${escapeHtml("));
    assert!(JS_ORDERBOOK.contains("data-open-tru-tx=\"${escapeHtml("));
    assert!(JS_ORDERBOOK.contains("data-audit-hash=\"${escapeHtml("));
    assert!(JS_ORDERBOOK.contains("rel=\"noopener noreferrer\""));

    let cancel_pos = JS_ORDERBOOK.find("sendSocketAction('cancel_order'").expect("cancelOrder action");
    let purge_pos = JS_ORDERBOOK[cancel_pos..].find("ordersMap.delete(k)");
    assert!(
        purge_pos.is_some(),
        "cancelOrder must wait for sendSocketAction('cancel_order') before mutating ordersMap"
    );

    assert!(
        !JS_APP.contains("urlParams.get('token') || urlParams.get('init_token')"),
        "JS_APP must never adopt ephemeral ?init_token= as sessionToken"
    );
    let server_check = JS_APP
        .find("if (window.SERVER_SESSION_TOKEN")
        .expect("SERVER_SESSION_TOKEN check");
    let url_if_check = JS_APP
        .find("else if (urlToken")
        .expect("urlToken fallback branch");
    assert!(server_check < url_if_check, "SERVER_SESSION_TOKEN must precede urlToken branch");

    for (name, bundle) in [
        ("JS_SOCKET", JS_SOCKET),
        ("JS_CONFIG", JS_CONFIG),
        ("JS_VAULT", JS_VAULT),
    ] {
        assert!(
            !bundle.contains("sessionToken || window.SERVER_SESSION_TOKEN"),
            "{} must prioritize window.SERVER_SESSION_TOKEN over stale sessionToken",
            name
        );
        assert!(
            !bundle.contains("window.sessionToken || window.SERVER_SESSION_TOKEN"),
            "{} must prioritize window.SERVER_SESSION_TOKEN over window.sessionToken",
            name
        );
    }
}

#[tokio::test]
async fn test_init_token_serves_session_token_and_ws_rejects_launch_token() {
    let (state, temp_dir) = build_ui_sec_state("ui_sec_tokens");
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local_addr");
    let router = create_router(state.clone());
    let srv = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            router.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });

    let client = reqwest::Client::builder().no_proxy().build().expect("client");

    // Wrong init_token must fail WITHOUT consuming the real single-use launch_token
    let wrong_html = client
        .get(format!("http://{}/?init_token=wrong_guess", addr))
        .send()
        .await
        .expect("GET wrong init_token")
        .text()
        .await
        .expect("wrong html");
    assert!(
        wrong_html.contains("window.SERVER_SESSION_TOKEN = \"\";"),
        "wrong init_token must receive empty session token"
    );

    // Headerless request without Sec-Fetch-* must receive 200 OK with empty session token
    let bare_res = client
        .get(format!("http://{}/", addr))
        .send()
        .await
        .expect("bare GET /");
    assert_eq!(bare_res.status(), reqwest::StatusCode::OK);
    let bare_html = bare_res.text().await.expect("bare text");
    assert!(
        bare_html.contains("window.SERVER_SESSION_TOKEN = \"\";"),
        "headerless loopback client must not harvest SERVER_SESSION_TOKEN"
    );

    // First valid init_token request succeeds and sets auth cookie
    let init_res = client
        .get(format!("http://{}/?init_token={}", addr, state.launch_token))
        .send()
        .await
        .expect("GET /?init_token=");
    let set_cookie = init_res
        .headers()
        .get(reqwest::header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    assert!(
        set_cookie.contains(&format!("truswap_auth={}", state.session_token)),
        "first init_token exchange must issue HttpOnly truswap_auth cookie"
    );
    let html = init_res.text().await.expect("html text");

    let expected_assign = format!("window.SERVER_SESSION_TOKEN = \"{}\";", state.session_token);
    assert!(
        html.contains(&expected_assign),
        "index must inject session_token when launch_token is valid"
    );
    assert!(
        !html.contains(&format!("window.SERVER_SESSION_TOKEN = \"{}\";", state.launch_token)),
        "index must never expose launch_token as SERVER_SESSION_TOKEN"
    );

    // Replaying the same init_token a second time (without cookie or Sec-Fetch-*) must fail
    let replay_html = client
        .get(format!("http://{}/?init_token={}", addr, state.launch_token))
        .send()
        .await
        .expect("replay GET /?init_token=")
        .text()
        .await
        .expect("replay text");
    assert!(
        replay_html.contains("window.SERVER_SESSION_TOKEN = \"\";"),
        "replayed single-use init_token must not re-issue session_token"
    );

    // [H-12] Spoofable Sec-Fetch-* navigation headers alone MUST NOT provision session_token
    let nav_resp = client
        .get(format!("http://{}/", addr))
        .header("sec-fetch-site", "none")
        .header("sec-fetch-mode", "navigate")
        .header("sec-fetch-dest", "document")
        .send()
        .await
        .expect("browser GET /");
    let nav_set_cookie = nav_resp
        .headers()
        .get(reqwest::header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let nav_html = nav_resp.text().await.expect("browser html");
    assert!(
        nav_html.contains("window.SERVER_SESSION_TOKEN = \"\";"),
        "GET / with only Sec-Fetch-* headers must NOT issue session_token"
    );
    assert!(
        !nav_set_cookie.contains("truswap_auth="),
        "GET / with only Sec-Fetch-* headers must NOT set truswap_auth cookie"
    );

    // [H-12] /explorer MUST NOT leak session_token even when authenticated via cookie/header
    let exp_html = client
        .get(format!("http://{}/explorer", addr))
        .header("x-session-token", state.session_token.as_str())
        .send()
        .await
        .expect("GET /explorer")
        .text()
        .await
        .expect("explorer html");
    assert!(
        !exp_html.contains(&state.session_token),
        "Public /explorer page must never embed session_token"
    );

    // Valid Truswap auth flow via existing session cookie MUST continue working seamlessly
    let authed_nav_html = client
        .get(format!("http://{}/", addr))
        .header(
            reqwest::header::COOKIE,
            format!("truswap_auth={}", state.session_token),
        )
        .send()
        .await
        .expect("cookie GET /")
        .text()
        .await
        .expect("cookie html");
    assert!(
        authed_nav_html.contains(&expected_assign),
        "browser refresh with valid truswap_auth cookie must remain authenticated"
    );

    let (mut ws_launch, _) = tokio_tungstenite::connect_async(format!(
        "ws://{}/ws?token={}",
        addr, state.launch_token
    ))
    .await
    .expect("ws upgrade");
    let _ = tokio::time::timeout(Duration::from_secs(2), ws_launch.next())
        .await
        .expect("init frame")
        .expect("ws ok");
    ws_launch
        .send(Message::Text(
            serde_json::json!({ "action": "auth", "token": state.launch_token })
                .to_string(),
        ))
        .await
        .expect("send launch auth");
    let launch_auth_resp = tokio::time::timeout(Duration::from_secs(2), ws_launch.next())
        .await
        .expect("resp timeout")
        .expect("ws msg")
        .expect("ws text");
    let launch_json: serde_json::Value =
        serde_json::from_str(launch_auth_resp.to_text().expect("text")).expect("json");
    assert_eq!(
        launch_json.pointer("/data/success").and_then(|v| v.as_bool()),
        Some(false),
        "/ws must reject ephemeral launch_token for WS auth: {}",
        launch_json
    );

    let (mut ws_session, _) = tokio_tungstenite::connect_async(format!(
        "ws://{}/ws?token={}",
        addr, state.session_token
    ))
    .await
    .expect("ws connect with SERVER_SESSION_TOKEN");
    let _ = tokio::time::timeout(Duration::from_secs(2), ws_session.next())
        .await
        .expect("init frame")
        .expect("ws ok");
    ws_session
        .send(Message::Text(r#"{"action":"req_automation_logs"}"#.into()))
        .await
        .expect("send req_automation_logs");
    let mut got_logs = false;
    for _ in 0..8 {
        let frame = tokio::time::timeout(Duration::from_secs(2), ws_session.next())
            .await
            .expect("frame timeout")
            .expect("frame")
            .expect("text ok");
        let v: serde_json::Value =
            serde_json::from_str(frame.to_text().expect("text")).expect("json");
        if v.get("type").and_then(|t| t.as_str()) == Some("automation_logs") {
            got_logs = true;
            break;
        }
    }
    assert!(got_logs, "/ws must authenticate session_token immediately");

    srv.abort();
    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
fn test_manual_swap_buttons_and_modal_removed_from_ui_assets() {
    let forbidden_symbols = [
        "depositBaseHtlcForBuy",
        "depositSolanaHtlcForBuy",
        "claimBaseHtlc",
        "claimSolanaHtlc",
        "claimTruHtlc",
        "executeHtlcUsdcLock",
        "openResumeSwapModal",
        "renderResumeSwapButtonHtml",
        "needsResumeSwapModal",
        "resume-swap-dialog",
        "resume-swap-submit-btn",
        "Manual Override",
        "Resume / Lock USDC",
    ];

    for (name, bundle) in [
        ("HTML_CONTENT", HTML_CONTENT),
        ("CSS_MODALS", CSS_MODALS),
        ("JS_ORDERBOOK", JS_ORDERBOOK),
        ("JS_SWAP", JS_SWAP),
    ] {
        for sym in forbidden_symbols {
            assert!(
                !bundle.contains(sym),
                "{} must not contain removed manual swap symbol '{}'",
                name,
                sym
            );
        }
    }
}

#[tokio::test]
async fn test_manual_swap_http_and_ws_endpoints_disabled() {
    let (state, temp_dir) = build_ui_sec_state("manual_swap_disabled");
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local_addr");
    let router = create_router(state.clone());
    let srv = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            router.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });

    let client = reqwest::Client::builder().no_proxy().build().expect("client");
    let removed_routes = [
        "/api/swap/lock-htlc",
        "/api/swap/claim-htlc",
        "/api/swap/claim-vault-htlc",
        "/api/swap/lock-base-htlc",
        "/api/swap/claim-base-htlc",
        "/api/swap/lock-solana-htlc",
        "/api/swap/claim-solana-htlc",
        "/api/swap/mark_claimed",
    ];
    for route in removed_routes {
        let res = client
            .post(format!("http://{}{}", addr, route))
            .bearer_auth(&state.session_token)
            .json(&serde_json::json!({}))
            .send()
            .await
            .expect("POST removed manual route");
        assert_eq!(
            res.status(),
            reqwest::StatusCode::NOT_FOUND,
            "removed manual swap route {} must return 404",
            route
        );
    }

    let (mut ws_session, _) = tokio_tungstenite::connect_async(format!(
        "ws://{}/ws?token={}",
        addr, state.session_token
    ))
    .await
    .expect("ws connect with SERVER_SESSION_TOKEN");
    let _ = tokio::time::timeout(Duration::from_secs(2), ws_session.next())
        .await
        .expect("init frame")
        .expect("ws ok");

    for action in [
        "lock_base_htlc",
        "claim_base_htlc",
        "lock_solana_htlc",
        "claim_solana_htlc",
        "claim_vault_htlc",
    ] {
        let req_id = format!("req_{}", action);
        ws_session
            .send(Message::Text(
                serde_json::json!({ "action": action, "req_id": req_id })
                    .to_string(),
            ))
            .await
            .expect("send manual WS action");

        let mut matched = None;
        for _ in 0..16 {
            let frame = tokio::time::timeout(Duration::from_secs(2), ws_session.next())
                .await
                .expect("frame timeout")
                .expect("ws msg")
                .expect("ws ok");
            if let Message::Text(text) = frame {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
                    if v.get("type").and_then(|t| t.as_str()) == Some("action_result")
                        && v.pointer("/data/action").and_then(|a| a.as_str()) == Some(action)
                    {
                        matched = Some(v);
                        break;
                    }
                }
            }
        }
        let v = matched.expect("expected WS response for disabled manual action");
        assert_eq!(
            v.pointer("/data/success").and_then(|b| b.as_bool()),
            Some(false),
            "WS action {} must be disabled: {}",
            action,
            v
        );
        let err_msg = v
            .pointer("/data/error")
            .and_then(|e| e.as_str())
            .unwrap_or("");
        assert!(
            err_msg.contains("MANUAL_SWAP_DISABLED"),
            "WS action {} must return MANUAL_SWAP_DISABLED, got '{}'",
            action,
            err_msg
        );
    }

    srv.abort();
    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
fn test_tracker_card_defines_target_swap_id_before_use() {
    assert!(
        JS_ORDERBOOK.contains("const targetSwapId ="),
        "JS_ORDERBOOK renderTrackerCard must declare targetSwapId before referencing it"
    );
}

#[tokio::test]
async fn test_fee_endpoints_require_auth_and_non_loopback_host_rejected() {
    let (state, temp_dir) = build_ui_sec_state("host_and_fee_auth");
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("local_addr");
    let router = create_router(state.clone());
    let srv = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            router.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });

    let client = reqwest::Client::builder().no_proxy().build().expect("client");

    for path in ["/api/vault/estimate-fee", "/api/vault/base-gas-estimate"] {
        let unauth = client
            .get(format!("http://{}{}", addr, path))
            .send()
            .await
            .expect("GET fee endpoint unauth");
        assert_eq!(
            unauth.status(),
            reqwest::StatusCode::UNAUTHORIZED,
            "{} must require auth token",
            path
        );
    }

    let fee_auth = client
        .get(format!("http://{}/api/vault/estimate-fee", addr))
        .bearer_auth(&state.session_token)
        .send()
        .await
        .expect("GET estimate-fee auth");
    assert_eq!(fee_auth.status(), reqwest::StatusCode::OK);

    // DNS rebinding simulation: valid loopback TCP connection carrying non-loopback Host header
    for path in ["/api/ping", "/"] {
        let rebound = client
            .get(format!("http://{}{}", addr, path))
            .header(reqwest::header::HOST, format!("evil.attacker.com:{}", addr.port()))
            .send()
            .await
            .expect("DNS rebinding host header request");
        assert_eq!(
            rebound.status(),
            reqwest::StatusCode::FORBIDDEN,
            "Non-loopback Host header must be rejected on {}",
            path
        );
    }

    srv.abort();
    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
fn test_allowed_external_links_include_tokenizedrealutility() {
    assert!(super::is_allowed_external_url("https://tokenizedrealutility.com"));
    assert!(super::is_allowed_external_url("https://tru.powgrid.xyz/explorer"));
    assert!(super::is_allowed_external_url("https://basescan.org/tx/0xabc123"));
    assert!(!super::is_allowed_external_url("http://basescan.org/tx/0xabc123"));
    assert!(!super::is_allowed_external_url("https://evil.example.com"));
    assert!(!super::is_allowed_external_url("https://evil.com@basescan.org/"));
    assert!(!super::is_allowed_external_url("https://basescan.org/tx/0x1 & calc.exe"));
    assert!(!super::is_allowed_external_url("https://basescan.org/tx/0x1\""));
    assert!(!super::is_allowed_external_url("https://basescan.org/tx/0x1\\foo"));
    assert!(!super::is_allowed_external_url("http://127.0.0.1:8899"));
    assert!(!super::is_allowed_external_url("https://[::1]:8899/"));
    assert!(crate::android::sanitize_external_browser_url("https://basescan.org/tx/1\n&calc").is_none());
    assert!(crate::android::sanitize_external_browser_url("javascript:alert(1)").is_none());
}

#[tokio::test]
async fn test_actions_vault_accepts_authenticated_ws_session_without_inline_token() {
    let (state, temp_dir) = build_ui_sec_state("truswap_ws_vault_is_auth");
    let (tx, mut rx) = mpsc::channel(8);
    let unauth_req = serde_json::json!({ "action": "req_create_account" });
    let empty_payload = serde_json::json!({});

    assert!(
        crate::api::websocket::actions_vault::handle_vault_action(
            "req_create_account",
            "1",
            &unauth_req,
            &empty_payload,
            &state,
            &tx,
            false,
        )
        .await
    );
    let msg1: serde_json::Value = serde_json::from_str(&rx.recv().await.unwrap()).unwrap();
    assert_eq!(msg1["type"], "account_created");
    assert_eq!(msg1["data"]["success"], false);

    assert!(
        crate::api::websocket::actions_vault::handle_vault_action(
            "req_create_account",
            "2",
            &unauth_req,
            &empty_payload,
            &state,
            &tx,
            true,
        )
        .await
    );
    let msg2: serde_json::Value = serde_json::from_str(&rx.recv().await.unwrap()).unwrap();
    assert_eq!(msg2["type"], "account_created");
    assert_eq!(msg2["data"]["success"], true);

    let _ = std::fs::remove_dir_all(&temp_dir);
}
