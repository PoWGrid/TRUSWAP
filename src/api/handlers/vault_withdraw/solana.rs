use axum::{
    extract::{Json, State},
    http::StatusCode,
    response::IntoResponse,
};
use tracing::{info, warn};

use crate::api::routes::AppState;
use super::super::types::{WithdrawPendingSolanaRequest, WithdrawSolanaRequest};

pub async fn execute_vault_withdraw_solana(
    state: &AppState,
    dest: &str,
    amount: f64,
    asset: &str,
    account_index: Option<u32>,
) -> Result<String, String> {
    let dest = dest.trim();
    if dest.is_empty() {
        return Err("Destination address cannot be empty".to_string());
    }
    let dest_bytes = match crate::core::keys::base58_decode(dest) {
        Some(b) if b.len() == 32 => b,
        _ => {
            return Err("Destination address must be a valid 32-byte Base58 Solana address".to_string());
        }
    };
    if dest_bytes.iter().all(|&b| b == 0) {
        return Err("Destination address cannot be the Solana default zero/system address".to_string());
    }
    if amount <= 0.0 || amount.is_nan() || amount.is_infinite() {
        return Err("Amount must be a positive finite number greater than 0".to_string());
    }

    if !asset.eq_ignore_ascii_case("USDC") && !asset.eq_ignore_ascii_case("SOL") {
        return Err(format!(
            "Unsupported Solana asset '{}'. Supported assets are 'USDC' and 'SOL'",
            asset
        ));
    }

    let (lamports, amount_raw) = if asset.eq_ignore_ascii_case("SOL") {
        let l = crate::core::units::sol_to_lamports(amount)
            .map_err(|e| format!("Invalid SOL withdrawal amount: {}", e))?;
        (Some(l), None)
    } else {
        let a = crate::core::units::usdc_to_atomic(amount)
            .map_err(|e| format!("Invalid USDC withdrawal amount: {}", e))?;
        (None, Some(a))
    };

    let target_acc_idx = match account_index {
        Some(idx) => idx,
        None => {
            let v = state.vault.lock().await;
            v.get_active_account_index()
        }
    };

    let (keypair_bytes, all_sol_addrs, existing_records) = {
        let mut vault = state.vault.lock().await;
        let priv_bytes = zeroize::Zeroizing::new(
            vault
                .get_account_solana_priv_key(target_acc_idx)
                .map_err(|e| format!("Vault Solana key error for account {}: {}", target_acc_idx, e))?,
        );
        let signing_key = ed25519_dalek::SigningKey::from_bytes(&priv_bytes);
        let all_addrs = vault
            .get_accounts()
            .map(|accs| accs.into_iter().map(|a| a.solana_address).collect::<Vec<_>>())
            .unwrap_or_default();
        let recs = vault.load_records().unwrap_or_default();
        (zeroize::Zeroizing::new(signing_key.to_keypair_bytes()), all_addrs, recs)
    };

    if dest_bytes.as_slice() == &keypair_bytes[32..64] || all_sol_addrs.iter().any(|a| a == dest) {
        return Err("Self-transfer not allowed: destination address cannot match any vault account".to_string());
    }
    super::validate_solana_withdraw_program_targets(
        dest,
        state.solana_watcher.program_id(),
        &state.config.solana_usdc_mint,
    )?;

    let sender_b58 = crate::core::keys::base58_encode(&keypair_bytes[32..64]);
    if let Some(requested_lamports) = lamports {
        let reserved_sol = crate::api::handlers::orders_create::validation::reserved_solana_sol_lamports(
            &existing_records,
            target_acc_idx,
            crate::relay::solana_watcher::types::DEFAULT_MIN_SOL_LAMPORTS,
            crate::relay::solana_watcher::types::MIN_SOL_CLAIM_LAMPORTS,
        );
        if reserved_sol > 0 {
            let current_sol = state.solana_watcher.get_balance(&sender_b58).await?;
            let prio_fee = state.solana_watcher.get_priority_fee_microlamports().await;
            let transfer_fee_lamports = 5_000u64.saturating_add(
                crate::chains::solana::types::estimate_priority_fee_lamports(
                    crate::chains::solana::types::DEFAULT_SOLANA_TRANSFER_CU_LIMIT,
                    prio_fee,
                ),
            );
            if let Err(max_lamports) = super::check_withdraw_against_allocation(
                current_sol as u128,
                requested_lamports as u128,
                transfer_fee_lamports as u128,
                reserved_sol as u128,
            ) {
                return Err(format!(
                    "Insufficient unallocated Solana SOL balance: {:.6} SOL reserved for active Solana swap gas/rent (max withdrawable {:.6} SOL)",
                    crate::core::units::lamports_to_sol(reserved_sol),
                    crate::core::units::lamports_to_sol(max_lamports as u64)
                ));
            }
        }
    } else if let Some(requested_usdc_atomic) = amount_raw {
        let allocated_usdc_atomic = crate::api::handlers::orders_create::validation::allocated_usdc_buy_atomic(
            &existing_records,
            target_acc_idx,
            true,
        );
        if allocated_usdc_atomic > 0 {
            let current_usdc_atomic = state
                .solana_watcher
                .get_spl_token_balance_atomic_live(&sender_b58, &state.config.solana_usdc_mint)
                .await?;
            if let Err(max_atomic) = super::check_withdraw_against_allocation(
                current_usdc_atomic as u128,
                requested_usdc_atomic as u128,
                0,
                allocated_usdc_atomic as u128,
            ) {
                return Err(format!(
                    "Insufficient unallocated Solana USDC: have {:.6} USDC, {:.6} USDC allocated in active buy orders (max withdrawable {:.6} USDC)",
                    crate::core::units::atomic_to_usdc(current_usdc_atomic),
                    crate::core::units::atomic_to_usdc(allocated_usdc_atomic),
                    crate::core::units::atomic_to_usdc(max_atomic as u64)
                ));
            }
        }
        // Also ensure recipient ATA rent (if needed) + fee will not consume SOL reserved for active Solana swaps.
        let reserved_sol = crate::api::handlers::orders_create::validation::reserved_solana_sol_lamports(
            &existing_records,
            target_acc_idx,
            crate::relay::solana_watcher::types::DEFAULT_MIN_SOL_LAMPORTS,
            crate::relay::solana_watcher::types::MIN_SOL_CLAIM_LAMPORTS,
        );
        if reserved_sol > 0 {
            let current_sol = state.solana_watcher.get_balance(&sender_b58).await?;
            let (recipient_owner, recipient_mint) = state
                .solana_watcher
                .get_account_owner_and_token_mint(dest)
                .await?;
            let need_create_ata = match recipient_owner.as_deref() {
                Some(owner) if owner == crate::chains::solana::types::TOKEN_PROGRAM_ID_B58 => {
                    if recipient_mint.as_deref() != Some(state.config.solana_usdc_mint.as_str()) {
                        return Err(format!(
                            "Destination SPL token account {} has mismatched or uninitialized mint (expected {})",
                            dest, state.config.solana_usdc_mint
                        ));
                    }
                    false
                }
                Some(owner) if owner == crate::chains::solana::types::SYSTEM_PROGRAM_ID_B58 => {
                    let ata = crate::chains::solana::pda::find_associated_token_address(
                        dest,
                        &state.config.solana_usdc_mint,
                    )?;
                    state.solana_watcher.get_account_owner(&ata).await?.is_none()
                }
                Some(owner) => {
                    return Err(format!(
                        "Destination address {} is owned by non-wallet program {} (expected System wallet or matching SPL token account)",
                        dest, owner
                    ));
                }
                None => true,
            };
            let prio_fee = state.solana_watcher.get_priority_fee_microlamports().await;
            let base_plus_prio = 5_000u64.saturating_add(
                crate::chains::solana::types::estimate_priority_fee_lamports(
                    crate::chains::solana::types::DEFAULT_SOLANA_TRANSFER_CU_LIMIT,
                    prio_fee,
                ),
            );
            let required_sol = if need_create_ata {
                2_039_280u64.saturating_add(base_plus_prio)
            } else {
                base_plus_prio
            };
            if super::check_withdraw_against_allocation(
                current_sol as u128,
                0,
                required_sol as u128,
                reserved_sol as u128,
            )
            .is_err()
            {
                return Err(format!(
                    "Insufficient unallocated SOL to pay Solana USDC transfer {}: have {:.6} SOL, need {:.6} SOL beyond {:.6} SOL reserved for active Solana swap gas/rent",
                    if need_create_ata { "fee and recipient ATA rent" } else { "fee" },
                    crate::core::units::lamports_to_sol(current_sol),
                    crate::core::units::lamports_to_sol(required_sol),
                    crate::core::units::lamports_to_sol(reserved_sol)
                ));
            }
        }
    }

    info!(
        "[SOLANA-WITHDRAW] Initiating {} withdrawal: amount={:.6}, dest={}",
        asset.to_uppercase(),
        amount,
        dest
    );

    let tx_res = if let Some(l) = lamports {
        state
            .solana_watcher
            .transfer_sol(&keypair_bytes, dest, l)
            .await
    } else if let Some(a) = amount_raw {
        state
            .solana_watcher
            .transfer_spl_token(
                &keypair_bytes,
                dest,
                &state.config.solana_usdc_mint,
                a,
            )
            .await
    } else {
        Err("Invalid asset state".to_string())
    };

    let tx_sig = tx_res.map_err(|e| {
        warn!("[SOLANA-WITHDRAW] {} transfer failed: {}", asset.to_uppercase(), e);
        e
    })?;

    info!(
        "[SOLANA-WITHDRAW] Successfully broadcasted {} withdrawal: tx_sig={}",
        asset.to_uppercase(),
        tx_sig
    );
    state
        .tui
        .log(format!(
            "Solana withdrawal broadcast ({:.4} {} to {}...): {}",
            amount,
            asset.to_uppercase(),
            &dest[..dest.len().min(8)],
            tx_sig
        ))
        .await;
    Ok(tx_sig)
}

