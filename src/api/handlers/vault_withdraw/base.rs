use axum::{
    extract::{Json, Query, State},
    http::StatusCode,
    response::IntoResponse,
};

use crate::api::routes::AppState;
use super::super::types::{BaseGasEstimateQuery, WithdrawBaseRequest, WithdrawPendingBaseRequest};

pub async fn execute_vault_withdraw_base(
    state: &AppState,
    dest: &str,
    amount: f64,
    asset: &str,
    account_index: Option<u32>,
) -> Result<String, String> {
    let canonical_dest = crate::chains::evm::EvmSigner::validate_evm_addr_hex(dest, true)?;
    let dest = canonical_dest.as_str();
    let clean_dest = crate::core::strip_0x_prefix(&canonical_dest).to_lowercase();
    if amount <= 0.0 || amount.is_nan() || amount.is_infinite() {
        return Err("Amount must be a positive finite number greater than 0".to_string());
    }

    let target_acc_idx = match account_index {
        Some(idx) => idx,
        None => {
            let v = state.vault.lock().await;
            v.get_active_account_index()
        }
    };

    let signer = match state.swap_engine.get_evm_signer_for_account(target_acc_idx).await {
        Ok(s) => s,
        Err(e) => return Err(format!("Base EVM signer not initialized for account {}: {}", target_acc_idx, e)),
    };

    let clean_sender = crate::core::strip_0x_prefix(&signer.address).to_lowercase();
    let (all_base_addrs, existing_records) = {
        let mut v = state.vault.lock().await;
        let addrs = v
            .get_accounts()
            .map(|accs| accs.into_iter().map(|a| crate::core::strip_0x_prefix(&a.base_address).to_lowercase()).collect::<Vec<_>>())
            .unwrap_or_default();
        let recs = v.load_records().unwrap_or_default();
        (addrs, recs)
    };
    if clean_dest == clean_sender || all_base_addrs.iter().any(|a| a == &clean_dest) {
        return Err("Self-transfer not allowed: destination address cannot match any vault account".to_string());
    }
    let clean_htlc = crate::core::strip_0x_prefix(&signer.htlc_contract).to_lowercase();
    if clean_dest == clean_htlc {
        return Err("Destination cannot be the BaseHTLC contract address (direct transfers not supported)".to_string());
    }
    let clean_usdc = crate::core::strip_0x_prefix(&signer.usdc_contract).to_lowercase();
    if clean_dest == clean_usdc {
        return Err("Destination cannot be the USDC token contract address (direct transfers not supported)".to_string());
    }

    let (has_base_lock, has_base_claim_or_refund) =
        crate::api::handlers::orders_create::validation::active_base_gas_needs(
            &existing_records,
            target_acc_idx,
        );
    let reserved_eth_wei = if (asset.eq_ignore_ascii_case("ETH") || asset.eq_ignore_ascii_case("USDC"))
        && (has_base_lock || has_base_claim_or_refund)
    {
        let lock_gas_wei = if has_base_lock {
            signer
                .estimate_create_swap_fee()
                .await
                .map(|(_, wei)| wei)
                .unwrap_or(30_000_000_000_000)
        } else {
            0
        };
        let claim_gas_wei = if has_base_claim_or_refund {
            signer
                .estimate_claim_swap_fee()
                .await
                .map(|(_, wei)| wei)
                .unwrap_or(20_000_000_000_000)
        } else {
            0
        };
        crate::api::handlers::orders_create::validation::reserved_base_eth_gas_wei(
            &existing_records,
            target_acc_idx,
            lock_gas_wei,
            claim_gas_wei,
        )
    } else {
        0
    };

    let result = if asset.eq_ignore_ascii_case("ETH") {
        if reserved_eth_wei > 0 {
            let requested_wei = crate::core::units::eth_to_wei(amount)?;
            let (est_fee_eth, _, _, _) = signer.estimate_withdraw_fee("ETH").await.unwrap_or((0.00005, 1.0, 21_000, 0.0));
            let est_fee_wei = crate::core::units::eth_to_wei(est_fee_eth).unwrap_or(50_000_000_000_000);
            let current_wei = signer.get_eth_balance_wei(None).await?;
            if let Err(max_wei) = super::check_withdraw_against_allocation(
                current_wei,
                requested_wei,
                est_fee_wei,
                reserved_eth_wei,
            ) {
                return Err(format!(
                    "Insufficient unallocated Base ETH balance: {:.6} ETH reserved for active Base swap gas (max withdrawable {:.6} ETH)",
                    crate::core::units::wei_to_eth(reserved_eth_wei),
                    crate::core::units::wei_to_eth(max_wei)
                ));
            }
        }
        signer.withdraw_eth(dest, amount).await
    } else if asset.eq_ignore_ascii_case("USDC") {
        let allocated_usdc_atomic = crate::api::handlers::orders_create::validation::allocated_usdc_buy_atomic(
            &existing_records,
            target_acc_idx,
            false,
        );
        if allocated_usdc_atomic > 0 {
            let requested_atomic = crate::core::units::usdc_to_atomic(amount)?;
            let current_atomic = signer.get_usdc_balance_atomic(None).await?;
            if let Err(max_atomic) = super::check_withdraw_against_allocation(
                current_atomic as u128,
                requested_atomic as u128,
                0,
                allocated_usdc_atomic as u128,
            ) {
                return Err(format!(
                    "Insufficient unallocated Base USDC: have {:.6} USDC, {:.6} USDC allocated in active buy orders (max withdrawable {:.6} USDC)",
                    crate::core::units::atomic_to_usdc(current_atomic),
                    crate::core::units::atomic_to_usdc(allocated_usdc_atomic),
                    crate::core::units::atomic_to_usdc(max_atomic as u64)
                ));
            }
        }
        if reserved_eth_wei > 0 {
            let (est_fee_eth, _, _, _) = signer.estimate_withdraw_fee("USDC").await.unwrap_or((0.00005, 1.0, 65_000, 0.0));
            let est_fee_wei = crate::core::units::eth_to_wei(est_fee_eth).unwrap_or(50_000_000_000_000);
            let current_wei = signer.get_eth_balance_wei(None).await?;
            if super::check_withdraw_against_allocation(
                current_wei,
                0,
                est_fee_wei,
                reserved_eth_wei,
            )
            .is_err()
            {
                return Err(format!(
                    "Insufficient unallocated Base ETH to pay USDC transfer gas: have {:.6} ETH, need {:.6} ETH beyond {:.6} ETH reserved for active Base swap gas",
                    crate::core::units::wei_to_eth(current_wei),
                    crate::core::units::wei_to_eth(est_fee_wei),
                    crate::core::units::wei_to_eth(reserved_eth_wei)
                ));
            }
        }
        signer.withdraw_usdc(dest, amount).await
    } else {
        return Err(format!(
            "Unsupported asset '{}'. Supported assets are 'ETH' and 'USDC'",
            asset
        ));
    };

    match result {
        Ok(tx_hash) => {
            state
                .tui
                .log(format!(
                    "Base withdrawal broadcast ({:.4} {} to {}...): {}",
                    amount,
                    asset.to_uppercase(),
                    &dest[..dest.len().min(8)],
                    tx_hash
                ))
                .await;
            Ok(tx_hash)
        }
        Err(e) => Err(e),
    }
}

