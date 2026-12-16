use crate::api::routes::{AppState, CreateOrderRequest};
use crate::wallet::keystore::SwapRecord;

pub struct OrderSignKeys<'a> {
    pub tru_priv_key: Option<&'a [u8; 32]>,
    pub base_priv_key: Option<&'a [u8; 32]>,
    pub sol_priv_key: Option<&'a [u8; 32]>,
    pub maker_tru_pubkey: &'a str,
    pub maker_tru_addr: &'a str,
    pub effective_base_addr: &'a str,
    pub effective_sol_addr: &'a str,
}

pub async fn dispatch_signed_order(
    state: &AppState,
    payload: &CreateOrderRequest,
    rec: &SwapRecord,
    is_buy: bool,
    is_solana: bool,
    keys: OrderSignKeys<'_>,
) -> Result<serde_json::Value, String> {
    let order_id = hex::encode(rec.swap_id);
    let chain_str = if is_solana {
        "solana".to_string()
    } else {
        "base".to_string()
    };
    let side_enum = if is_buy {
        crate::relay::protocol::RelayOrderSide::BuyTru
    } else {
        crate::relay::protocol::RelayOrderSide::SellTru
    };
    let hash160_hex = hex::encode(rec.hash160);
    let relay_dom = crate::relay::crypto::config_relay_domain(&state.config);
    let counter_addr = if is_solana {
        keys.effective_sol_addr
    } else {
        keys.effective_base_addr
    };
    let canonical_msg = crate::relay::crypto::canonical_order_message(
        &order_id,
        side_enum.as_str(),
        &chain_str,
        payload.amount_tru,
        payload.amount_usdc,
        &hash160_hex,
        rec.timelock,
        keys.maker_tru_addr,
        counter_addr,
        &relay_dom,
    );

    let sig_tru = keys
        .tru_priv_key
        .and_then(|tpk| crate::relay::crypto::sign_tru_message(&canonical_msg, tpk).ok());

    let sig_base = if !is_solana {
        keys.base_priv_key
            .and_then(|bpk| crate::relay::crypto::sign_personal_message(&canonical_msg, bpk).ok())
            .unwrap_or_default()
    } else {
        String::new()
    };

    let sig_solana = if is_solana {
        keys.sol_priv_key
            .and_then(|spk| crate::relay::crypto::sign_solana_message(&canonical_msg, spk).ok())
    } else {
        None
    };

    if sig_tru.is_some() || !sig_base.is_empty() || sig_solana.is_some() {
        let signed_payload = crate::relay::protocol::SignedOrderPayload {
            order_id: order_id.clone(),
            side: side_enum,
            amount_tru: payload.amount_tru,
            amount_usdc: payload.amount_usdc,
            hash160_hex,
            timelock: rec.timelock,
            maker_tru_address: keys.maker_tru_addr.to_string(),
            maker_tru_pubkey: if keys.maker_tru_pubkey.is_empty() {
                None
            } else {
                Some(keys.maker_tru_pubkey.to_string())
            },
            maker_base_address: if !is_solana {
                keys.effective_base_addr.to_string()
            } else {
                String::new()
            },
            maker_solana_address: if is_solana {
                Some(keys.effective_sol_addr.to_string())
            } else {
                None
            },
            chain: chain_str,
            signature_base: sig_base,
            signature_solana: sig_solana,
            signature_tru: sig_tru,
            created_at: Some(rec.created_at),
        };

        match state
            .relay_client
            .submit_order_with_ack(signed_payload, std::time::Duration::from_secs(8))
            .await
        {
            Ok(()) => {
                tracing::info!(
                    "[RELAY-DISPATCH] Order {} confirmed and registered by Relay mesh",
                    order_id
                );
            }
            Err(e) => {
                tracing::warn!(
                    "[RELAY-DISPATCH] Order {} rejected by Relay mesh: {}",
                    order_id,
                    e
                );
                {
                    let mut vault_lock = state.vault.lock().await;
                    if let Ok(mut records) = vault_lock.load_records() {
                        records.retain(|r| r.swap_id != rec.swap_id);
                        let _ = vault_lock.save_records(&records);
                    }
                }
                state.orderbook.cancel_order(&order_id).await;
                return Err(format!("Order rejected by Relay mesh: {}", e));
            }
        }
    } else {
        {
            let mut vault_lock = state.vault.lock().await;
            if let Ok(mut records) = vault_lock.load_records() {
                records.retain(|r| r.swap_id != rec.swap_id);
                let _ = vault_lock.save_records(&records);
            }
        }
        state.orderbook.cancel_order(&order_id).await;
        return Err(
            "Failed to sign order: No private keys (TRU, Base, or Solana) found in vault"
                .to_string(),
        );
    }

    let _ = state.ui_events.send(serde_json::json!({
        "type": "order_added",
        "data": {
            "id": hex::encode(rec.swap_id),
            "order_id": hex::encode(rec.swap_id),
            "side": if is_buy { "BUY_TRU" } else { "SELL_TRU" },
            "amount_tru": payload.amount_tru,
            "amount_usdc": payload.amount_usdc,
            "hash160_hex": hex::encode(rec.hash160),
            "timelock": rec.timelock,
            "source_chain": if is_solana { "TRUSwap-Relay-Solana" } else { "TRUSwap-Relay" },
            "counter_chain": if is_solana { "solana" } else { "base" },
            "chain": if is_solana { "solana" } else { "base" },
            "maker_base_address": if !is_solana { Some(keys.effective_base_addr) } else { None },
            "maker_solana_address": if is_solana { Some(keys.effective_sol_addr) } else { None },
            "maker_tru_address": keys.maker_tru_addr,
            "maker_tru_pubkey": if keys.maker_tru_pubkey.is_empty() { None } else { Some(keys.maker_tru_pubkey) },
            "is_matched": false,
            "is_active": true,
        }
    }));

    Ok(serde_json::json!({
        "success": true,
        "swap_id": hex::encode(rec.swap_id),
        "hash160": hex::encode(rec.hash160),
        "timelock": rec.timelock,
        "amount_tru": payload.amount_tru,
        "amount_usdc": payload.amount_usdc,
        "maker_tru_pubkey": if keys.maker_tru_pubkey.is_empty() { None } else { Some(keys.maker_tru_pubkey) },
    }))
}

