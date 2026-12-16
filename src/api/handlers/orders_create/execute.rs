use crate::api::routes::{AppState, CreateOrderRequest};
use crate::swap::orderbook::{OrderSide, UnifiedOrder};
use super::dispatch::{dispatch_signed_order, OrderSignKeys};
use super::validation::{validate_buy_balance, validate_sell_balance};

fn parse_order_side(side: Option<&str>) -> Result<bool, String> {
    match side.map(str::trim) {
        None | Some("") => Ok(false),
        Some(s)
            if s.eq_ignore_ascii_case("BUY_TRU")
                || s.eq_ignore_ascii_case("BUY")
                || s.eq_ignore_ascii_case("BuyTruWithBaseUsdc")
                || s.eq_ignore_ascii_case("BuyTruWithSolanaUsdc") =>
        {
            Ok(true)
        }
        Some(s)
            if s.eq_ignore_ascii_case("SELL_TRU")
                || s.eq_ignore_ascii_case("SELL")
                || s.eq_ignore_ascii_case("SellTruForBaseUsdc")
                || s.eq_ignore_ascii_case("SellTruForSolanaUsdc") =>
        {
            Ok(false)
        }
        Some(other) => Err(format!("Unsupported order side: {}", other)),
    }
}

pub async fn execute_create_order(
    state: &AppState,
    payload: CreateOrderRequest,
) -> Result<serde_json::Value, String> {
    if payload.amount_tru <= 0.0 || payload.amount_tru.is_nan() || payload.amount_tru.is_infinite()
    {
        return Err("Order amount_tru must be a positive finite number greater than 0".to_string());
    }
    if payload.amount_usdc <= 0.0
        || payload.amount_usdc.is_nan()
        || payload.amount_usdc.is_infinite()
    {
        return Err(
            "Order amount_usdc must be a positive finite number greater than 0".to_string(),
        );
    }

    let tru_atoms = crate::core::units::tru_to_atoms(payload.amount_tru)
        .map_err(|e| format!("Invalid amount_tru: {}", e))?;
    let usdc_atomic = crate::core::units::usdc_to_atomic(payload.amount_usdc)
        .map_err(|e| format!("Invalid amount_usdc: {}", e))?;
    if tru_atoms < crate::wallet::vault::client::TruLiteClient::DUST_LIMIT_ATOMS {
        return Err(format!(
            "Order amount_tru must be at least {} atoms",
            crate::wallet::vault::client::TruLiteClient::DUST_LIMIT_ATOMS
        ));
    }
    if usdc_atomic < crate::config::constants::MIN_ORDER_USDC_ATOMIC {
        return Err(format!(
            "Order amount_usdc must be at least {:.2} USDC",
            crate::config::constants::MIN_ORDER_USDC
        ));
    }
    let tl = payload.timelock_hours.unwrap_or(24).max(12);

    let is_buy = parse_order_side(payload.side.as_deref())?;

    let is_solana = match payload.counter_chain.as_deref() {
        Some(chain) => chain.to_lowercase().contains("solana"),
        None => payload.maker_solana_address.is_some() && payload.maker_base_address.is_none(),
    };

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    let relay_connected = state
        .relay_client
        .is_connected
        .load(std::sync::atomic::Ordering::Relaxed);
    let active_ids: std::collections::HashSet<String> = if relay_connected {
        state.orderbook.get_all_order_keys().await
    } else {
        std::collections::HashSet::new()
    };

    let (
        existing_records,
        maker_tru_pubkey,
        maker_tru_addr,
        maker_base_addr,
        maker_sol_addr,
        tru_priv_key,
        base_priv_key,
        sol_priv_key,
        target_acc,
    ) = {
        let mut vault_lock = state.vault.lock().await;
        let mut records = vault_lock.load_records().unwrap_or_default();
        let mut modified = false;
        for r in &mut records {
            if r.step == 4 && r.status == 0 {
                r.status = 1;
                modified = true;
            }
        }
        if relay_connected {
            let mut bases = std::collections::HashSet::new();
            let mut solanas = std::collections::HashSet::new();
            for acc in vault_lock.get_accounts().unwrap_or_default() {
                if !acc.base_address.is_empty() {
                    bases.insert(acc.base_address.to_lowercase());
                }
                if !acc.solana_address.is_empty() {
                    solanas.insert(acc.solana_address);
                }
            }
            if let Ok(b) = vault_lock.get_base_address() {
                bases.insert(b.to_lowercase());
            }
            if let Ok(s) = vault_lock.get_solana_address() {
                solanas.insert(s);
            }
            let pruned = crate::swap::engine::offers::prune_unlisted_step1_reservations(
                &mut records,
                &active_ids,
                &bases,
                &solanas,
                now,
            );
            for rec_id in &pruned {
                tracing::info!(
                    "[BALANCE-GUARD] Automatically pruned unlisted maker reservation 0x{}",
                    &rec_id[..rec_id.len().min(8)]
                );
            }
            if !pruned.is_empty() {
                modified = true;
            }
        }
        if modified {
            let _ = vault_lock.save_records(&records);
        }

        let target_acc = payload.account_index.unwrap_or_else(|| vault_lock.get_active_account_index());
        let (t_key, pk_hex, addr) = vault_lock
            .get_account_tru_key(target_acc)
            .map(|(pk, a, pubk)| (Some(zeroize::Zeroizing::new(pk)), hex::encode(pubk), a))
            .map_err(|e| format!("Failed to load TRU signing key for account {}: {}", target_acc, e))?;
        let (b_key, b_addr) = vault_lock
            .get_account_base_key(target_acc)
            .map(|(k, a)| (Some(zeroize::Zeroizing::new(k)), a))
            .map_err(|e| format!("Failed to load Base signing key for account {}: {}", target_acc, e))?;
        let (s_key, s_addr) = if is_solana {
            vault_lock
                .get_account_solana_key(target_acc)
                .map(|(k, a)| (Some(zeroize::Zeroizing::new(k)), a))
                .map_err(|e| format!("Failed to load Solana signing key for account {}: {}", target_acc, e))?
        } else {
            vault_lock
                .get_account_solana_key(target_acc)
                .map(|(k, a)| (Some(zeroize::Zeroizing::new(k)), a))
                .unwrap_or_default()
        };

        (
            records,
            pk_hex,
            addr,
            b_addr,
            s_addr,
            t_key,
            b_key,
            s_key,
            target_acc,
        )
    };

    let effective_base_addr = payload
        .maker_base_address
        .clone()
        .unwrap_or_else(|| maker_base_addr.clone());
    let effective_sol_addr = payload
        .maker_solana_address
        .clone()
        .unwrap_or_else(|| maker_sol_addr.clone());

    if !is_buy {
        validate_sell_balance(
            state,
            &existing_records,
            tru_atoms,
            is_solana,
            &effective_sol_addr,
            target_acc,
        )
        .await?;
    } else {
        validate_buy_balance(
            state,
            &existing_records,
            payload.amount_usdc,
            is_solana,
            &effective_sol_addr,
            target_acc,
        )
        .await?;
    }

    let result = if is_buy {
        state
            .swap_engine
            .initiate_buy_offer(tru_atoms, usdc_atomic, tl, payload.maker_base_address.clone(), payload.account_index)
            .await
    } else {
        state
            .swap_engine
            .initiate_tru_offer(tru_atoms, usdc_atomic, tl, payload.maker_base_address.clone(), payload.account_index)
            .await
    };

    match result {
        Ok(rec) => {
            let chain_str = if is_solana {
                "solana".to_string()
            } else {
                "base".to_string()
            };

            if is_solana {
                let mut v = state.vault.lock().await;
                if let Ok(mut recs) = v.load_records() {
                    if let Some(r) = recs.iter_mut().find(|r| r.swap_id == rec.swap_id) {
                        if is_buy {
                            r.beneficiary = "chain:solana".to_string();
                        } else {
                            r.beneficiary = effective_sol_addr.clone();
                        }
                    }
                    let _ = v.save_records(&recs);
                }
            }

            let order_id = hex::encode(rec.swap_id);
            let src_chain_str = if is_solana {
                "TRUSwap-Relay-Solana".to_string()
            } else {
                "TRUSwap-Relay".to_string()
            };
            state
                .orderbook
                .upsert_unified_order(UnifiedOrder {
                    id: order_id.clone(),
                    side: if is_buy {
                        OrderSide::BuyTruWithBaseUsdc
                    } else {
                        OrderSide::SellTruForBaseUsdc
                    },
                    amount_tru: payload.amount_tru,
                    amount_usdc: payload.amount_usdc,
                    hash160_hex: hex::encode(rec.hash160),
                    timelock: rec.timelock,
                    source_chain: src_chain_str,
                    is_active: true,
                    is_matched: false,
                    maker_base_address: if !is_solana {
                        Some(effective_base_addr.clone())
                    } else {
                        None
                    },
                    maker_solana_address: if is_solana {
                        Some(effective_sol_addr.clone())
                    } else {
                        None
                    },
                    maker_tru_pubkey: if maker_tru_pubkey.is_empty() {
                        None
                    } else {
                        Some(maker_tru_pubkey.clone())
                    },
                    taker_tru_pubkey: None,
                    taker_base_address: None,
                    taker_solana_address: None,
                    counter_chain: Some(chain_str.clone()),
                    chain: Some(chain_str.clone()),
                })
                .await;

            let keys = OrderSignKeys {
                tru_priv_key: tru_priv_key.as_deref(),
                base_priv_key: base_priv_key.as_deref(),
                sol_priv_key: sol_priv_key.as_deref(),
                maker_tru_pubkey: &maker_tru_pubkey,
                maker_tru_addr: &maker_tru_addr,
                effective_base_addr: &effective_base_addr,
                effective_sol_addr: &effective_sol_addr,
            };

            dispatch_signed_order(state, &payload, &rec, is_buy, is_solana, keys).await
        }
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::parse_order_side;

    #[test]
    fn test_parse_order_side_supports_base_solana_and_rejects_unknown() {
        assert_eq!(parse_order_side(None), Ok(false));
        assert_eq!(parse_order_side(Some("SELL_TRU")), Ok(false));
        assert_eq!(parse_order_side(Some("SellTruForSolanaUsdc")), Ok(false));
        assert_eq!(parse_order_side(Some("BUY")), Ok(true));
        assert_eq!(parse_order_side(Some("BUY_TRU")), Ok(true));
        assert_eq!(parse_order_side(Some("BuyTruWithBaseUsdc")), Ok(true));
        assert_eq!(parse_order_side(Some("BuyTruWithSolanaUsdc")), Ok(true));
        assert!(parse_order_side(Some("INVALID_SIDE")).is_err());
    }
}

