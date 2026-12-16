use axum::{
    extract::{Request, State},
    http::{header, StatusCode},
    middleware::Next,
    response::Response,
    Json,
};

use super::types::AppState;

/// Validates whether an incoming HTTP request provides the correct session token
/// via header `X-Session-Token`, `Authorization: Bearer <token>`, or query param `token`.
pub fn verify_token_from_request(
    headers: &header::HeaderMap,
    uri: &axum::http::Uri,
    expected_token: &str,
) -> bool {
    if expected_token.is_empty() {
        return false;
    }

    // 1. Check X-Session-Token header
    if let Some(tok) = headers.get("x-session-token").and_then(|v| v.to_str().ok()) {
        if subtle::ConstantTimeEq::ct_eq(tok.as_bytes(), expected_token.as_bytes()).into() {
            return true;
        }
    }

    // 2. Check Authorization: Bearer <token>
    if let Some(auth_hdr) = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) {
        if let Some(tok) = auth_hdr.strip_prefix("Bearer ").or_else(|| auth_hdr.strip_prefix("bearer ")) {
            if subtle::ConstantTimeEq::ct_eq(tok.trim().as_bytes(), expected_token.as_bytes()).into() {
                return true;
            }
        }
    }

    // 3. Check query param: ?token=...
    if let Some(query) = uri.query() {
        for pair in query.split('&') {
            if let Some((k, v)) = pair.split_once('=') {
                if k == "token" && subtle::ConstantTimeEq::ct_eq(v.as_bytes(), expected_token.as_bytes()).into() {
                    return true;
                }
            }
        }
    }

    // 4. Check Cookie: truswap_auth=<token>
    if let Some(cookie_hdr) = headers.get(header::COOKIE).and_then(|v| v.to_str().ok()) {
        for cookie in cookie_hdr.split(';') {
            if let Some((k, v)) = cookie.trim().split_once('=') {
                if k == "truswap_auth" && subtle::ConstantTimeEq::ct_eq(v.as_bytes(), expected_token.as_bytes()).into() {
                    return true;
                }
            }
        }
    }

    false
}

/// Host-header middleware: rejects HTTP requests with missing or non-loopback `Host`
/// to prevent DNS rebinding attacks against the local node HTTP daemon.
pub async fn require_loopback_host(
    req: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    let host_ok = req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .map(crate::api::websocket::security::is_loopback_host_header)
        .unwrap_or(false);
    if host_ok {
        Ok(next.run(req).await)
    } else {
        Err(StatusCode::FORBIDDEN)
    }
}

/// Authentication middleware: enforces that mutating and sensitive API calls
/// possess the valid session token.
pub async fn require_auth(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Result<Response, (StatusCode, Json<serde_json::Value>)> {
    if verify_token_from_request(req.headers(), req.uri(), &state.session_token) {
        return Ok(next.run(req).await);
    }

    Err((
        StatusCode::UNAUTHORIZED,
        Json(serde_json::json!({
            "success": false,
            "status": "error",
            "error": "Unauthorized: valid session token required in X-Session-Token, Authorization header, or token query param"
        })),
    ))
}

/// Validates an ephemeral launch token (`?init_token=...`) in constant time and atomically
/// marks it consumed on the first valid use so it cannot be replayed from browser history or logs.
pub fn try_consume_launch_token(state: &AppState, candidate: Option<&str>) -> bool {
    let Some(tok) = candidate else {
        return false;
    };
    #[cfg(target_os = "android")]
    if crate::android::context::consume_android_launch_token(tok) {
        return true;
    }
    if state.launch_token.is_empty() {
        return false;
    }
    let matches: bool = subtle::ConstantTimeEq::ct_eq(
        tok.as_bytes(),
        state.launch_token.as_bytes(),
    )
    .into();
    if !matches {
        return false;
    }
    state
        .launch_token_consumed
        .compare_exchange(
            false,
            true,
            std::sync::atomic::Ordering::AcqRel,
            std::sync::atomic::Ordering::Acquire,
        )
        .is_ok()
}

/// Direct loopback auto-login via `Sec-Fetch-*` headers is disabled on all platforms
/// because any local process, helper, or compromised WebView can forge request headers.
/// UI bootstrap must present the single-use `init_token` or an existing `truswap_auth` cookie.
pub fn is_direct_local_navigation(headers: &header::HeaderMap, peer_is_loopback: bool) -> bool {
    is_direct_local_navigation_with_platform(headers, peer_is_loopback, cfg!(target_os = "android"))
}

pub(crate) fn is_direct_local_navigation_with_platform(
    _headers: &header::HeaderMap,
    _peer_is_loopback: bool,
    _is_android: bool,
) -> bool {
    false
}