pub async fn post_vault_withdraw_base(
    State(state): State<AppState>,
    Json(payload): Json<WithdrawBaseRequest>,
) -> impl IntoResponse {
    match execute_vault_withdraw_base(
        &state,
        &payload.destination,
        payload.amount,
        &payload.asset,
        payload.account_index,
    )
    .await
    {
        Ok(tx_hash) => (
            StatusCode::OK,
            axum::Json(serde_json::json!({
                "status": "ok",
                "tx_hash": tx_hash,
                "message": format!("Successfully broadcasted {} withdrawal", payload.asset.to_uppercase())
            })),
        ),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            axum::Json(serde_json::json!({ "status": "error", "message": e })),
        ),
    }
}

pub async fn execute_base_gas_estimate(
    state: &AppState,
    asset: &str,
) -> Result<serde_json::Value, String> {
    let signer = match state.swap_engine.evm_signer.read().await.as_ref().cloned() {
        Some(s) => s,
        None => return Err("Base EVM signer not initialized".to_string()),
    };

    match signer.estimate_withdraw_fee(asset).await {
        Ok((total_fee_eth, gas_price_gwei, gas_limit, l1_fee_eth)) => {
            let formatted = if total_fee_eth < 0.000001 {
                format!("~{:.7} ETH ({:.3} Gwei)", total_fee_eth, gas_price_gwei)
            } else {
                format!("~{:.6} ETH ({:.3} Gwei)", total_fee_eth, gas_price_gwei)
            };
            Ok(serde_json::json!({
                "status": "ok",
                "asset": asset.to_uppercase(),
                "gas_price_gwei": gas_price_gwei,
                "gas_limit": gas_limit,
                "l1_fee_eth": l1_fee_eth,
                "total_fee_eth": total_fee_eth,
                "formatted_fee": formatted
            }))
        }
        Err(e) => Err(e),
    }
}

