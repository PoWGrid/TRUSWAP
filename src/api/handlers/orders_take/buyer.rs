use super::types::{ensure_no_active_swap_conflict, TakeContext};

pub async fn take_sell_order(ctx: TakeContext<'_>) -> Result<serde_json::Value, String> {
    let payload = ctx.build_take_payload();
    let TakeContext {
        state,
        order,
        is_solana,
        hash_bytes,
        our_tru_pubkey,
        our_tru_addr: _,
        our_base_addr,
        our_sol_addr,
        signature_base: _,
        signature_solana: _,
        signature_tru: _,
        chain_str: _,
        account_index,
    } = ctx;

    let existing_records = {
        let vault = state.vault.lock().await;
        vault.load_records().unwrap_or_default()
    };
    ensure_no_active_swap_conflict(&existing_records, &hash_bytes)?;
    let allocated_usdc_atomic = crate::api::handlers::orders_create::validation::allocated_usdc_buy_atomic(
        &existing_records,
        account_index,
        is_solana,
    );

    if !is_solana {
        if our_base_addr.is_empty() {
            return Err("No Base address found in vault to take Base order".to_string());
        }
        let signer = state
            .swap_engine
            .get_evm_signer_for_account(account_index)
            .await
            .map_err(|e| format!("Failed to initialize Base signer for account {}: {}", account_index, e))?;
        let req_atomic = crate::core::units::usdc_to_atomic(order.amount_usdc)
            .map_err(|e| format!("Invalid order amount: {}", e))?;
        let total_needed_atomic = allocated_usdc_atomic.saturating_add(req_atomic);
        let bal_atomic = match signer.get_usdc_balance_atomic(None).await {
            Ok(b) => b,
            Err(e) => {
                return Err(format!(
                    "Failed to verify Base USDC balance via RPC: {}. Please retry.",
                    e
                ));
            }
        };
        if total_needed_atomic > bal_atomic {
            let allocated_usdc = crate::core::units::atomic_to_usdc(allocated_usdc_atomic);
            let avail_usdc = crate::core::units::atomic_to_usdc(bal_atomic.saturating_sub(allocated_usdc_atomic));
            return Err(format!(
                "Insufficient Base USDC balance to take order: have {:.2} USDC ({:.2} USDC allocated in active orders, {:.2} USDC available), need {:.2} USDC",
                crate::core::units::atomic_to_usdc(bal_atomic), allocated_usdc, avail_usdc, order.amount_usdc
            ));
        }
        crate::api::handlers::orders_create::validation::validate_base_eth_gas_for_order(
            &signer,
            &existing_records,
            account_index,
            true,
            true,
        )
        .await?;
    } else {
        if our_sol_addr.is_empty() {
            return Err("No Solana address found in vault to take Solana order".to_string());
        }
        let req_atomic = crate::core::units::usdc_to_atomic(order.amount_usdc)
            .map_err(|e| format!("Invalid order amount: {}", e))?;
        let total_needed_atomic = allocated_usdc_atomic.saturating_add(req_atomic);
        let usdc_atomic = match state
            .solana_watcher
            .get_spl_token_balance_atomic_live(&our_sol_addr, &state.config.solana_usdc_mint)
            .await
        {
            Ok(b) => b,
            Err(e) => {
                return Err(format!(
                    "Failed to verify Solana USDC balance via RPC: {}. Please retry.",
                    e
                ))
            }
        };
        if total_needed_atomic > usdc_atomic {
            let allocated_usdc = crate::core::units::atomic_to_usdc(allocated_usdc_atomic);
            let avail_usdc = crate::core::units::atomic_to_usdc(usdc_atomic.saturating_sub(allocated_usdc_atomic));
            return Err(format!(
                "Insufficient Solana USDC balance to take order: have {:.2} USDC ({:.2} USDC allocated in active orders, {:.2} USDC available), need {:.2} USDC",
                crate::core::units::atomic_to_usdc(usdc_atomic), allocated_usdc, avail_usdc, order.amount_usdc
            ));
        }
        crate::api::handlers::orders_create::validation::validate_solana_buyer_lock_sol(
            state,
            &existing_records,
            account_index,
            &our_sol_addr,
            true,
        )
        .await?;
    }

    let beneficiary = if !is_solana {
        match order.maker_base_address.as_deref() {
            Some(b) if !b.is_empty() => b.to_string(),
            _ => return Err("Maker Base address unknown for this order".to_string()),
        }
    } else {
        match order.maker_solana_address.as_deref() {
            Some(s) if !s.is_empty() => s.to_string(),
            _ => return Err("Maker Solana address unknown for this order".to_string()),
        }
    };

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let mut swap_id_bytes = [0u8; 32];
    if let Ok(b) = hex::decode(&order.id) {
        if b.len() == 32 {
            swap_id_bytes.copy_from_slice(&b);
        }
    }

    let mut record = crate::wallet::keystore::SwapRecord {
        swap_id: swap_id_bytes,
        secret: [0u8; 32],
        hash160: hash_bytes,
        direction: 2,
        step: 2,
        status: 0,
        tru_atoms: crate::core::units::tru_to_atoms(order.amount_tru).unwrap_or(0),
        usdc_atomic: crate::core::units::usdc_to_atomic(order.amount_usdc).unwrap_or(0),
        timelock: 0,
        created_at: now,
        beneficiary: beneficiary.clone(),
        account_index,
    };

    {
        let v = state.vault.lock().await;
        let recs = v.load_records().unwrap_or_default();
        if let Err(err) = ensure_no_active_swap_conflict(&recs, &hash_bytes) {
            zeroize::Zeroize::zeroize(&mut record.secret);
            return Err(err);
        }
    }
    if let Err(e) = state
        .relay_client
        .take_order(payload, std::time::Duration::from_secs(6))
        .await
    {
        zeroize::Zeroize::zeroize(&mut record.secret);
        tracing::warn!("[RELAY-DISPATCH] Relay rejected TakeOrder: {}", e);
        return Err(format!("Relay rejected take: {}", e));
    }
    tracing::info!("[RELAY-DISPATCH] Relay accepted TakeOrder for {}", order.id);

    {
        let mut v = state.vault.lock().await;
        let mut recs = v.load_records().unwrap_or_default();
        if let Err(err) = ensure_no_active_swap_conflict(&recs, &hash_bytes) {
            zeroize::Zeroize::zeroize(&mut record.secret);
            return Err(err);
        }
        if let Some(pos) = recs.iter().position(|r| r.hash160 == hash_bytes) {
            zeroize::Zeroize::zeroize(&mut recs[pos].secret);
            recs[pos] = record;
        } else {
            recs.push(record);
        }
        v.save_records(&recs)
            .map_err(|e| format!("Failed to persist swap record: {}", e))?;
    }

    state
        .orderbook
        .set_taker_pubkey(&order.hash160_hex, &our_tru_pubkey)
        .await;
    if is_solana {
        state
            .orderbook
            .set_taker_base(&order.hash160_hex, &our_sol_addr)
            .await;
        state
            .orderbook
            .set_taker_base(&order.id, &our_sol_addr)
            .await;
        state
            .orderbook
            .set_taker_solana(&order.hash160_hex, &our_sol_addr)
            .await;
        state
            .orderbook
            .set_taker_solana(&order.id, &our_sol_addr)
            .await;
        if let Some(ref sol) = order.maker_solana_address {
            state
                .orderbook
                .set_maker_solana(&order.hash160_hex, sol)
                .await;
            state.orderbook.set_maker_solana(&order.id, sol).await;
        }
    } else {
        state
            .orderbook
            .set_taker_base(&order.hash160_hex, &our_base_addr)
            .await;
        state
            .orderbook
            .set_taker_base(&order.id, &our_base_addr)
            .await;
    }
    state.orderbook.mark_matched(&order.hash160_hex).await;
    state.orderbook.mark_matched(&order.id).await;

    if !is_solana {
        state
            .swap_engine
            .wait_tru_safe_and_lock_base(beneficiary, order.amount_usdc, hash_bytes, (now as u32) + 14400)
            .await;
    } else {
        state
            .swap_engine
            .wait_tru_safe_and_lock_solana(beneficiary, order.amount_usdc, hash_bytes, (now as u32) + 14400)
            .await;
    }

    let dest_chain = if is_solana { "Solana" } else { "Base" };
    Ok(serde_json::json!({
        "success": true,
        "message": format!("Order matched! Monitoring TRU blockchain: {:.2} USDC will be locked on {} automatically after 6 TRU confirmations.", order.amount_usdc, dest_chain)
    }))
}

