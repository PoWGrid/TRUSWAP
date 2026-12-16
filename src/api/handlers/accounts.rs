use axum::extract::{Json, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use crate::api::routes::AppState;

async fn sync_runtime_after_account_change(
    state: &AppState,
    tru_addr: &str,
    mut base_priv_key: [u8; 32],
) {
    state.block_scanner.set_vault_address(tru_addr).await;
    state.tru_client.set_balance_atoms(state.block_scanner.vault_balance_atoms());

    if let Ok(signer) = crate::chains::evm::EvmSigner::new(
        base_priv_key,
        state.config.chain_id().as_u64(),
        state.config.base_rpc_url.clone(),
        state.config.base_htlc_contract.clone(),
        state.config.base_usdc_contract.clone(),
    ) {
        state.swap_engine.set_evm_signer(std::sync::Arc::new(signer)).await;
    }
    zeroize::Zeroize::zeroize(&mut base_priv_key);

    state.relay_client.trigger_backup_sync();
    state.solana_watcher.invalidate_balance_cache(None).await;
    if let Ok(sol_addr) = {
        let mut vault = state.vault.lock().await;
        vault.get_solana_address()
    } {
        let watcher = state.solana_watcher.clone();
        tokio::spawn(async move {
            let _ = watcher.get_sol_balance(&sol_addr).await;
            let _ = watcher.get_spl_token_balance(&sol_addr, watcher.usdc_mint()).await;
        });
    }
}

pub async fn perform_switch_account(
    state: &AppState,
    index: u32,
) -> Result<crate::wallet::keystore::AccountSummary, String> {
    let (account, base_priv_key) = {
        let mut vault = state.vault.lock().await;
        let acc = vault.switch_account(index)?;
        let bpk = vault.get_base_priv_key()?;
        (acc, bpk)
    };

    sync_runtime_after_account_change(state, &account.address, base_priv_key).await;
    Ok(account)
}

pub async fn perform_delete_account(
    state: &AppState,
    index: u32,
) -> Result<crate::wallet::keystore::AccountSummary, String> {
    // Refuse deletion if vault metadata/records cannot be read, only 1 account remains, or account has active swaps/balances
    let ((tru_addr, sol_addr), acc_records): ((String, String), Vec<crate::wallet::keystore::SwapRecord>) = {
        let mut vault = state.vault.lock().await;
        let accs = vault
            .get_accounts()
            .map_err(|e| format!("Failed to read vault accounts before deletion: {}", e))?;
        if accs.len() <= 1 {
            return Err("Cannot delete the only remaining account in the vault.".to_string());
        }
        let acc = accs
            .into_iter()
            .find(|a| a.index == index)
            .ok_or_else(|| format!("Account index {} not found in vault.", index))?;
        let recs = vault
            .load_records()
            .map_err(|e| format!("Failed to load swap records before deletion: {}", e))?
            .into_iter()
            .filter(|r| r.account_index == index)
            .collect();
        ((acc.address, acc.solana_address), recs)
    };
    let active_swap_count = acc_records.iter().filter(|r| r.status == 0).count();
    if active_swap_count > 0 {
        return Err(format!(
            "Cannot delete account with {} active swap(s) or open order(s). Please settle or cancel them first.",
            active_swap_count
        ));
    }
    {
        let verified = state.block_scanner.verified_height();
        let target = state.block_scanner.target_height();
        if verified == 0 || target == 0 || verified < target || state.block_scanner.is_scanning() {
            return Err(format!(
                "Cannot verify TRU balance before account deletion while TRU blockchain is syncing ({}/{}). Please wait for full sync first.",
                verified, target
            ));
        }

        let utxos = state.block_scanner.get_spendable_utxos_for_address(&tru_addr).await;
        let spendable_atoms: u64 = utxos.iter().map(|u| u.amount_atoms).sum();
        let all_tru_atoms = state
            .block_scanner
            .get_total_and_unconfirmed_atoms_for_address(&tru_addr)
            .await;
        let tru_atoms = spendable_atoms.max(all_tru_atoms);
        if tru_atoms > 0 {
            return Err(format!(
                "Cannot delete account with non-zero TRU balance ({:.8} TRU). Please withdraw or transfer funds first.",
                crate::core::units::atoms_to_tru(tru_atoms)
            ));
        }

        let rpc_timeout = std::time::Duration::from_millis(4000);
        let evm_fut = async {
            let signer = state.swap_engine.get_evm_signer_for_account(index).await.map_err(|e| {
                format!(
                    "Unable to verify Base balances before account deletion ({}). Retry when Base RPC is configured.",
                    e
                )
            })?;
            let (eth_res, usdc_res, pending_res) = tokio::join!(
                tokio::time::timeout(rpc_timeout, signer.get_eth_balance_wei(None)),
                tokio::time::timeout(rpc_timeout, signer.get_usdc_balance_atomic(None)),
                tokio::time::timeout(rpc_timeout, signer.get_pending_withdrawal(None)),
            );
            let eth_wei = match eth_res {
                Ok(Ok(v)) => v,
                _ => {
                    return Err(
                        "Unable to verify Base ETH balance before deletion (RPC timeout/error). Refusing deletion to protect funds."
                            .to_string(),
                    );
                }
            };
            if eth_wei > 0 {
                return Err(format!(
                    "Cannot delete account with non-zero Base ETH balance ({:.6} ETH). Please withdraw or transfer funds first.",
                    eth_wei as f64 / 1e18
                ));
            }
            let usdc_atomic = match usdc_res {
                Ok(Ok(v)) => v,
                _ => {
                    return Err(
                        "Unable to verify Base USDC balance before deletion (RPC timeout/error). Refusing deletion to protect funds."
                            .to_string(),
                    );
                }
            };
            if usdc_atomic > 0 {
                return Err(format!(
                    "Cannot delete account with non-zero Base USDC balance ({:.2} USDC). Please withdraw or transfer funds first.",
                    crate::core::units::atomic_to_usdc(usdc_atomic)
                ));
            }
            let pending_base = match pending_res {
                Ok(Ok(v)) => v,
                _ => {
                    return Err(
                        "Unable to verify Base pending withdrawals before deletion (RPC timeout/error). Refusing deletion to protect funds."
                            .to_string(),
                    );
                }
            };
            if pending_base > 0 {
                return Err(format!(
                    "Cannot delete account with claimable Base pending withdrawal ({:.2} USDC). Please withdraw pending funds first.",
                    crate::core::units::atomic_to_usdc(pending_base as u64)
                ));
            }
            Ok::<(), String>(())
        };

        let sol_fut = async {
            if !sol_addr.is_empty() {
                let cached_sol = state.solana_watcher.get_cached_sol_balance(&sol_addr).await;
                if let Some(bal) = cached_sol.filter(|v| *v > 0.0) {
                    return Err(format!(
                        "Cannot delete account with non-zero Solana SOL balance ({:.6} SOL). Please withdraw or transfer funds first.",
                        bal
                    ));
                }
                let sol_lamports = match tokio::time::timeout(rpc_timeout, state.solana_watcher.get_balance(&sol_addr)).await {
                    Ok(Ok(v)) => v,
                    _ => {
                        return Err(
                            "Unable to verify Solana SOL balance before deletion (RPC timeout/error). Refusing deletion to protect funds."
                                .to_string(),
                        );
                    }
                };
                if sol_lamports > 0 {
                    return Err(format!(
                        "Cannot delete account with non-zero Solana SOL balance ({:.6} SOL). Please withdraw or transfer funds first.",
                        sol_lamports as f64 / 1e9
                    ));
                }

                let cached_usdc = state
                    .solana_watcher
                    .get_cached_spl_token_balance(&sol_addr, &state.config.solana_usdc_mint)
                    .await;
                if let Some(bal) = cached_usdc.filter(|v| *v > 0.0) {
                    return Err(format!(
                        "Cannot delete account with non-zero Solana USDC balance ({:.2} USDC). Please withdraw or transfer funds first.",
                        bal
                    ));
                }
                let sol_usdc = match tokio::time::timeout(
                    rpc_timeout,
                    state
                        .solana_watcher
                        .get_spl_token_balance_atomic(&sol_addr, &state.config.solana_usdc_mint),
                )
                .await
                {
                    Ok(Ok(v)) => v,
                    _ => {
                        return Err(
                            "Unable to verify Solana USDC balance before deletion (RPC timeout/error). Refusing deletion to protect funds."
                                .to_string(),
                        );
                    }
                };
                if sol_usdc > 0 {
                    return Err(format!(
                        "Cannot delete account with non-zero Solana USDC balance ({:.2} USDC). Please withdraw or transfer funds first.",
                        crate::core::units::atomic_to_usdc(sol_usdc)
                    ));
                }
            }
            for rec in acc_records.iter().filter(|r| r.is_solana() && r.swap_id != [0u8; 32]) {
                match tokio::time::timeout(
                    rpc_timeout,
                    state.solana_watcher.get_pending_withdrawal_info(rec.swap_id),
                )
                .await
                {
                    Ok(Ok(Some(_))) => {
                        return Err(format!(
                            "Cannot delete account with claimable Solana pending withdrawal (swap 0x{}...). Please withdraw pending funds first.",
                            &hex::encode(rec.swap_id)[..8]
                        ));
                    }
                    Ok(Ok(None)) => {}
                    _ => {
                        return Err(
                            "Unable to verify Solana pending withdrawals before deletion (RPC timeout/error). Refusing deletion to protect funds."
                                .to_string(),
                        );
                    }
                }
            }
            Ok::<(), String>(())
        };

        let (evm_chk, sol_chk) = tokio::join!(evm_fut, sol_fut);
        evm_chk?;
        sol_chk?;
    }

    let (active_acc, base_priv_key) = {
        let mut vault = state.vault.lock().await;
        let acc = vault.delete_account(index)?;
        let bpk = vault.get_base_priv_key()?;
        (acc, bpk)
    };

    state.swap_engine.invalidate_evm_signer_cache().await;
    sync_runtime_after_account_change(state, &active_acc.address, base_priv_key).await;
    Ok(active_acc)
}

pub async fn perform_import_seed(
    state: &AppState,
    phrase: &str,
    derivation_index: Option<u32>,
    name: Option<String>,
) -> Result<(String, String, crate::wallet::keystore::AccountSummary), String> {
    let (tru_addr, base_addr, base_priv_key, acc) = {
        let mut vault = state.vault.lock().await;
        let acc = vault.import_seed_phrase(phrase, derivation_index, name)?;
        let bpk = vault.get_base_priv_key()?;
        (acc.address.clone(), acc.base_address.clone(), bpk, acc)
    };

    state.swap_engine.invalidate_evm_signer_cache().await;
    sync_runtime_after_account_change(state, &tru_addr, base_priv_key).await;
    Ok((tru_addr, base_addr, acc))
}

pub async fn get_vault_accounts(
    State(state): State<AppState>,
) -> impl IntoResponse {
    let mut vault = state.vault.lock().await;
    match vault.get_accounts() {
        Ok(accounts) => (
            StatusCode::OK,
            axum::Json(serde_json::json!({
                "status": "ok",
                "accounts": accounts
            })),
        ),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            axum::Json(serde_json::json!({
                "status": "error",
                "message": e
            })),
        ),
    }
}

