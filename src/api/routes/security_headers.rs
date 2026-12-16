use axum::http::{header, HeaderName, HeaderValue};
use axum::response::{Html, IntoResponse, Response};
use base64::Engine;
use rand::RngCore;

pub const CSP_NONCE_PLACEHOLDER: &str = "__CSP_NONCE__";

pub const INDEX_CSP_POLICY: &str = "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline' https://fonts.googleapis.com; font-src 'self' https://fonts.gstatic.com data:; connect-src 'self' ws: wss:; img-src 'self' data: blob:; object-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'self';";

pub const INDEX_PERMISSIONS_POLICY: &str =
    "camera=(self), geolocation=(), microphone=(), payment=(), usb=()";

pub const READONLY_PERMISSIONS_POLICY: &str =
    "camera=(), geolocation=(), microphone=(), payment=(), usb=()";

/// Generates a fresh cryptographic 128-bit CSP nonce per HTTP response.
pub fn generate_csp_nonce() -> String {
    let mut bytes = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// Builds strict nonce-based CSP for hardened HTML views (`/explorer`, `/docs`).
pub fn build_strict_script_csp(nonce: &str) -> String {
    format!(
        "default-src 'self'; script-src 'nonce-{}' 'strict-dynamic' 'report-sample'; style-src 'self' 'unsafe-inline' https://fonts.googleapis.com; font-src 'self' https://fonts.gstatic.com data:; connect-src 'self'; img-src 'self' data: blob:; object-src 'none'; frame-ancestors 'none'; base-uri 'none'; form-action 'self';",
        nonce
    )
}

pub fn apply_html_security_headers(
    resp: &mut Response,
    csp_policy: &str,
    permissions_policy: &str,
) {
    let h = resp.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-cache, no-store, must-revalidate, max-age=0"),
    );
    h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    h.insert(header::EXPIRES, HeaderValue::from_static("0"));
    h.insert(
        HeaderName::from_static("x-frame-options"),
        HeaderValue::from_static("DENY"),
    );
    h.insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    if let Ok(csp_hv) = HeaderValue::from_str(csp_policy) {
        h.insert(HeaderName::from_static("content-security-policy"), csp_hv);
    }
    h.insert(
        HeaderName::from_static("referrer-policy"),
        HeaderValue::from_static("no-referrer"),
    );
    h.insert(
        HeaderName::from_static("cross-origin-opener-policy"),
        HeaderValue::from_static("same-origin-allow-popups"),
    );
    h.insert(
        HeaderName::from_static("cross-origin-resource-policy"),
        HeaderValue::from_static("same-origin"),
    );
    if let Ok(pp_hv) = HeaderValue::from_str(permissions_policy) {
        h.insert(HeaderName::from_static("permissions-policy"), pp_hv);
    }
}

pub fn build_index_html_response(html: String, session_token: &str, is_auth: bool) -> Response {
    let mut resp = Html(html).into_response();
    apply_html_security_headers(&mut resp, INDEX_CSP_POLICY, INDEX_PERMISSIONS_POLICY);
    if is_auth {
        if let Ok(hv) = HeaderValue::from_str(&format!(
            "truswap_auth={}; HttpOnly; SameSite=Strict; Path=/",
            session_token
        )) {
            resp.headers_mut().insert(header::SET_COOKIE, hv);
        }
    }
    resp
}

pub fn build_strict_html_response(
    html: String,
    nonce: &str,
    auth_cookie_token: Option<&str>,
) -> Response {
    let mut resp = Html(html).into_response();
    let csp = build_strict_script_csp(nonce);
    apply_html_security_headers(&mut resp, &csp, READONLY_PERMISSIONS_POLICY);
    if let Some(session_token) = auth_cookie_token {
        if let Ok(hv) = HeaderValue::from_str(&format!(
            "truswap_auth={}; HttpOnly; SameSite=Strict; Path=/",
            session_token
        )) {
            resp.headers_mut().insert(header::SET_COOKIE, hv);
        }
    }
    resp
}

pub fn build_static_asset_response(content_type: &'static str, content: &'static str) -> Response {
    (
        [
            (header::CONTENT_TYPE, HeaderValue::from_static(content_type)),
            (
                header::CACHE_CONTROL,
                HeaderValue::from_static("no-cache, no-store, must-revalidate, max-age=0"),
            ),
            (
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            ),
            (
                HeaderName::from_static("cross-origin-resource-policy"),
                HeaderValue::from_static("same-origin"),
            ),
        ],
        content,
    )
        .into_response()
}

pub fn build_binary_asset_response(
    content_type: &'static str,
    cache_control: &'static str,
    bytes: &'static [u8],
) -> Response {
    (
        [
            (header::CONTENT_TYPE, HeaderValue::from_static(content_type)),
            (header::CACHE_CONTROL, HeaderValue::from_static(cache_control)),
            (
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            ),
            (
                HeaderName::from_static("cross-origin-resource-policy"),
                HeaderValue::from_static("same-origin"),
            ),
        ],
        bytes,
    )
        .into_response()
}
