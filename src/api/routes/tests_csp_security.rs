use std::future::IntoFuture;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use axum::body::to_bytes;
use axum::http::header::HeaderMap;
use axum::http::StatusCode;
use tokio::net::TcpListener;
use tokio::sync::{broadcast, mpsc, Mutex};

use super::assets::{
    serve_css, serve_docs, serve_js, DOCS_HTML, EXPLORER_HTML, HTML_CONTENT, JS_CONFIG,
    JS_EXPLORER, TRU_ICON_ASSETS,
};
use super::{create_router, AppState};
use crate::chains::types::ChainId;
use crate::config::Config;
use crate::relay::client::RelayClientHandle;
use crate::relay::server::{serve_relay_css, serve_relay_explorer, serve_relay_js};
use crate::swap::engine::SwapEngine;
use crate::swap::orderbook::Orderbook;
use crate::tru_p2p::client::TruP2PNode;
use crate::tru_p2p::BlockScanner;
use crate::tui::TuiManager;
use crate::wallet::keystore::EncryptedVault;
use crate::wallet::vault::TruLiteClient;

fn build_csp_test_state(prefix: &str) -> (AppState, PathBuf) {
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
    let (outbound_tx, _rx) = mpsc::channel(16);
    let relay_client = Arc::new(RelayClientHandle::new_stub("ws://127.0.0.1:1", outbound_tx, false));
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

fn extract_nonce_from_csp(csp: &str) -> String {
    let prefix = "script-src 'nonce-";
    let idx = csp.find(prefix).expect("CSP must include script-src nonce");
    let rest = &csp[idx + prefix.len()..];
    let end = rest.find('\'').expect("CSP nonce closing quote");
    rest[..end].to_string()
}

fn assert_common_html_headers(headers: &HeaderMap, expected_camera: &str) {
    assert_eq!(headers.get("x-frame-options").unwrap(), "DENY");
    assert_eq!(headers.get("x-content-type-options").unwrap(), "nosniff");
    assert_eq!(headers.get("referrer-policy").unwrap(), "no-referrer");
    assert_eq!(
        headers.get("cross-origin-opener-policy").unwrap(),
        "same-origin-allow-popups"
    );
    assert_eq!(
        headers.get("cross-origin-resource-policy").unwrap(),
        "same-origin"
    );
    let pp = headers
        .get("permissions-policy")
        .and_then(|v| v.to_str().ok())
        .unwrap();
    assert!(pp.contains(expected_camera), "Missing camera policy: {}", pp);
    let csp = headers
        .get("content-security-policy")
        .and_then(|v| v.to_str().ok())
        .unwrap();
    assert!(csp.contains("base-uri 'none'"), "CSP must set base-uri 'none': {}", csp);
    assert!(csp.contains("object-src 'none'"));
    assert!(csp.contains("frame-ancestors 'none'"));
    assert!(csp.contains("form-action 'self'"));
}

#[test]
fn test_explorer_and_docs_contain_zero_inline_event_handlers() {
    for attr in [
        "onclick=",
        "onsubmit=",
        "oninput=",
        "onchange=",
        "onmouseover=",
        "onmouseout=",
        "onload=",
        "onerror=",
    ] {
        assert!(!EXPLORER_HTML.contains(attr), "EXPLORER_HTML must not contain {}", attr);
        assert!(!JS_EXPLORER.contains(attr), "JS_EXPLORER must not contain {}", attr);
        assert!(!DOCS_HTML.contains(attr), "DOCS_HTML must not contain {}", attr);
        assert!(
            !HTML_CONTENT.contains("onclick=\"_onMiniModal"),
            "Index mini modal still uses inline onclick"
        );
    }
    assert!(JS_CONFIG.contains("initMiniModalHandlers"));
}

#[tokio::test]
async fn test_relay_explorer_sets_strict_nonce_csp_and_companion_headers() {
    let r1 = serve_relay_explorer().await;
    let r2 = serve_relay_explorer().await;
    assert_eq!(r1.status(), StatusCode::OK);
    assert_common_html_headers(r1.headers(), "camera=()");

    let csp1 = r1.headers().get("content-security-policy").unwrap().to_str().unwrap().to_string();
    let csp2 = r2.headers().get("content-security-policy").unwrap().to_str().unwrap().to_string();
    let n1 = extract_nonce_from_csp(&csp1);
    let n2 = extract_nonce_from_csp(&csp2);
    assert_ne!(n1, n2, "Each response must emit a unique CSP nonce");
    assert!(csp1.contains("'strict-dynamic' 'report-sample'"));
    let script_directive = csp1.split(';').find(|d| d.trim().starts_with("script-src")).unwrap();
    assert!(
        !script_directive.contains("'unsafe-inline'"),
        "script-src must disallow unsafe-inline: {}",
        csp1
    );

    let body = String::from_utf8(to_bytes(r1.into_body(), 2 * 1024 * 1024).await.unwrap().to_vec()).unwrap();
    assert!(!body.contains("__CSP_NONCE__"), "All nonce placeholders must be replaced");
    let expected_tag = format!("<script nonce=\"{}\"", n1);
    assert_eq!(body.matches(&expected_tag).count(), 3, "All 3 explorer scripts must receive request nonce");
    assert!(body.contains("<body data-relay=\"true\">"), "Relay explorer must mark data-relay=\"true\"");
    assert!(body.contains("body[data-relay=\"true\"] #mobile-bottom-nav"), "Relay explorer must scope bottom-nav hiding to data-relay");
}

#[tokio::test]
async fn test_local_routes_docs_explorer_index_and_static_headers() {
    let docs1 = serve_docs().await;
    let docs2 = serve_docs().await;
    assert_common_html_headers(docs1.headers(), "camera=()");
    let dcsp1 = docs1.headers().get("content-security-policy").unwrap().to_str().unwrap().to_string();
    let dcsp2 = docs2.headers().get("content-security-policy").unwrap().to_str().unwrap().to_string();
    let dn1 = extract_nonce_from_csp(&dcsp1);
    assert_ne!(dn1, extract_nonce_from_csp(&dcsp2));
    let docs_body = String::from_utf8(to_bytes(docs1.into_body(), 2 * 1024 * 1024).await.unwrap().to_vec()).unwrap();
    assert!(!docs_body.contains("__CSP_NONCE__"));
    assert_eq!(docs_body.matches(&format!("<script nonce=\"{}\">", dn1)).count(), 1);

    let (state, temp_dir) = build_csp_test_state("truswap_csp_test");
    let app = create_router(state);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(axum::serve(listener, app).into_future());
    let base = format!("http://{}", addr);
    let client = reqwest::Client::builder().no_proxy().build().unwrap();

    let idx_res = client.get(format!("{}/", base)).send().await.unwrap();
    assert_eq!(idx_res.status(), reqwest::StatusCode::OK);
    assert_common_html_headers(idx_res.headers(), "camera=(self)");
    let idx_body = idx_res.text().await.unwrap();
    assert!(idx_body.contains("class=\"tru-logo-coin\""));
    assert!(idx_body.contains("/images/tru-icon-48.avif"));
    assert!(idx_body.contains("/images/tru-icon-48.png"));
    assert!(!HTML_CONTENT.contains("M16 21V5"));

    for &(path, mime, expected_bytes) in TRU_ICON_ASSETS {
        let icon_res = client.get(format!("{}{}", base, path)).send().await.unwrap();
        assert_eq!(icon_res.status(), reqwest::StatusCode::OK, "failed route {}", path);
        assert_eq!(icon_res.headers().get("content-type").unwrap(), mime);
        assert_eq!(icon_res.headers().get("x-content-type-options").unwrap(), "nosniff");
        assert_eq!(
            icon_res.headers().get("cross-origin-resource-policy").unwrap(),
            "same-origin"
        );
        assert_eq!(icon_res.bytes().await.unwrap().as_ref(), expected_bytes);
    }

    let fav_res = client.get(format!("{}/favicon.ico", base)).send().await.unwrap();
    assert_eq!(fav_res.status(), reqwest::StatusCode::OK);
    assert_eq!(fav_res.headers().get("content-type").unwrap(), "image/x-icon");
    assert_eq!(fav_res.headers().get("x-content-type-options").unwrap(), "nosniff");
    assert!(!fav_res.bytes().await.unwrap().is_empty());

    let exp_fav_res = client.get(format!("{}/explorer/favicon.ico", base)).send().await.unwrap();
    assert_eq!(exp_fav_res.status(), reqwest::StatusCode::OK);
    assert_eq!(exp_fav_res.headers().get("content-type").unwrap(), "image/x-icon");
    assert!(!exp_fav_res.bytes().await.unwrap().is_empty());

    let relay_exp = serve_relay_explorer().await;
    assert_eq!(relay_exp.status(), StatusCode::OK);
    let relay_exp_html = String::from_utf8(
        axum::body::to_bytes(relay_exp.into_body(), 1024 * 1024).await.unwrap().to_vec(),
    )
    .unwrap();
    assert!(relay_exp_html.contains("href=\"/explorer/favicon.ico\""));

    let exp_res = client.get(format!("{}/explorer", base)).send().await.unwrap();
    assert_eq!(exp_res.status(), reqwest::StatusCode::OK);
    assert_common_html_headers(exp_res.headers(), "camera=()");
    let ecsp = exp_res.headers().get("content-security-policy").unwrap().to_str().unwrap().to_string();
    let en = extract_nonce_from_csp(&ecsp);
    let ebody = exp_res.text().await.unwrap();
    assert!(!ebody.contains("__CSP_NONCE__"));
    assert_eq!(ebody.matches(&format!("<script nonce=\"{}\"", en)).count(), 3);
    assert!(ebody.contains("SERVER_SESSION_TOKEN"));
    assert!(!ebody.contains("data-relay=\"true\""), "Normal explorer must NOT enable relay overrides");
    assert!(ebody.contains("id=\"mobile-bottom-nav\""), "Normal explorer must include mobile bottom navigation");
    assert!(ebody.contains("aria-current=\"page\""), "Normal explorer nav must mark current page");
    assert!(!JS_EXPLORER.contains("getComputedStyle(marketBtn)"), "Explorer JS must not infer relay mode from hidden header trigger");
    assert!(JS_EXPLORER.contains("dataset.relay === 'true'"), "Explorer JS must use explicit data-relay marker");

    for asset_res in [
        serve_css("body{}").await,
        serve_js("console.log(1);").await,
        serve_relay_css("body{}").await,
        serve_relay_js("console.log(1);").await,
    ] {
        assert_eq!(asset_res.headers().get("x-content-type-options").unwrap(), "nosniff");
        assert_eq!(asset_res.headers().get("cross-origin-resource-policy").unwrap(), "same-origin");
    }

    server.abort();
    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[tokio::test]
async fn test_docs_book_v130_headers_and_no_stale_artifacts() {
    let res = serve_docs().await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_common_html_headers(res.headers(), "camera=()");
    let csp = res
        .headers()
        .get("content-security-policy")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let nonce = extract_nonce_from_csp(&csp);
    let body = axum::body::to_bytes(res.into_body(), 1024 * 1024).await.unwrap();
    let html = String::from_utf8(body.to_vec()).unwrap();
    assert!(!html.contains("__CSP_NONCE__"));
    assert!(html.contains(&format!("<script nonce=\"{}\">", nonce)));
    assert!(DOCS_HTML.contains("<search "));
    assert!(DOCS_HTML.contains("type=\"search\""));
    assert!(DOCS_HTML.contains("aria-live=\"polite\""));
    assert!(DOCS_HTML.contains("v1.3.0"));
    assert!(DOCS_HTML.contains("Solana"));
    assert!(DOCS_HTML.contains("Ei25k7xHyc21E5XffxvHpiJHNdwaiXF4TEpnVZv6EjKt"));
    assert!(DOCS_HTML.contains("0x4D493a165A1d002a521BD1FC77c4088C785Daf8e"));

    for stale in [
        "file:///",
        "$$",
        "$\\",
        "0xF2e70",
        "0x812b6",
        "com.truswap.app",
        "TRUSWAP\\x04",
        "v1.0.0",
    ] {
        assert!(
            !DOCS_HTML.contains(stale),
            "DOCS_HTML must not contain stale or unrendered token: {}",
            stale
        );
    }

    let docs_lower = DOCS_HTML.to_ascii_lowercase();
    for forbidden in [
        "testnet",
        "sepolia",
        "devnet",
        "84532",
        "0x036cbd53842c5426634e7929541ec2318f3dcf7e",
        "0xdefc528f26ad607ed65ccf24149ca72fa074b6a4",
        "4zmmc9srt5ri5x14gagxhahii3gnpaeerypjgzjdncdu",
    ] {
        assert!(
            !docs_lower.contains(forbidden),
            "DOCS_HTML must not contain testnet token: {}",
            forbidden
        );
    }
}