pub async fn post_create_account(
    State(state): State<AppState>,
    Json(payload): Json<crate::api::routes::CreateAccountRequest>,
) -> impl IntoResponse {
    let mut vault = state.vault.lock().await;
    match vault.create_account(payload.name) {
        Ok(account) => (
            StatusCode::OK,
            axum::Json(serde_json::json!({
                "status": "ok",
                "account": account
            })),
        ),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            axum::Json(serde_json::json!({
                "status": "error",
                "message": e
            })),
        ),
    }
}

pub async fn post_switch_account(
    State(state): State<AppState>,
    Json(payload): Json<crate::api::routes::SwitchAccountRequest>,
) -> impl IntoResponse {
    match perform_switch_account(&state, payload.index).await {
        Ok(account) => (
            StatusCode::OK,
            axum::Json(serde_json::json!({
                "status": "ok",
                "account": account
            })),
        ),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            axum::Json(serde_json::json!({
                "status": "error",
                "message": e
            })),
        ),
    }
}

pub async fn post_delete_account(
    State(state): State<AppState>,
    Json(payload): Json<crate::api::routes::SwitchAccountRequest>,
) -> impl IntoResponse {
    match perform_delete_account(&state, payload.index).await {
        Ok(account) => (
            StatusCode::OK,
            axum::Json(serde_json::json!({
                "status": "ok",
                "active_account": account
            })),
        ),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            axum::Json(serde_json::json!({
                "status": "error",
                "message": e
            })),
        ),
    }
}

