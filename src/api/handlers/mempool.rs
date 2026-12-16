use axum::{
    extract::{Query, State},
    http::StatusCode,
    response::IntoResponse,
};

use crate::api::routes::{AppState, FeeEstimateQuery};
use crate::core::fee::estimate_tx_vsize;

pub async fn get_mempool(State(state): State<AppState>) -> impl IntoResponse {
    let txs = state.block_scanner.get_mempool().await;
    axum::Json(serde_json::json!({
        "success": true,
        "count": txs.len(),
        "transactions": txs,
    }))
}

pub async fn get_estimate_fee(
    State(state): State<AppState>,
    Query(query): Query<FeeEstimateQuery>,
) -> impl IntoResponse {
    let amount_tru = query.amount_tru.unwrap_or(1.0);
    if amount_tru <= 0.0 || amount_tru.is_nan() || amount_tru.is_infinite() {
        return (
            StatusCode::BAD_REQUEST,
            axum::Json(serde_json::json!({
                "success": false,
                "error": "amount_tru must be a positive finite number greater than 0"
            })),
        ).into_response();
    }
    let amount_atoms = match crate::core::units::tru_to_atoms(amount_tru) {
        Ok(a) => a,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                axum::Json(serde_json::json!({
                    "success": false,
                    "error": e
                })),
            ).into_response();
        }
    };

    let current_height = state.block_scanner.verified_height();
    let confirmed_utxos: Vec<_> = state
        .block_scanner
        .get_vault_utxos()
        .await
        .into_iter()
        .filter(|u| u.block_height > 0 && current_height >= u.block_height as u64)
        .collect();
    let sweep_candidate_utxos = if confirmed_utxos.len() > crate::wallet::vault::TruLiteClient::MAX_SELECTABLE_UTXOS {
        &confirmed_utxos[..crate::wallet::vault::TruLiteClient::MAX_SELECTABLE_UTXOS]
    } else {
        &confirmed_utxos[..]
    };
    let total_confirmed_available: u64 = sweep_candidate_utxos.iter().map(|u| u.amount_atoms).sum();

    let (active_idx, existing_records) = {
        let v = state.vault.lock().await;
        (v.get_active_account_index(), v.load_records().unwrap_or_default())
    };
    let allocated_tru_atoms = crate::api::handlers::orders_create::validation::allocated_tru_sell_atoms(
        &existing_records,
        active_idx,
        1000,
    );
    let spendable_available = total_confirmed_available.saturating_sub(allocated_tru_atoms);

    let mut selected_count = 0usize;
    let mut accumulated = 0u64;

    for u in sweep_candidate_utxos {
        selected_count += 1;
        accumulated = accumulated.saturating_add(u.amount_atoms);
        let est_fee = (estimate_tx_vsize(selected_count, 2, 0) as u64).saturating_add(10);
        if accumulated >= amount_atoms.saturating_add(est_fee) {
            break;
        }
    }

    if selected_count == 0 {
        selected_count = 1;
    }

    // When active sell orders allocate part of the vault balance, a change output MUST be preserved (2 outputs).
    let max_vout_count = if allocated_tru_atoms > 0 { 2 } else { 1 };
    let sweep_fee_atoms = (estimate_tx_vsize(sweep_candidate_utxos.len().max(1), max_vout_count, 0) as u64) + 10;
    let is_sweep = allocated_tru_atoms == 0
        && amount_atoms >= total_confirmed_available.saturating_sub(sweep_fee_atoms);
    let vout_count = if is_sweep { 1 } else { 2 };
    let vin_count = if is_sweep { sweep_candidate_utxos.len().max(1) } else { selected_count };

    let tx_bytes = estimate_tx_vsize(vin_count, vout_count, 0);
    let fee_atoms = (tx_bytes as u64) + 10;
    let fee_tru = crate::core::units::atoms_to_tru(fee_atoms);
    let max_sendable_atoms = spendable_available.saturating_sub(sweep_fee_atoms);

    axum::Json(serde_json::json!({
        "amount_tru": amount_tru,
        "amount_atoms": amount_atoms,
        "tx_bytes": tx_bytes,
        "rate_atoms_per_byte": 1,
        "safety_buffer_atoms": 10,
        "fee_atoms": fee_atoms,
        "fee_tru": fee_tru,
        "vin_count": vin_count,
        "vout_count": vout_count,
        "vault_balance_atoms": total_confirmed_available,
        "allocated_tru_atoms": allocated_tru_atoms,
        "max_sendable_atoms": max_sendable_atoms,
        "max_sendable_tru": crate::core::units::atoms_to_tru(max_sendable_atoms),
        "breakdown": format!("{} bytes * 1 atom/byte + 10 atoms buffer = {} atoms ({:.8} TRU)", tx_bytes, fee_atoms, fee_tru),
    })).into_response()
}