pub async fn post_vault_withdraw_solana(
    State(state): State<AppState>,
    Json(payload): Json<WithdrawSolanaRequest>,
) -> impl IntoResponse {
    match execute_vault_withdraw_solana(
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

pub async fn execute_vault_withdraw_pending_solana(
    state: &AppState,
    swap_id_hex_or_b58: &str,
    account_index: Option<u32>,
) -> Result<String, String> {
    let trimmed_sid = swap_id_hex_or_b58.trim();
    let clean_sid = trimmed_sid
        .strip_prefix("0x")
        .or_else(|| trimmed_sid.strip_prefix("0X"))
        .unwrap_or(trimmed_sid);
    if clean_sid.is_empty() {
        return Err("Swap ID cannot be empty".to_string());
    }
    let sid_bytes = if clean_sid.len() == 64 {
        let b = hex::decode(clean_sid).map_err(|e| format!("Invalid swap_id hex: {}", e))?;
        let mut arr = [0u8; 32];
        arr.copy_from_slice(&b);
        arr
    } else if let Some(b) = crate::core::keys::base58_decode(clean_sid) {
        if b.len() == 32 {
            let mut arr = [0u8; 32];
            arr.copy_from_slice(&b);
            arr
        } else {
            return Err("Swap ID must be 32 bytes (64 hex characters or 32-byte Base58)".to_string());
        }
    } else {
        return Err("Invalid swap_id encoding (must be hex or Base58)".to_string());
    };

    if sid_bytes == [0u8; 32] {
        return Err("Swap ID cannot be all zeroes".to_string());
    }

    let (owner_bytes, is_claim_withdrawal) = state
        .solana_watcher
        .get_pending_withdrawal_info(sid_bytes)
        .await
        .map_err(|e| format!("Cannot verify on-chain Solana pending withdrawal owner: {}", e))?
        .ok_or_else(|| {
            "Solana swap is not in PendingWithdrawal status (already settled, active, or closed)"
                .to_string()
        })?;
    let onchain_owner_b58 = crate::core::keys::base58_encode(&owner_bytes);
    let target_acc_idx = {
        let mut v = state.vault.lock().await;
        let accs = v.get_accounts().map_err(|e| format!("Failed to inspect vault accounts: {}", e))?;
        let matched = accs
            .into_iter()
            .find(|a| a.solana_address == onchain_owner_b58)
            .map(|a| a.index)
            .ok_or_else(|| {
                format!(
                    "Authorized Solana pending withdrawal owner {} is not in your vault",
                    onchain_owner_b58
                )
            })?;
        if let Some(req_idx) = account_index {
            if req_idx != matched {
                return Err(format!(
                    "Account {} does not own authorized Solana pending withdrawal owner {}",
                    req_idx, onchain_owner_b58
                ));
            }
        }
        matched
    };

    let keypair_bytes = {
        let mut vault = state.vault.lock().await;
        let priv_bytes = zeroize::Zeroizing::new(
            vault
                .get_account_solana_priv_key(target_acc_idx)
                .map_err(|e| format!("Vault Solana key error for account {}: {}", target_acc_idx, e))?,
        );
        let signing_key = ed25519_dalek::SigningKey::from_bytes(&priv_bytes);
        zeroize::Zeroizing::new(signing_key.to_keypair_bytes())
    };

    let tx_sig = state.solana_watcher.withdraw_pending_htlc_swap(&keypair_bytes, sid_bytes).await?;

    let settled_status = if is_claim_withdrawal { 1u8 } else { 2u8 };
    let mut matched_hashes = Vec::new();
    {
        let mut v = state.vault.lock().await;
        if let Ok(mut recs) = v.load_records() {
            for r in &mut recs {
                if r.swap_id == sid_bytes {
                    r.status = settled_status;
                    r.step = 4;
                    r.account_index = target_acc_idx;
                    if r.hash160 != [0u8; 20] {
                        matched_hashes.push(hex::encode(r.hash160));
                    }
                }
            }
            let _ = v.save_records(&recs);
        }
    }
    let sid_hex = hex::encode(sid_bytes);
    if is_claim_withdrawal {
        state.orderbook.mark_base_swap_claimed(&sid_hex).await;
    }
    state.orderbook.purge_secret(&sid_hex).await;
    for h_hex in matched_hashes {
        state.orderbook.purge_secret(&h_hex).await;
    }

    state
        .tui
        .log(format!(
            "Solana pending withdrawal swept (swap 0x{}...): {}",
            &hex::encode(sid_bytes)[..8],
            tx_sig
        ))
        .await;
    Ok(tx_sig)
}

pub async fn post_vault_withdraw_pending_solana(
    State(state): State<AppState>,
    Json(payload): Json<WithdrawPendingSolanaRequest>,
) -> impl IntoResponse {
    match execute_vault_withdraw_pending_solana(&state, &payload.swap_id, payload.account_index).await {
        Ok(tx_hash) => (
            StatusCode::OK,
            axum::Json(serde_json::json!({
                "status": "ok",
                "tx_hash": tx_hash,
                "message": "Successfully swept pending USDC on Solana HTLC".to_string()
            })),
        ),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            axum::Json(serde_json::json!({ "status": "error", "message": e })),
        ),
    }
}

