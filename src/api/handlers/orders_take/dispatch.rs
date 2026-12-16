use axum::{
    extract::{Json, State},
    http::StatusCode,
    response::IntoResponse,
};

use crate::api::routes::AppState;
use super::super::types::TakeOrderRequest;
use super::types::TakeContext;
use super::buyer::take_sell_order;
use super::seller::take_buy_order;

pub async fn execute_take_order(
    state: &AppState,
    payload: TakeOrderRequest,
) -> Result<serde_json::Value, String> {
    let clean_hash = super::super::htlc_lock_common::normalize_hex_hash(
        payload.hash160.as_deref().unwrap_or(""),
    );
    let clean_id = super::super::htlc_lock_common::normalize_hex_hash(
        payload.order_id.as_deref().unwrap_or(""),
    );

    // 1. Find order in orderbook
    let order = if !clean_hash.is_empty() {
        state.orderbook.get_order_by_hash(&clean_hash).await
    } else if !clean_id.is_empty() {
        state.orderbook.get_order_by_hash(&clean_id).await
    } else {
        None
    };

    let order = match order {
        Some(o) => o,
        None => return Err("Order not found in orderbook".to_string()),
    };

    // 2. Fetch our local vault credentials
    let (our_tru_pubkey, our_tru_addr, our_base_addr, our_sol_addr, mut our_tru_priv, mut our_base_priv, mut our_sol_priv, target_acc_idx, all_tru, all_base, all_sol) = {
        let mut v = state.vault.lock().await;
        let acc_idx = payload.account_index.unwrap_or_else(|| v.get_active_account_index());
        let (t_priv, pk, addr) = match v.get_account_tru_key(acc_idx) {
            Ok((k, a, pubk)) if !a.trim().is_empty() => (Some(k), hex::encode(pubk), a),
            Ok(_) => return Err(format!("Vault account {} has an empty TRU address", acc_idx)),
            Err(e) => return Err(format!("Invalid account_index {}: {}", acc_idx, e)),
        };
        let (b_key, base) = v.get_account_base_key(acc_idx).map(|(k, a)| (Some(k), a)).unwrap_or_default();
        let (s_key, sol) = v.get_account_solana_key(acc_idx).map(|(k, a)| (Some(k), a)).unwrap_or_default();
        let (mut b_set, mut s_set, mut t_set) = (
            std::collections::HashSet::new(),
            std::collections::HashSet::new(),
            std::collections::HashSet::new(),
        );
        if let Ok(accs) = v.get_accounts() {
            for a in accs {
                if !a.base_address.is_empty() { b_set.insert(a.base_address.to_lowercase()); }
                if !a.solana_address.is_empty() { s_set.insert(a.solana_address); }
                if !a.address.is_empty() { t_set.insert(a.address); }
            }
        }
        if let Ok(b) = v.get_base_address() { b_set.insert(b.to_lowercase()); }
        if let Ok(s) = v.get_solana_address() { s_set.insert(s); }
        if let Ok(t) = v.get_address() { t_set.insert(t); }
        (pk, addr, base, sol, t_priv, b_key, s_key, acc_idx, t_set, b_set, s_set)
    };

    let mut is_self_trade = false;
    if let Some(ref pk) = order.maker_tru_pubkey {
        let canonical_maker_tru = crate::relay::crypto::normalize_to_tru_address(pk);
        if all_tru.contains(&canonical_maker_tru) || all_tru.contains(pk) {
            is_self_trade = true;
        }
    }
    if let Some(ref mb) = order.maker_base_address {
        let clean_mb = mb.trim().to_lowercase();
        let hex_mb = format!("0x{}", clean_mb.trim_start_matches("0x"));
        if all_base.contains(&clean_mb) || all_base.contains(&hex_mb) {
            is_self_trade = true;
        }
    }
    if let Some(ref ms) = order.maker_solana_address {
        let clean_ms = ms.trim();
        if all_sol.contains(clean_ms) || all_sol.contains(ms) {
            is_self_trade = true;
        }
    }
    if is_self_trade {
        if let Some(ref mut k) = our_tru_priv { zeroize::Zeroize::zeroize(k); }
        if let Some(ref mut k) = our_base_priv { zeroize::Zeroize::zeroize(k); }
        if let Some(ref mut k) = our_sol_priv { zeroize::Zeroize::zeroize(k); }
        return Err("Self-trade prohibited: cannot take an order created by your own wallet".to_string());
    }

    let is_solana = order.source_chain.to_lowercase().contains("solana")
        || order.chain.as_deref().unwrap_or("").to_lowercase().contains("solana")
        || order.counter_chain.as_deref().unwrap_or("").to_lowercase().contains("solana")
        || order.maker_solana_address.is_some();

    let chain_str = if is_solana {
        "solana".to_string()
    } else {
        "base".to_string()
    };

    let relay_dom = crate::relay::crypto::config_relay_domain(&state.config);
    let canonical_take_msg = if is_solana {
        crate::relay::crypto::canonical_take_message_solana(
            &order.id,
            &our_sol_addr,
            &our_tru_addr,
            &relay_dom,
        )
    } else {
        crate::relay::crypto::canonical_take_message(
            &order.id,
            &our_base_addr,
            &our_tru_addr,
            &relay_dom,
        )
    };

    let signature_tru = our_tru_priv
        .as_ref()
        .and_then(|tpk| crate::relay::crypto::sign_tru_message(&canonical_take_msg, tpk).ok());

    let signature_base = if !is_solana {
        our_base_priv.as_ref().and_then(|bpk| {
            crate::relay::crypto::sign_personal_message(&canonical_take_msg, bpk).ok()
        })
    } else {
        None
    };

    let signature_solana = if is_solana {
        our_sol_priv.as_ref().and_then(|spk| {
            crate::relay::crypto::sign_solana_message(&canonical_take_msg, spk).ok()
        })
    } else {
        None
    };

    if let Some(ref mut k) = our_tru_priv { zeroize::Zeroize::zeroize(k); }
    if let Some(ref mut k) = our_base_priv { zeroize::Zeroize::zeroize(k); }
    if let Some(ref mut k) = our_sol_priv { zeroize::Zeroize::zeroize(k); }

    if signature_tru.is_none() && signature_base.is_none() && signature_solana.is_none() {
        return Err("Cannot take order: No private keys found in vault".to_string());
    }

    if signature_tru.is_none() {
        return Err("Cannot take order: Missing TRU private key in vault to sign take".to_string());
    }

    if is_solana {
        if signature_solana.is_none() {
            return Err(
                "Cannot take Solana order: Missing Solana private key in vault to sign take"
                    .to_string(),
            );
        }
    } else if signature_base.is_none() {
        return Err(
            "Cannot take Base order: Missing Base private key in vault to sign take".to_string(),
        );
    }

    let hash_bytes = match hex::decode(&order.hash160_hex) {
        Ok(b) if b.len() == 20 => {
            let mut arr = [0u8; 20];
            arr.copy_from_slice(&b);
            arr
        }
        _ => return Err("Invalid order hash160".to_string()),
    };
    if !crate::core::keys::is_valid_swap_hash160(&hash_bytes) {
        return Err("Invalid or forbidden zero-secret order hash160".to_string());
    }

    if order.amount_tru <= 0.0
        || order.amount_tru.is_nan()
        || order.amount_tru.is_infinite()
        || order.amount_usdc <= 0.0
        || order.amount_usdc.is_nan()
        || order.amount_usdc.is_infinite()
    {
        return Err("Cannot take order: Invalid non-finite or non-positive order amounts".to_string());
    }

    let ctx = TakeContext {
        state,
        order,
        is_solana,
        hash_bytes,
        our_tru_pubkey,
        our_tru_addr,
        our_base_addr,
        our_sol_addr,
        signature_base,
        signature_solana,
        signature_tru,
        chain_str,
        account_index: target_acc_idx,
    };

    match ctx.order.side {
        crate::swap::orderbook::OrderSide::SellTruForBaseUsdc => take_sell_order(ctx).await,
        crate::swap::orderbook::OrderSide::BuyTruWithBaseUsdc => take_buy_order(ctx).await,
    }
}

pub async fn post_take_order(
    State(state): State<AppState>,
    Json(payload): Json<TakeOrderRequest>,
) -> impl IntoResponse {
    match execute_take_order(&state, payload).await {
        Ok(v) => (StatusCode::OK, axum::Json(v)),
        Err(e) => (
            StatusCode::BAD_REQUEST,
            axum::Json(serde_json::json!({ "success": false, "error": e })),
        ),
    }
}

