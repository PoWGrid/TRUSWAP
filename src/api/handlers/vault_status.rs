use axum::{
    extract::State,
    http::{header, HeaderValue, StatusCode},
    response::IntoResponse,
};

use crate::api::routes::AppState;

pub async fn fetch_raw_vault_status(state: &AppState) -> crate::api::codec::RawVaultStatus {
    let address = if let Some(addr) = state.block_scanner.vault_address().await {
        addr
    } else {
        state.tru_client.get_or_create_swap_address().await
    };
    let utxos = state.block_scanner.get_vault_utxos().await;
    let current_height = state.block_scanner.verified_height();

    let mut confirmed_atoms = 0u64;
    let mut unconfirmed_atoms = 0u64;
    let mut mempool_count = 0u32;
    let mut raw_utxos = Vec::with_capacity(utxos.len());

    for u in utxos {
        let confs = if u.block_height > 0 && current_height >= u.block_height as u64 {
            current_height - u.block_height as u64 + 1
        } else {
            0
        };
        if confs > 0 {
            confirmed_atoms += u.amount_atoms;
        } else {
            unconfirmed_atoms += u.amount_atoms;
            mempool_count += 1;
        }

        let mut txid_raw = [0u8; 32];
        if let Ok(b) = hex::decode(&u.txid) {
            if b.len() == 32 {
                txid_raw.copy_from_slice(&b);
            }
        }

        raw_utxos.push(crate::api::codec::RawUtxo {
            txid: txid_raw,
            vout: u.vout,
            amount_atoms: u.amount_atoms,
            height: u.block_height as u64,
        });
    }

    crate::api::codec::RawVaultStatus {
        address,
        confirmed_atoms,
        unconfirmed_atoms,
        mempool_count,
        utxos: raw_utxos,
    }
}

