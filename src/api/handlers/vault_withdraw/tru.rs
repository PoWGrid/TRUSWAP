use axum::{
    extract::{Json, State},
    http::StatusCode,
    response::IntoResponse,
};

use crate::api::routes::{AppState, WithdrawRequest};
use crate::core::fee::estimate_tx_vsize;

pub async fn execute_vault_withdraw(
    state: &AppState,
    dest: &str,
    amount_tru: f64,
    account_index: Option<u32>,
) -> Result<String, String> {
    let dest = dest.trim();
    if dest.is_empty() {
        return Err("Destination address cannot be empty".to_string());
    }
    if !crate::core::script::is_valid_tru_destination(dest) {
        return Err("Invalid TRU destination address format or checksum".to_string());
    }

    if amount_tru <= 0.0 || amount_tru.is_nan() || amount_tru.is_infinite() {
        return Err("Withdrawal amount must be a positive finite number greater than 0".to_string());
    }

    let _tru_guard = state.swap_engine.tru_lock_mutex.lock().await;

    let (target_acc_idx, target_tru_addr, active_tru_addr, all_tru_addrs, existing_records) = {
        let mut v = state.vault.lock().await;
        let resolved = crate::api::handlers::htlc_lock_common::resolve_vault_tru_account(&mut v, account_index)?;
        let addrs = v
            .get_accounts()
            .map(|accs| accs.into_iter().map(|a| a.address).collect::<Vec<_>>())
            .unwrap_or_default();
        let recs = v.load_records().unwrap_or_default();
        (resolved.0, resolved.1, resolved.2, addrs, recs)
    };
    let allocated_tru_atoms = crate::api::handlers::orders_create::validation::allocated_tru_sell_atoms(
        &existing_records,
        target_acc_idx,
        1000,
    );

    let canonical_dest = crate::relay::crypto::normalize_to_tru_address(dest);
    let canonical_target = crate::relay::crypto::normalize_to_tru_address(&target_tru_addr);
    let canonical_active = crate::relay::crypto::normalize_to_tru_address(&active_tru_addr);

    if *dest == target_tru_addr
        || *dest == active_tru_addr
        || canonical_dest == canonical_target
        || canonical_dest == canonical_active
        || all_tru_addrs.iter().any(|a| {
            a.as_str() == dest || crate::relay::crypto::normalize_to_tru_address(a) == canonical_dest
        })
    {
        return Err("Self-transfer not allowed: destination address cannot match any vault account".to_string());
    }

    let utxos = if target_tru_addr == active_tru_addr {
        state.block_scanner.get_vault_utxos().await
    } else {
        state.block_scanner.get_spendable_utxos_for_address(&target_tru_addr).await
    };
    let current_height = state.block_scanner.verified_height();

    let mut spendable_utxos = Vec::new();
    let mut unconfirmed_change_atoms = 0u64;

    for u in utxos {
        let is_confirmed = u.block_height > 0 && current_height >= u.block_height as u64;
        if is_confirmed {
            spendable_utxos.push(u);
        } else {
            unconfirmed_change_atoms = unconfirmed_change_atoms.saturating_add(u.amount_atoms);
        }
    }

    let spendable_atoms: u64 = spendable_utxos.iter().map(|u| u.amount_atoms).sum();
    let requested_atoms = crate::core::units::tru_to_atoms(amount_tru)
        .map_err(|e| format!("Invalid withdrawal amount: {}", e))?;
    let free_spendable_atoms = spendable_atoms.saturating_sub(allocated_tru_atoms);

    if spendable_atoms < requested_atoms {
        if unconfirmed_change_atoms > 0 {
            let unconf_tru = crate::core::units::atoms_to_tru(unconfirmed_change_atoms);
            return Err(format!(
                "Change of {:.8} TRU is awaiting 1 block confirmation on TRU network (~60s). Please wait for next block before withdrawing.",
                unconf_tru
            ));
        } else {
            let avail_tru = crate::core::units::atoms_to_tru(free_spendable_atoms);
            return Err(format!(
                "Insufficient confirmed balance: have {:.8} TRU ({:.8} TRU allocated in active sell orders), requested {:.8} TRU",
                avail_tru,
                crate::core::units::atoms_to_tru(allocated_tru_atoms),
                amount_tru
            ));
        }
    } else if free_spendable_atoms < requested_atoms {
        return Err(format!(
            "Insufficient unallocated TRU balance: {:.8} TRU confirmed, but {:.8} TRU is allocated in active sell orders (max withdrawable {:.8} TRU minus tx fee)",
            crate::core::units::atoms_to_tru(spendable_atoms),
            crate::core::units::atoms_to_tru(allocated_tru_atoms),
            crate::core::units::atoms_to_tru(free_spendable_atoms)
        ));
    }

    // Never sweep all inputs into 1 output when confirmed balance must remain reserved for open orders
    let (is_sweep, needed_vouts) = compute_tru_withdraw_sweep_vouts(
        allocated_tru_atoms,
        requested_atoms,
        spendable_atoms,
        spendable_utxos.len(),
    );

    let mut trial_selected = 0usize;
    let mut trial_accum = 0u64;
    for u in &spendable_utxos {
        trial_selected += 1;
        trial_accum += u.amount_atoms;
        let est_fee = (estimate_tx_vsize(trial_selected, needed_vouts, 0) as u64) + 10;
        if trial_accum >= requested_atoms.saturating_add(est_fee) {
            break;
        }
    }
    let exact_est_fee = (estimate_tx_vsize(trial_selected, needed_vouts, 0) as u64) + 10;

    if is_sweep {
        let min_required = exact_est_fee.saturating_add(crate::wallet::vault::TruLiteClient::DUST_LIMIT_ATOMS);
        if spendable_atoms < min_required {
            return Err(format!(
                "Balance too low to pay network transaction fee: have {:.8} TRU, minimum required for fee + dust is {:.8} TRU",
                crate::core::units::atoms_to_tru(spendable_atoms),
                crate::core::units::atoms_to_tru(min_required)
            ));
        }
    } else if let Err(max_withdrawable) = super::check_withdraw_against_allocation(
        spendable_atoms as u128,
        requested_atoms as u128,
        exact_est_fee as u128,
        allocated_tru_atoms as u128,
    ) {
        if allocated_tru_atoms > 0 {
            return Err(format!(
                "Withdrawal would breach active sell order reserve: {:.8} TRU allocated, fee ~{:.8} TRU (max withdrawable {:.8} TRU)",
                crate::core::units::atoms_to_tru(allocated_tru_atoms),
                crate::core::units::atoms_to_tru(exact_est_fee),
                crate::core::units::atoms_to_tru(max_withdrawable as u64)
            ));
        }
        return Err(format!(
            "Balance too low to pay network transaction fee: have {:.8} TRU, needed {:.8} TRU + {:.8} TRU fee ({:.8} TRU short)",
            crate::core::units::atoms_to_tru(spendable_atoms),
            amount_tru,
            crate::core::units::atoms_to_tru(exact_est_fee),
            crate::core::units::atoms_to_tru(requested_atoms.saturating_add(exact_est_fee).saturating_sub(spendable_atoms))
        ));
    }

    match state
        .tru_client
        .withdraw_with_utxos_unlocked(dest, amount_tru, spendable_utxos, Some(target_acc_idx))
        .await
    {
        Ok((txid, spent_outpoints, change_entry)) => {
            state
                .block_scanner
                .mark_spent_outpoints(&spent_outpoints)
                .await;
            if let Some(change) = change_entry {
                state.block_scanner.add_vault_mempool_utxo(change).await;
            }

            state
                .tui
                .log(format!(
                    "Vault Withdrawal: {:.8} TRU to {} (TXID: {}) [{} outpoints spent]",
                    amount_tru,
                    dest,
                    txid,
                    spent_outpoints.len()
                ))
                .await;
            Ok(txid)
        }
        Err(e) => Err(e),
    }
}