pub async fn post_rename_account(
    State(state): State<AppState>,
    Json(payload): Json<crate::api::routes::RenameAccountRequest>,
) -> impl IntoResponse {
    let mut vault = state.vault.lock().await;
    match vault.rename_account(payload.index, &payload.name) {
        Ok(account) => (
            StatusCode::OK,
            axum::Json(serde_json::json!({
                "status": "ok",
                "account": account
            })),
        ),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            axum::Json(serde_json::json!({
                "status": "error",
                "message": e
            })),
        ),
    }
}

pub async fn post_import_seed(
    State(state): State<AppState>,
    Json(mut payload): Json<crate::api::routes::ImportSeedRequest>,
) -> impl IntoResponse {
    let res = perform_import_seed(&state, &payload.phrase, payload.derivation_index, payload.name).await;
    zeroize::Zeroize::zeroize(&mut payload.phrase);
    match res {
        Ok((tru_addr, base_addr, acc)) => (
            StatusCode::OK,
            axum::Json(serde_json::json!({
                "status": "ok",
                "tru_address": tru_addr,
                "base_address": base_addr,
                "account": acc,
            })),
        ),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            axum::Json(serde_json::json!({
                "status": "error",
                "message": e
            })),
        ),
    }
}

static LAST_PREVIEW_SEC: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static PREVIEW_COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Shared seed-derivation preview helper used by both HTTP `POST /api/vault/derive-preview`
/// and WebSocket `req_derive_preview`: enforces rate limit, 12/24-word check, normalization,
/// and zeroization of raw & normalized seed phrases on all exit paths.
pub(crate) fn derive_preview_accounts(
    raw_phrase: &mut String,
    offset_opt: Option<u32>,
    count_opt: Option<u32>,
) -> Result<(u32, Vec<serde_json::Value>), (StatusCode, String)> {
    let now_sec = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let last = LAST_PREVIEW_SEC.swap(now_sec, std::sync::atomic::Ordering::Relaxed);
    if last == now_sec {
        if PREVIEW_COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed) >= 5 {
            zeroize::Zeroize::zeroize(raw_phrase);
            return Err((
                StatusCode::TOO_MANY_REQUESTS,
                "Too many derive requests, rate limit is 5 per second".to_string(),
            ));
        }
    } else {
        PREVIEW_COUNT.store(1, std::sync::atomic::Ordering::Relaxed);
    }

    let words = raw_phrase.split_whitespace().count();
    if words != 12 && words != 24 {
        zeroize::Zeroize::zeroize(raw_phrase);
        return Err((
            StatusCode::BAD_REQUEST,
            format!("Invalid phrase: expected 12 or 24 words, got {}", words),
        ));
    }

    let offset = offset_opt.unwrap_or(0).min(999);
    let count = count_opt.unwrap_or(10).min(10);
    let end = offset.saturating_add(count).min(1000);
    let mut previews = Vec::new();
    let mut phrase = crate::wallet::keystore::accounts::import::normalize_seed_phrase(raw_phrase);
    zeroize::Zeroize::zeroize(raw_phrase);
    for i in offset..end {
        if let (Ok(mut tru_kp), Ok((mut base_priv, base_addr)), Ok(sol_addr)) = (
            crate::core::keys::derive_tru_wallet_from_mnemonic_index(&phrase, i),
            crate::core::keys::derive_base_wallet_from_mnemonic_index(&phrase, i),
            crate::core::keys::derive_solana_address_from_mnemonic_index(&phrase, i),
        ) {
            previews.push(serde_json::json!({
                "index": i,
                "base_address": base_addr,
                "tru_address": tru_kp.address,
                "solana_address": sol_addr,
            }));
            zeroize::Zeroize::zeroize(&mut tru_kp.priv_key);
            zeroize::Zeroize::zeroize(&mut base_priv);
        }
    }
    zeroize::Zeroize::zeroize(&mut phrase);

    if previews.is_empty() {
        Err((
            StatusCode::BAD_REQUEST,
            "Failed to derive keys from seed phrase".to_string(),
        ))
    } else {
        Ok((offset, previews))
    }
}

pub async fn post_derive_preview(
    Json(mut payload): Json<crate::api::routes::DerivePreviewRequest>,
) -> impl IntoResponse {
    match derive_preview_accounts(&mut payload.phrase, payload.offset, payload.count) {
        Ok((offset, previews)) => (
            StatusCode::OK,
            axum::Json(serde_json::json!({ "status": "ok", "offset": offset, "accounts": previews })),
        ),
        Err((status, msg)) => (
            status,
            axum::Json(serde_json::json!({ "status": "error", "message": msg })),
        ),
    }
}
