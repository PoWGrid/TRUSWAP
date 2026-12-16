pub mod actions_native;
pub mod actions_trade;
pub mod actions_vault;
pub mod security;
pub mod session;
pub mod session_writer;

pub use security::*;
pub use session::*;

use axum::{
    extract::{
        ws::WebSocketUpgrade,
        Query, State,
    },
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use tracing::warn;
use crate::api::routes::{AppState, AuthQuery};

pub async fn ws_handler(
    ws: WebSocketUpgrade,
    headers: HeaderMap,
    Query(query): Query<AuthQuery>,
    State(state): State<AppState>,
) -> Response {
    let host = headers.get("host").and_then(|v| v.to_str().ok()).unwrap_or("");
    let origin = headers.get("origin").and_then(|v| v.to_str().ok());

    // 1. CSWSH Security Check: Validate Origin
    let is_trusted_origin = if let Some(orig) = origin {
        security::is_allowed_origin(orig, host)
    } else {
        true // Native/direct clients without Origin header
    };

    if !is_trusted_origin {
        warn!("Rejected WebSocket connection from unauthorized Origin: {:?}", origin);
        if let Some(orig) = origin {
            state.tui.log(format!("Rejected unauthorized WS Origin: {}", orig)).await;
        }
        return (StatusCode::FORBIDDEN, "Forbidden Origin").into_response();
    }

    // 2. Token Security Check (Cookie or Query token)
    let token_configured = !state.session_token.is_empty();
    let cookie_auth = token_configured
        && headers
            .get(axum::http::header::COOKIE)
            .and_then(|v| v.to_str().ok())
            .map(|c| {
                c.split(';').any(|part| {
                    if let Some((k, v)) = part.trim().split_once('=') {
                        k == "truswap_auth"
                            && !v.is_empty()
                            && subtle::ConstantTimeEq::ct_eq(
                                v.as_bytes(),
                                state.session_token.as_bytes(),
                            )
                            .into()
                    } else {
                        false
                    }
                })
            })
            .unwrap_or(false);

    let req_token = query.token.unwrap_or_default();
    let query_auth = token_configured
        && !req_token.is_empty()
        && subtle::ConstantTimeEq::ct_eq(
            req_token.as_bytes(),
            state.session_token.as_bytes(),
        )
        .into();

    let is_authenticated = query_auth || cookie_auth;

    ws.max_frame_size(65536)
        .max_message_size(131072)
        .on_upgrade(move |socket| session::handle_socket(socket, state, is_authenticated))
}

