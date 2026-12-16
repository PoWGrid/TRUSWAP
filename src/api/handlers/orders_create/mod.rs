pub(crate) mod dispatch;
pub(crate) mod execute;
pub(crate) mod validation;

use axum::{
    extract::{Json, State},
    http::StatusCode,
    response::IntoResponse,
};

use crate::api::routes::{AppState, CreateOrderRequest};
use crate::swap::orderbook::UnifiedOrder;

pub use execute::execute_create_order;

pub async fn post_create_order(
    State(state): State<AppState>,
    Json(payload): Json<CreateOrderRequest>,
) -> impl IntoResponse {
    match execute_create_order(&state, payload).await {
        Ok(v) => (StatusCode::OK, axum::Json(v)),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            axum::Json(serde_json::json!({ "success": false, "error": e })),
        ),
    }
}

pub async fn post_import_order(
    State(state): State<AppState>,
    Json(order): Json<UnifiedOrder>,
) -> impl IntoResponse {
    state.orderbook.upsert_unified_order(order).await;
    (
        StatusCode::OK,
        axum::Json(serde_json::json!({ "success": true })),
    )
}

