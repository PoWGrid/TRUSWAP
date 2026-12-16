use std::collections::HashMap;

use crate::api::routes::AppState;
use crate::swap::orderbook::UnifiedOrder;
use crate::wallet::SwapRecord;

/// Resolves the on-chain counter-chain lock tx hash for `clean_hash` or its mapped `base_swap_id`.
fn lookup_base_lock_tx(
    clean_hash: &str,
    base_swap_id: Option<&String>,
    base_lock_tx_map: &HashMap<String, String>,
) -> Option<String> {
    base_lock_tx_map.get(clean_hash).cloned().or_else(|| {
        base_swap_id.and_then(|id| {
            let c = id.strip_prefix("0x").unwrap_or(id).to_lowercase();
            base_lock_tx_map
                .get(&c)
                .cloned()
                .or_else(|| base_lock_tx_map.get(id).cloned())
        })
    })
}

#[allow(clippy::too_many_arguments)]
pub async fn append_pending_vault_swaps(
    enriched: &mut Vec<serde_json::Value>,
    state: &AppState,
    vault_records: &[SwapRecord],
    base_swap_map: &HashMap<String, String>,
    base_lock_tx_map: &HashMap<String, String>,
    tru_lock_tx_map: &HashMap<String, String>,
    taker_base_map: &HashMap<String, String>,
    now_sec: u64,
) {
    let mut mempool_htlc_map: HashMap<String, (String, Option<u32>)> = HashMap::new();
    for mem_tx in state.block_scanner.get_verified_mempool().await {
        if mem_tx.is_htlc {
            if let Some(h160) = mem_tx.htlc_hash160 {
                let clean_h = h160.trim_start_matches("0x").to_lowercase();
                mempool_htlc_map
                    .entry(clean_h)
                    .or_insert((mem_tx.txid, mem_tx.htlc_timelock));
            }
        }
    }

    for rec in vault_records {
        let clean_hash = hex::encode(rec.hash160).to_lowercase();
        let has_tru_lock =
            tru_lock_tx_map.contains_key(&clean_hash) || mempool_htlc_map.contains_key(&clean_hash);
        let base_swap_id = base_swap_map.get(&clean_hash).cloned();
        let base_lock_tx = lookup_base_lock_tx(&clean_hash, base_swap_id.as_ref(), base_lock_tx_map);
        let has_base_lock = base_lock_tx.is_some();
        let is_order_matched = state
            .orderbook
            .get_order_by_hash(&clean_hash)
            .await
            .map(|o| o.is_matched)
            .unwrap_or(false);

        if rec.status == 0 && (rec.step >= 2 || has_tru_lock || has_base_lock || is_order_matched) {
            let already_included = enriched.iter().any(|s| {
                s.get("hash160_hex")
                    .and_then(|h| h.as_str())
                    .map(|h| h.trim_start_matches("0x").to_lowercase() == clean_hash)
                    .unwrap_or(false)
            });

            if !already_included {
                let mempool_htlc = mempool_htlc_map.get(&clean_hash);
                let tru_tx = tru_lock_tx_map
                    .get(&clean_hash)
                    .cloned()
                    .or_else(|| mempool_htlc.map(|(txid, _)| txid.clone()))
                    .unwrap_or_default();
                let effective_timelock = if rec.timelock > 0 {
                    rec.timelock
                } else {
                    mempool_htlc.and_then(|(_, tl)| *tl).unwrap_or(0)
                };

                let remaining_hours = if effective_timelock > now_sec as u32 {
                    (effective_timelock - now_sec as u32) as f64 / 3600.0
                } else {
                    0.0
                };

                let is_solana = rec.is_solana()
                    || state
                        .orderbook
                        .get_order_by_hash(&clean_hash)
                        .await
                        .map(|o| {
                            o.source_chain.to_lowercase().contains("solana")
                                || o.chain
                                    .as_deref()
                                    .unwrap_or("")
                                    .to_lowercase()
                                    .contains("solana")
                                || o.counter_chain
                                    .as_deref()
                                    .unwrap_or("")
                                    .to_lowercase()
                                    .contains("solana")
                                || o.maker_solana_address.is_some()
                                || o.taker_solana_address.is_some()
                        })
                        .unwrap_or(false);

                let is_matched = rec.step >= 2 || is_order_matched;

                let taker_addr = taker_base_map.get(&clean_hash).cloned().or_else(|| {
                    if rec.secret == [0u8; 32]
                        && !rec.beneficiary.is_empty()
                        && !rec.beneficiary.starts_with("chain:")
                    {
                        Some(rec.beneficiary.clone())
                    } else {
                        None
                    }
                });

                let syn_swap = serde_json::json!({
                    "txid": tru_tx,
                    "vout": 0,
                    "block_height": 0,
                    "confirmations": 0,
                    "status": "Active",
                    "hash160_hex": clean_hash,
                    "chain": if is_solana { "solana" } else { "base" },
                    "is_matched": is_matched,
                    "amount_tru": crate::core::units::atoms_to_tru(rec.tru_atoms),
                    "amount_usdc": crate::core::units::atomic_to_usdc(rec.usdc_atomic),
                    "timelock": effective_timelock,
                    "is_mine": true,
                    "is_safe": false,
                    "is_spent": false,
                    "has_secret": rec.secret != [0u8; 32],
                    "vault_status": rec.status,
                    "vault_step": rec.step,
                    "direction": rec.direction,
                    "base_claimed": false,
                    "base_swap_id": base_swap_id,
                    "solana_swap_id": if is_solana { base_swap_id.clone() } else { None },
                    "base_lock_tx": base_lock_tx,
                    "taker_base": taker_addr,
                    "hours_remaining": remaining_hours
                });
                enriched.push(syn_swap);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn append_mempool_swaps(
    enriched: &mut Vec<serde_json::Value>,
    state: &AppState,
    vault_records: &[SwapRecord],
    base_swap_map: &HashMap<String, String>,
    base_lock_tx_map: &HashMap<String, String>,
    base_orders: &[UnifiedOrder],
    taker_base_map: &HashMap<String, String>,
    now_sec: u64,
) {
    let mempool_entries = state.block_scanner.get_verified_mempool().await;
    for mem_tx in &mempool_entries {
        if mem_tx.is_htlc {
            if let Some(ref h160) = mem_tx.htlc_hash160 {
                let clean_h = h160.trim_start_matches("0x").to_lowercase();
                let already_included = enriched.iter().any(|s| {
                    s.get("hash160_hex")
                        .and_then(|h| h.as_str())
                        .map(|h| h.trim_start_matches("0x").to_lowercase() == clean_h)
                        .unwrap_or(false)
                });
                if !already_included {
                    let local_rec = vault_records
                        .iter()
                        .find(|r| hex::encode(r.hash160).to_lowercase() == clean_h);
                    let is_mine = local_rec.is_some() || mem_tx.is_vault_related;
                    let base_swap_id = base_swap_map.get(&clean_h).cloned();
                    let base_lock_tx = lookup_base_lock_tx(&clean_h, base_swap_id.as_ref(), base_lock_tx_map);
                    let base_ord = base_orders
                        .iter()
                        .find(|o| o.hash160_hex.to_lowercase() == clean_h);
                    let usdc_amt = base_ord
                        .map(|o| o.amount_usdc)
                        .or_else(|| local_rec.map(|r| crate::core::units::atomic_to_usdc(r.usdc_atomic)))
                        .unwrap_or(mem_tx.target_amount_tru);
                    let taker_base = local_rec
                        .map(|r| r.beneficiary.clone())
                        .filter(|b| !b.is_empty())
                        .or_else(|| taker_base_map.get(&clean_h).cloned())
                        .or_else(|| base_ord.and_then(|o| o.taker_base_address.clone()))
                        .unwrap_or_default();
                    let remaining_hours = mem_tx
                        .htlc_timelock
                        .map(|tl| {
                            if tl > now_sec as u32 {
                                (tl - now_sec as u32) as f64 / 3600.0
                            } else {
                                0.0
                            }
                        })
                        .unwrap_or(4.0);

                    let rec_has_sec = local_rec.map(|r| r.secret != [0u8; 32]).unwrap_or(false);
                    let direction = local_rec.map(|r| r.direction).unwrap_or(1);
                    let vault_step = local_rec.map(|r| r.step).unwrap_or(2);
                    let is_solana = local_rec.map(|r| r.is_solana()).unwrap_or(false)
                        || (!taker_base.is_empty()
                            && !taker_base.starts_with("0x")
                            && !taker_base.starts_with("chain:")
                            && crate::core::keys::base58_decode(&taker_base)
                                .map(|b| b.len() == 32)
                                .unwrap_or(false))
                        || base_ord
                            .map(|o| {
                                o.chain.as_deref().unwrap_or("").to_lowercase().contains("solana")
                                    || o.source_chain.to_lowercase().contains("solana")
                            })
                            .unwrap_or(false);

                    let syn_swap = serde_json::json!({
                        "txid": mem_tx.txid,
                        "vout": 0,
                        "block_height": 0,
                        "confirmations": 0,
                        "status": "Active",
                        "chain": if is_solana { "solana" } else { "base" },
                        "hash160_hex": clean_h,
                        "amount_tru": mem_tx.target_amount_tru,
                        "amount_usdc": usdc_amt,
                        "timelock": mem_tx.htlc_timelock.unwrap_or(0),
                        "is_mine": is_mine,
                        "is_safe": false,
                        "is_spent": false,
                        "has_secret": rec_has_sec,
                        "vault_status": 0,
                        "vault_step": vault_step,
                        "direction": direction,
                        "base_claimed": false,
                        "base_swap_id": base_swap_id,
                        "solana_swap_id": if is_solana { base_swap_id.clone() } else { None },
                        "base_lock_tx": base_lock_tx,
                        "taker_base": taker_base,
                        "hours_remaining": remaining_hours
                    });
                    enriched.push(syn_swap);
                }
            }
        }
    }
}