pub async fn build_vault_status_json(state: &AppState) -> serde_json::Value {
    let raw = fetch_raw_vault_status(state).await;
    let total_atoms = raw.confirmed_atoms + raw.unconfirmed_atoms;
    let (kp_pubkey, _, hw_status_desc, cipher_desc) = {
        let mut vault = state.vault.lock().await;
        let (desc, cipher) = match vault.hw_status {
            crate::wallet::hw_keystore::HwKeyStatus::Tpm2HardwareSealed => ("TPM 2.0 (Hardware)", "AES-256-GCM (TPM 2.0)"),
            crate::wallet::hw_keystore::HwKeyStatus::AndroidKeyStoreSealed => ("Android KeyStore (TEE)", "AES-256-GCM (KeyStore)"),
            crate::wallet::hw_keystore::HwKeyStatus::WindowsDpapiSealed => ("Windows DPAPI (OS User Protection)", "Windows DPAPI (OS Key)"),
            crate::wallet::hw_keystore::HwKeyStatus::MachineHardwareSealed => ("Hardware Bound (CPU/MB)", "AES-256-GCM (Hardware)"),
            crate::wallet::hw_keystore::HwKeyStatus::PasswordArgon2id => ("Argon2id (Memory)", "AES-256-GCM (Argon2id)"),
        };
        let pubkey_hex = vault
            .get_pub_key()
            .map(hex::encode)
            .unwrap_or_default();
        (pubkey_hex, raw.address.clone(), desc, cipher)
    };
    let utxos_json: Vec<_> = raw.utxos.iter().map(|u| {
        let confs = if u.height > 0 && state.block_scanner.verified_height() >= u.height {
            state.block_scanner.verified_height() - u.height + 1
        } else {
            0
        };
        serde_json::json!({
            "txid": hex::encode(u.txid),
            "vout": u.vout,
            "amount_atoms": u.amount_atoms,
            "amount_tru": crate::core::units::atoms_to_tru(u.amount_atoms),
            "block_height": u.height,
            "confirmations": confs,
            "is_mempool": confs == 0,
        })
    }).collect();

    let (active_idx, existing_records) = {
        let v = state.vault.lock().await;
        (v.get_active_account_index(), v.load_records().unwrap_or_default())
    };
    let allocated_tru_atoms = crate::api::handlers::orders_create::validation::allocated_tru_sell_atoms(
        &existing_records,
        active_idx,
        1000,
    );
    let allocated_base_usdc_atomic = crate::api::handlers::orders_create::validation::allocated_usdc_buy_atomic(
        &existing_records,
        active_idx,
        false,
    );
    let allocated_solana_usdc_atomic = crate::api::handlers::orders_create::validation::allocated_usdc_buy_atomic(
        &existing_records,
        active_idx,
        true,
    );
    let reserved_solana_sol_lamports = crate::api::handlers::orders_create::validation::reserved_solana_sol_lamports(
        &existing_records,
        active_idx,
        crate::relay::solana_watcher::types::DEFAULT_MIN_SOL_LAMPORTS,
        crate::relay::solana_watcher::types::MIN_SOL_CLAIM_LAMPORTS,
    );

    let (has_base_lock, has_base_claim_or_refund) =
        crate::api::handlers::orders_create::validation::active_base_gas_needs(
            &existing_records,
            active_idx,
        );

    let (base_address, base_eth_balance, base_usdc_balance, base_pending_usdc, reserved_base_eth_gas_wei) = if let Ok(signer) = state.swap_engine.get_evm_signer_for_account(active_idx).await {
        let eth = signer.get_cached_or_fetch_eth_balance(None).await.unwrap_or(0.0);
        let usdc = signer.get_cached_or_fetch_usdc_balance(None).await.unwrap_or(0.0);
        let pending = signer
            .get_pending_withdrawal(None)
            .await
            .map(|p| crate::core::units::atomic_to_usdc(p as u64))
            .unwrap_or(0.0);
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
        let reserved_wei = crate::api::handlers::orders_create::validation::reserved_base_eth_gas_wei(
            &existing_records,
            active_idx,
            lock_gas_wei,
            claim_gas_wei,
        );
        (signer.address().to_string(), eth, usdc, pending, reserved_wei)
    } else {
        let mut vault = state.vault.lock().await;
        let addr = vault.get_base_address().unwrap_or_default();
        let reserved_wei = crate::api::handlers::orders_create::validation::reserved_base_eth_gas_wei(
            &existing_records,
            active_idx,
            30_000_000_000_000,
            20_000_000_000_000,
        );
        (addr, 0.0, 0.0, 0.0, reserved_wei)
    };

    let (solana_address, solana_sol_balance, solana_usdc_balance) = {
        let mut vault = state.vault.lock().await;
        let addr = vault.get_solana_address().unwrap_or_default();
        drop(vault);
        if !addr.is_empty() {
            let sol = if let Some(cached) = state.solana_watcher.get_cached_sol_balance(&addr).await {
                cached
            } else {
                state.solana_watcher.get_sol_balance(&addr).await.unwrap_or(0.0)
            };
            let usdc = if let Some(cached) = state.solana_watcher.get_cached_spl_token_balance(&addr, &state.config.solana_usdc_mint).await {
                cached
            } else {
                state.solana_watcher.get_spl_token_balance(&addr, &state.config.solana_usdc_mint).await.unwrap_or(0.0)
            };
            (addr, sol, usdc)
        } else {
            (String::new(), 0.0, 0.0)
        }
    };

    let base_eth_wei = crate::core::units::eth_to_wei(base_eth_balance).unwrap_or(0);
    let base_usdc_atomic = crate::core::units::usdc_to_atomic(base_usdc_balance).unwrap_or(0);
    let base_pending_usdc_atomic = crate::core::units::usdc_to_atomic(base_pending_usdc).unwrap_or(0);
    let solana_sol_lamports = crate::core::units::sol_to_lamports(solana_sol_balance).unwrap_or(0);
    let solana_usdc_atomic = crate::core::units::usdc_to_atomic(solana_usdc_balance).unwrap_or(0);

    let mut payload = serde_json::json!({
        "address": raw.address,
        "pubkey": kp_pubkey,
        "balance_atoms": total_atoms,
        "balance_tru": crate::core::units::atoms_to_tru(total_atoms),
        "confirmed_atoms": raw.confirmed_atoms,
        "confirmed_tru": crate::core::units::atoms_to_tru(raw.confirmed_atoms),
        "unconfirmed_atoms": raw.unconfirmed_atoms,
        "unconfirmed_tru": crate::core::units::atoms_to_tru(raw.unconfirmed_atoms),
        "base_address": base_address,
        "base_eth_balance": base_eth_balance,
        "base_eth_wei": base_eth_wei.to_string(),
        "base_usdc_balance": base_usdc_balance,
        "base_usdc_atomic": base_usdc_atomic,
        "base_pending_usdc": base_pending_usdc,
        "base_pending_usdc_atomic": base_pending_usdc_atomic,
        "solana_address": solana_address,
        "solana_sol_balance": solana_sol_balance,
        "solana_sol_lamports": solana_sol_lamports,
        "solana_usdc_balance": solana_usdc_balance,
        "solana_usdc_atomic": solana_usdc_atomic,
        "solana_htlc_program_id": state.config.solana_htlc_program_id,
        "solana_usdc_mint": state.config.solana_usdc_mint,
        "solana_rpc_url": state.config.solana_rpc_url,
        "is_testnet": state.config.is_testnet,
        "chain_id": state.config.chain_id().as_u64(),
        "network_name": state.config.network_name(),
        "explorer_url": state.config.explorer_url(),
        "base_htlc_contract": state.config.base_htlc_contract,
        "base_usdc_contract": state.config.base_usdc_contract,
        "relay_node_url": state.config.relay_node_url.clone(),
        "hw_security_status": hw_status_desc,
        "cipher_status": cipher_desc,
        "tpm_warning": if hw_status_desc == "Hardware Bound (CPU/MB)" {
            #[cfg(all(target_os = "linux", not(target_os = "android")))]
            {
                if crate::wallet::hw_keystore::HardwareKeystore::check_linux_tpm2_status() == crate::wallet::hw_keystore::LinuxTpm2Status::PermissionDenied {
                    Some("TPM 2.0 detected on machine, but /dev/tpmrm0 access denied (missing group 'tss'). Run via systemd or 'sg tss'.".to_string())
                } else {
                    None
                }
            }
            #[cfg(any(not(target_os = "linux"), target_os = "android"))]
            {
                None::<String>
            }
        } else {
            None::<String>
        },
        "utxo_count": utxos_json.len(),
        "mempool_count": raw.mempool_count,
        "utxos": utxos_json,
    });
    if let Some(obj) = payload.as_object_mut() {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let (ram_lock_status, anti_dump_status) = ("mlock + MADV_DONTDUMP", "PR_SET_DUMPABLE=0");
        #[cfg(target_os = "windows")]
        let (ram_lock_status, anti_dump_status) = ("VirtualLock", "N/A (Windows)");
        #[cfg(not(any(target_os = "linux", target_os = "android", target_os = "windows")))]
        let (ram_lock_status, anti_dump_status) = ("Not active", "Not active");

        obj.insert("allocated_tru_atoms".to_string(), serde_json::json!(allocated_tru_atoms));
        obj.insert("allocated_tru".to_string(), serde_json::json!(crate::core::units::atoms_to_tru(allocated_tru_atoms)));
        obj.insert("allocated_base_usdc_atomic".to_string(), serde_json::json!(allocated_base_usdc_atomic));
        obj.insert("allocated_base_usdc".to_string(), serde_json::json!(crate::core::units::atomic_to_usdc(allocated_base_usdc_atomic)));
        obj.insert("allocated_solana_usdc_atomic".to_string(), serde_json::json!(allocated_solana_usdc_atomic));
        obj.insert("allocated_solana_usdc".to_string(), serde_json::json!(crate::core::units::atomic_to_usdc(allocated_solana_usdc_atomic)));
        obj.insert("reserved_base_eth_gas_wei".to_string(), serde_json::json!(reserved_base_eth_gas_wei.to_string()));
        obj.insert("reserved_base_eth".to_string(), serde_json::json!(crate::core::units::wei_to_eth(reserved_base_eth_gas_wei)));
        let sol_prio_micro = std::env::var("SOLANA_PRIORITY_FEE_MICROLAMPORTS")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .map(|v| v.clamp(0, 500_000))
            .unwrap_or(crate::chains::solana::types::MAX_SOLANA_PRIORITY_FEE_MICROLAMPORTS);
        let estimated_sol_transfer_fee_lamports = 5_000u64.saturating_add(
            crate::chains::solana::types::estimate_priority_fee_lamports(
                crate::chains::solana::types::DEFAULT_SOLANA_TRANSFER_CU_LIMIT,
                sol_prio_micro,
            ),
        );
        obj.insert("reserved_solana_sol_lamports".to_string(), serde_json::json!(reserved_solana_sol_lamports));
        obj.insert("reserved_solana_sol".to_string(), serde_json::json!(crate::core::units::lamports_to_sol(reserved_solana_sol_lamports)));
        obj.insert("estimated_sol_transfer_fee_lamports".to_string(), serde_json::json!(estimated_sol_transfer_fee_lamports));
        obj.insert("estimated_sol_transfer_fee".to_string(), serde_json::json!(crate::core::units::lamports_to_sol(estimated_sol_transfer_fee_lamports)));
        obj.insert("ram_lock_status".to_string(), serde_json::json!(ram_lock_status));
        obj.insert("anti_dump_status".to_string(), serde_json::json!(anti_dump_status));
    }
    payload
}

pub async fn get_vault_status(State(state): State<AppState>) -> impl IntoResponse {
    axum::Json(build_vault_status_json(&state).await)
}

pub async fn post_secure_flag(
    axum::Json(payload): axum::Json<crate::api::routes::SecureFlagRequest>,
) -> impl IntoResponse {
    let applied = crate::android::set_secure_flag(payload.secure);
    (
        StatusCode::OK,
        axum::Json(serde_json::json!({
            "status": "ok",
            "secure": payload.secure,
            "applied": applied
        })),
    )
}

pub async fn get_vault_export(
    State(state): State<AppState>,
) -> impl IntoResponse {
    crate::android::set_secure_flag(true);
    let mut vault = state.vault.lock().await;
    let resp = match vault.export_wallet() {
        Ok(export) => (
            StatusCode::OK,
            axum::Json(serde_json::json!({
                "status": "ok",
                "export": export
            })),
        )
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            axum::Json(serde_json::json!({
                "status": "error",
                "message": e
            })),
        )
            .into_response(),
    };
    let mut resp = resp;
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, no-cache, must-revalidate"),
    );
    resp.headers_mut()
        .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    resp
}