pub async fn get_vault_base_gas_estimate(
    State(state): State<AppState>,
    Query(query): Query<BaseGasEstimateQuery>,
) -> impl IntoResponse {
    let asset = query.asset.as_deref().unwrap_or("USDC");
    match execute_base_gas_estimate(&state, asset).await {
        Ok(v) => (StatusCode::OK, axum::Json(v)),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            axum::Json(serde_json::json!({ "status": "error", "message": e })),
        ),
    }
}

pub async fn execute_vault_withdraw_pending_base(
    state: &AppState,
    account_index: Option<u32>,
) -> Result<String, String> {
    let target_acc_idx = match account_index {
        Some(idx) => idx,
        None => {
            let v = state.vault.lock().await;
            v.get_active_account_index()
        }
    };

    let signer = match state.swap_engine.get_evm_signer_for_account(target_acc_idx).await {
        Ok(s) => s,
        Err(e) => return Err(format!("Base EVM signer not initialized for account {}: {}", target_acc_idx, e)),
    };

    let tx_hash = signer.withdraw_pending().await?;
    state
        .tui
        .log(format!(
            "Base pending withdrawal swept for account #{}: {}",
            target_acc_idx, tx_hash
        ))
        .await;
    Ok(tx_hash)
}

pub async fn post_vault_withdraw_pending_base(
    State(state): State<AppState>,
    Json(payload): Json<WithdrawPendingBaseRequest>,
) -> impl IntoResponse {
    match execute_vault_withdraw_pending_base(&state, payload.account_index).await {
        Ok(tx_hash) => (
            StatusCode::OK,
            axum::Json(serde_json::json!({
                "status": "ok",
                "tx_hash": tx_hash,
                "message": "Successfully swept pending USDC on BaseHTLC"
            })),
        ),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            axum::Json(serde_json::json!({ "status": "error", "message": e })),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::super::validate_solana_withdraw_program_targets;
    use crate::chains::solana::types::{
        ASSOCIATED_TOKEN_PROGRAM_ID_B58, SYSVAR_CLOCK_ID_B58, TOKEN_PROGRAM_ID_B58,
    };

    #[test]
    fn test_withdraw_guards_reject_program_ids_and_invalid_evm() {
        let prog = "3JF3sEqM796hk5WFqA6EtmEwJQ9quALszsfJyvXNQKy3";
        let mint = "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU";
        assert!(validate_solana_withdraw_program_targets(TOKEN_PROGRAM_ID_B58, prog, mint).is_err());
        assert!(validate_solana_withdraw_program_targets(ASSOCIATED_TOKEN_PROGRAM_ID_B58, prog, mint).is_err());
        assert!(validate_solana_withdraw_program_targets(SYSVAR_CLOCK_ID_B58, prog, mint).is_err());
        assert!(validate_solana_withdraw_program_targets(prog, prog, mint).is_err());
        assert!(validate_solana_withdraw_program_targets(mint, prog, mint).is_err());
        assert!(validate_solana_withdraw_program_targets("9LcYp5JB7vpUEPVhCnYjAQjznkCgYnTY42YyWAjBVaMQ", prog, mint).is_ok());
        assert!(crate::chains::evm::EvmSigner::validate_evm_addr_hex("0x0000000000000000000000000000000000000000", true).is_err());
    }
}