pub async fn post_vault_withdraw(
    State(state): State<AppState>,
    Json(payload): Json<WithdrawRequest>,
) -> impl IntoResponse {
    match execute_vault_withdraw(&state, &payload.destination, payload.amount_tru, payload.account_index).await {
        Ok(txid) => (
            StatusCode::OK,
            axum::Json(serde_json::json!({
                "success": true,
                "txid": txid,
                "amount_tru": payload.amount_tru,
                "destination": payload.destination,
            })),
        ),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            axum::Json(serde_json::json!({
                "success": false,
                "error": e
            })),
        ),
    }
}

/// Computes whether a TRU withdrawal can safely sweep all inputs into 1 output or must preserve change for open orders.
pub(crate) fn compute_tru_withdraw_sweep_vouts(
    allocated_tru_atoms: u64,
    requested_atoms: u64,
    spendable_atoms: u64,
    spendable_utxo_count: usize,
) -> (bool, usize) {
    let sweep_fee = (estimate_tx_vsize(spendable_utxo_count.max(1), 1, 0) as u64) + 10;
    let is_sweep =
        allocated_tru_atoms == 0 && requested_atoms >= spendable_atoms.saturating_sub(sweep_fee);
    (is_sweep, if is_sweep { 1 } else { 2 })
}

#[cfg(test)]
mod tests {
    use super::compute_tru_withdraw_sweep_vouts;

    #[test]
    fn test_compute_tru_withdraw_sweep_vouts_blocks_sweep_when_allocated() {
        let spendable = 10_000_000_000u64; // 100 TRU
        // Unallocated max withdrawal permits 1-output sweep
        assert_eq!(compute_tru_withdraw_sweep_vouts(0, spendable, spendable, 2), (true, 1));
        // Even 1 atom allocated forces 2-output change path so reserved coins are not swept away
        assert_eq!(compute_tru_withdraw_sweep_vouts(1, spendable, spendable, 2), (false, 2));
        // Partial unallocated withdrawal also uses 2 outputs (recipient + change)
        assert_eq!(compute_tru_withdraw_sweep_vouts(0, spendable / 2, spendable, 2), (false, 2));
    }
}

