use super::types::{ensure_no_active_swap_conflict, TakeContext};

pub async fn take_buy_order(ctx: TakeContext<'_>) -> Result<serde_json::Value, String> {
    let payload = ctx.build_take_payload();
    let TakeContext {
        state,
        order,
        is_solana,
        hash_bytes,
        our_tru_pubkey,
        our_tru_addr,
        our_base_addr,
        our_sol_addr,
        signature_base: _,
        signature_solana: _,
        signature_tru: _,
        chain_str: _,
        account_index,
    } = ctx;

    if our_tru_addr.trim().is_empty() {
        return Err("Missing resolved TRU account address for balance check".to_string());
    }
    let utxos = state.block_scanner.get_spendable_utxos_for_address(&our_tru_addr).await;
    let verified_h = state.block_scanner.verified_height();
    let spendable: u64 = utxos
        .iter()
        .filter(|u| u.block_height > 0 && verified_h >= u.block_height as u64)
        .map(|u| u.amount_atoms)
        .fold(0u64, u64::saturating_add);
    let required_atoms = crate::core::units::tru_to_atoms(order.amount_tru).map_err(|e| format!("Invalid order amount: {}", e))?;

    let existing_records = {
        let vault = state.vault.lock().await;
        vault.load_records().unwrap_or_default()
    };
    ensure_no_active_swap_conflict(&existing_records, &hash_bytes)?;
    let required_fee_buffer = 500u64;
    let allocated_tru_atoms = crate::api::handlers::orders_create::validation::allocated_tru_sell_atoms(
        &existing_records,
        account_index,
        required_fee_buffer,
    );
    let total_required = allocated_tru_atoms
        .saturating_add(required_atoms)
        .saturating_add(required_fee_buffer);
    if total_required > spendable {
        let have_tru = crate::core::units::atoms_to_tru(spendable);
        let alloc_tru = crate::core::units::atoms_to_tru(allocated_tru_atoms);
        let max_tru = crate::core::units::atoms_to_tru(
            spendable
                .saturating_sub(allocated_tru_atoms)
                .saturating_sub(required_fee_buffer),
        );
        return Err(format!(
            "Insufficient confirmed TRU balance to take order: have {:.8} TRU ({:.8} TRU allocated in active sell orders), maximum sellable is {:.8} TRU (requires ~{} atoms for network fee & claim buffer)",
            have_tru, alloc_tru, max_tru, required_fee_buffer
        ));
    }

    if !is_solana {
        if our_base_addr.is_empty() {
            return Err("No Base address found in vault to take Base order".to_string());
        }
        let signer = state
            .swap_engine
            .get_evm_signer_for_account(account_index)
            .await
            .map_err(|e| format!("Failed to initialize Base signer for account {}: {}", account_index, e))?;
        crate::api::handlers::orders_create::validation::validate_base_eth_gas_for_order(
            &signer,
            &existing_records,
            account_index,
            false,
            true,
        )
        .await?;
    } else {
        if our_sol_addr.is_empty() {
            return Err("No Solana address found in vault to take Solana order".to_string());
        }
        crate::api::handlers::orders_create::validation::validate_seller_solana_claim_sol(
            state,
            &existing_records,
            account_index,
            &our_sol_addr,
            true,
        )
        .await?;
    }

    let maker_tru_pubkey = match order.maker_tru_pubkey.as_deref() {
        Some(pk) if !pk.is_empty() => pk.to_string(),
        _ => return Err("Maker TRU pubkey unknown for this order".to_string()),
    };

    {
        let v = state.vault.lock().await;
        let recs = v.load_records().unwrap_or_default();
        ensure_no_active_swap_conflict(&recs, &hash_bytes)?;
    }
    if let Err(e) = state
        .relay_client
        .take_order(payload, std::time::Duration::from_secs(6))
        .await
    {
        tracing::warn!("[RELAY-DISPATCH] Relay rejected TakeOrder: {}", e);
        return Err(format!("Relay rejected take: {}", e));
    }
    tracing::info!("[RELAY-DISPATCH] Relay accepted TakeOrder for {}", order.id);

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

    let record = crate::wallet::keystore::SwapRecord {
        swap_id: swap_id_bytes,
        secret: [0u8; 32],
        hash160: hash_bytes,
        direction: 1,
        step: 2,
        status: 0,
        tru_atoms: crate::core::units::tru_to_atoms(order.amount_tru).unwrap_or(0),
        usdc_atomic: crate::core::units::usdc_to_atomic(order.amount_usdc).unwrap_or(0),
        timelock: (now as u32) + 14400,
        created_at: now,
        beneficiary: if is_solana {
            our_sol_addr.clone()
        } else {
            our_base_addr.clone()
        },
        account_index,
    };

    {
        let mut v = state.vault.lock().await;
        let mut recs = v.load_records().unwrap_or_default();
        ensure_no_active_swap_conflict(&recs, &hash_bytes)?;
        if let Some(pos) = recs.iter().position(|r| r.hash160 == hash_bytes) {
            zeroize::Zeroize::zeroize(&mut recs[pos].secret);
            recs[pos] = record;
        } else {
            recs.push(record);
        }
        v.save_records(&recs)
            .map_err(|e| format!("Failed to persist swap record: {}", e))?;
        let _ = v.set_counterparty_pubkey(hash_bytes, &maker_tru_pubkey);
    }

    state.orderbook.register_pubkey(&maker_tru_pubkey).await;
    state.orderbook.register_pubkey(&our_tru_pubkey).await;
    state
        .orderbook
        .set_maker_pubkey(&order.hash160_hex, &maker_tru_pubkey)
        .await;
    state
        .orderbook
        .set_maker_pubkey(&order.id, &maker_tru_pubkey)
        .await;
    state
        .orderbook
        .set_taker_pubkey(&order.hash160_hex, &our_tru_pubkey)
        .await;
    state
        .orderbook
        .set_taker_pubkey(&order.id, &our_tru_pubkey)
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

    let dest_chain = if is_solana { "Solana" } else { "Base" };
    state
        .tui
        .log(format!(
            "[Seller Zero-Trust Guard] Order accepted! Awaiting Buyer's deposit of {:.2} USDC in {} HTLC before locking {:.4} TRU on chain...",
            order.amount_usdc, dest_chain, order.amount_tru
        ))
        .await;

    Ok(serde_json::json!({
        "success": true,
        "message": format!(
            "Order matched! Monitoring {}: {:.4} TRU will be locked on TRU chain automatically once Buyer locks {:.2} USDC on {}.",
            dest_chain,
            order.amount_tru,
            order.amount_usdc,
            dest_chain
        )
    }))
}

