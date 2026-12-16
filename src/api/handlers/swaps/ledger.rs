use axum::{
    extract::State,
    http::{header, HeaderValue},
    response::{IntoResponse, Response},
};

use crate::api::routes::AppState;
use crate::tru_p2p::scanner::SwapStatus;
use super::pending::{append_mempool_swaps, append_pending_vault_swaps};

pub async fn build_swaps_ledger_json(state: &AppState) -> serde_json::Value {
    let all = state.block_scanner.get_all_swaps().await;
    let scanned = state.block_scanner.scanned_height();
    let verified = state.block_scanner.verified_height();
    let target = state.block_scanner.target_height();
    let is_scanning = state.block_scanner.is_scanning();
    let tip_hash = state.block_scanner.last_verified_hash().await;
    let violations = state.block_scanner.integrity_violations();
    let duration = state.block_scanner.sync_duration_secs().await;
    let bps = state.block_scanner.sync_blocks_per_sec().await;
    let elapsed = state.block_scanner.elapsed_secs().await;
    let active_count = all
        .iter()
        .filter(|s| {
            (s.status == SwapStatus::Active || s.status == SwapStatus::ExpiringSoon) && !s.is_spent
        })
        .count();

    let (vault_records, own_tru_pubkeys) = {
        let vault = state.vault.lock().await;
        (
            vault.load_records().unwrap_or_default(),
            vault.get_all_tru_pubkeys(),
        )
    };
    let base_swap_map = state.orderbook.get_all_base_swap_ids().await;
    let base_lock_tx_map = state.orderbook.get_all_base_lock_txs().await;
    let tru_lock_tx_map = state.orderbook.get_all_tru_lock_txs().await;
    let base_claimed_set = state.orderbook.get_all_base_claimed().await;
    let taker_base_map = state.orderbook.get_all_taker_base_addresses().await;
    let secrets_map = state.orderbook.get_all_secrets().await;
    let base_orders = state.orderbook.get_active_orders().await;

    let mut enriched_swaps: Vec<serde_json::Value> = all
        .iter()
        .map(|s| {
            let mut val = serde_json::to_value(s).unwrap_or_default();
            let clean_hash = s.hash160_hex.to_lowercase();

            let local_rec = vault_records
                .iter()
                .find(|r| hex::encode(r.hash160).to_lowercase() == clean_hash);

            let base_ord = base_orders
                .iter()
                .find(|o| o.hash160_hex.to_lowercase() == clean_hash);
            let taker_base = taker_base_map
                .get(&clean_hash)
                .cloned()
                .or_else(|| base_ord.and_then(|o| o.taker_base_address.clone()));
            let is_solana_hint = local_rec
                .as_ref()
                .map(|r| r.is_solana())
                .unwrap_or(false)
                || taker_base
                    .as_ref()
                    .map(|tb| {
                        !tb.is_empty()
                            && !tb.starts_with("0x")
                            && !tb.starts_with("chain:")
                            && crate::core::keys::base58_decode(tb)
                                .map(|b| b.len() == 32)
                                .unwrap_or(false)
                    })
                    .unwrap_or(false)
                || base_ord
                    .as_ref()
                    .map(|o| {
                        o.chain.as_deref().unwrap_or("").to_lowercase().contains("solana")
                            || o.source_chain.to_lowercase().contains("solana")
                    })
                    .unwrap_or(false);
            let base_swap_id = base_swap_map.get(&clean_hash).cloned().or_else(|| {
                local_rec
                    .as_ref()
                    .filter(|r| r.step >= 3 && r.swap_id != [0u8; 32])
                    .map(|r| {
                        let hex_id = hex::encode(r.swap_id);
                        if is_solana_hint {
                            hex_id
                        } else {
                            format!("0x{}", hex_id)
                        }
                    })
            });
            let base_lock_tx = base_lock_tx_map.get(&clean_hash).cloned().or_else(|| {
                base_swap_id.as_ref().and_then(|id| {
                    let c = id.strip_prefix("0x").unwrap_or(id).to_lowercase();
                    base_lock_tx_map
                        .get(&c)
                        .cloned()
                        .or_else(|| base_lock_tx_map.get(id).cloned())
                })
            });
            let base_usdc = base_ord.map(|o| o.amount_usdc);

            let is_base_claimed = base_claimed_set.contains(&clean_hash)
                || base_claimed_set.contains(&format!("0x{}", clean_hash))
                || base_swap_id
                    .as_ref()
                    .map(|id| {
                        let c = id.strip_prefix("0x").unwrap_or(id).to_lowercase();
                        base_claimed_set.contains(&c) || base_claimed_set.contains(id)
                    })
                    .unwrap_or(false);

            let is_solana = local_rec
                .as_ref()
                .map(|r| r.is_solana())
                .unwrap_or(false)
                || taker_base
                    .as_ref()
                    .map(|tb| !tb.is_empty() && !tb.starts_with("0x") && !tb.starts_with("chain:") && crate::core::keys::base58_decode(tb).map(|b| b.len() == 32).unwrap_or(false))
                    .unwrap_or(false)
                || base_ord
                    .as_ref()
                    .map(|o| {
                        o.chain.as_deref().unwrap_or("").to_lowercase().contains("solana")
                            || o.source_chain.to_lowercase().contains("solana")
                    })
                    .unwrap_or(false);

            if let Some(obj) = val.as_object_mut() {
                obj.insert(
                    "chain".to_string(),
                    serde_json::json!(if is_solana { "solana" } else { "base" }),
                );
                obj.insert("base_claimed".to_string(), serde_json::json!(is_base_claimed));
                if let Some(bs_id) = base_swap_id {
                    obj.insert("base_swap_id".to_string(), serde_json::json!(bs_id));
                }
                if let Some(bl_tx) = base_lock_tx {
                    obj.insert("base_lock_tx".to_string(), serde_json::json!(bl_tx));
                }
                if s.txid.is_empty() {
                    if let Some(t_tx) = tru_lock_tx_map.get(&clean_hash) {
                        obj.insert("txid".to_string(), serde_json::json!(t_tx));
                    }
                }
                if let Some(usdc) = base_usdc {
                    obj.insert("amount_usdc".to_string(), serde_json::json!(usdc));
                }
                if let Some(ref tb) = taker_base {
                    obj.insert("taker_base".to_string(), serde_json::json!(tb));
                }
                if let Some(rec) = local_rec {
                    let mut effective_status = rec.status;
                    if effective_status == 2 && rec.step >= 2 && !s.is_spent {
                        effective_status = 0;
                    }
                    let is_active_mine = effective_status == 0 && !s.is_spent && !is_base_claimed;
                    obj.insert(
                        "is_mine".to_string(),
                        serde_json::json!(is_active_mine || effective_status == 1),
                    );
                    obj.insert("vault_status".to_string(), serde_json::json!(effective_status));
                    obj.insert("vault_step".to_string(), serde_json::json!(rec.step));
                    obj.insert("direction".to_string(), serde_json::json!(rec.direction));

                    let rec_has_secret = rec.secret != [0u8; 32];
                    let onchain_revealed = if s.is_spent {
                        secrets_map.get(&clean_hash).cloned().or_else(|| s.secret_hex.clone())
                    } else {
                        None
                    };
                    let has_sec = rec_has_secret || onchain_revealed.is_some();
                    obj.insert("has_secret".to_string(), serde_json::json!(has_sec));
                    // Only include already-public on-chain revealed secrets in ledger snapshots;
                    // keep unrevealed local preimages behind `/api/swaps/secret` (Cache-Control: no-store).
                    if let Some(sec) = onchain_revealed {
                        obj.insert("secret".to_string(), serde_json::json!(sec));
                    }

                    if effective_status == 3 {
                        obj.insert("status".to_string(), serde_json::json!("Aborted"));
                    } else if effective_status == 1 || is_base_claimed {
                        if s.is_spent {
                            obj.insert("status".to_string(), serde_json::json!("Claimed"));
                        }
                    } else if effective_status == 2 {
                        if s.is_spent {
                            obj.insert("status".to_string(), serde_json::json!("Refunded"));
                        } else {
                            obj.insert("status".to_string(), serde_json::json!("Expired"));
                        }
                    }
                    if rec.secret == [0u8; 32]
                        && !rec.beneficiary.is_empty()
                        && !rec.beneficiary.starts_with("chain:")
                        && !obj.contains_key("taker_base")
                    {
                        obj.insert("taker_base".to_string(), serde_json::json!(rec.beneficiary));
                    }
                    if !obj.contains_key("amount_usdc")
                        || obj.get("amount_usdc").and_then(|v| v.as_f64()).unwrap_or(0.0) == 0.0
                    {
                        obj.insert(
                            "amount_usdc".to_string(),
                            serde_json::json!(rec.usdc_atomic as f64 / 1_000_000.0),
                        );
                    }
                } else {
                    let known_secret =
                        secrets_map.get(&clean_hash).cloned().or_else(|| s.secret_hex.clone());
                    let has_sec = known_secret.is_some();
                    let sec_str = known_secret.unwrap_or_default();
                    let is_recoverable_state = (s.status == SwapStatus::Active
                        || s.status == SwapStatus::ExpiringSoon)
                        && !s.is_spent
                        && !is_base_claimed;
                    let matched_acc = if is_recoverable_state {
                        detect_orphaned_buyer_account(&s.raw_script, &own_tru_pubkeys)
                    } else {
                        None
                    };
                    if let Some(acc_idx) = matched_acc {
                        // Seed-restored Buyer swap: vault.dat lacks a local SwapRecord,
                        // but on-chain HTLC claim_pubkey belongs to a local vault account.
                        obj.insert("is_mine".to_string(), serde_json::json!(true));
                        obj.insert("direction".to_string(), serde_json::json!(2));
                        obj.insert("orphaned_recovery".to_string(), serde_json::json!(true));
                        obj.insert("matched_account_index".to_string(), serde_json::json!(acc_idx));
                    } else {
                        obj.insert("is_mine".to_string(), serde_json::json!(false));
                    }
                    obj.insert("has_secret".to_string(), serde_json::json!(has_sec));
                    obj.insert("secret".to_string(), serde_json::json!(sec_str));
                }
            }
            val
        })
        .collect();

    let now_sec = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    append_pending_vault_swaps(
        &mut enriched_swaps,
        state,
        &vault_records,
        &base_swap_map,
        &base_lock_tx_map,
        &tru_lock_tx_map,
        &taker_base_map,
        now_sec,
    )
    .await;

    append_mempool_swaps(
        &mut enriched_swaps,
        state,
        &vault_records,
        &base_swap_map,
        &base_lock_tx_map,
        &base_orders,
        &taker_base_map,
        now_sec,
    )
    .await;

    for item in enriched_swaps.iter_mut() {
        if let Some(obj) = item.as_object_mut() {
            let (auto_status, wait_reason) = classify_swap_automation_status(obj);
            obj.insert(
                "automation_status".to_string(),
                serde_json::json!(auto_status),
            );
            obj.insert("wait_reason".to_string(), serde_json::json!(wait_reason));
        }
    }

    serde_json::json!({
        "scanned_height": scanned,
        "verified_height": verified,
        "target_height": target,
        "is_scanning": is_scanning,
        "tip_hash": tip_hash,
        "integrity_violations": violations,
        "chain_integrity_ok": violations == 0,
        "sync_duration_secs": duration,
        "sync_blocks_per_sec": bps,
        "elapsed_secs": elapsed,
        "total_swaps": all.len(),
        "active_swaps": active_count,
        "swaps": enriched_swaps,
    })
}

pub async fn get_swaps_ledger(State(state): State<AppState>) -> Response {
    let mut resp = axum::Json(build_swaps_ledger_json(&state).await).into_response();
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, no-cache, must-revalidate"),
    );
    resp.headers_mut()
        .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    resp
}

/// Computes normalized autonomous state (`automation_status`, `wait_reason`) for ledger telemetry.
pub(crate) fn classify_swap_automation_status(
    obj: &serde_json::Map<String, serde_json::Value>,
) -> (&'static str, String) {
    let status = obj.get("status").and_then(|v| v.as_str()).unwrap_or("");
    let vault_status = obj.get("vault_status").and_then(|v| v.as_i64()).unwrap_or(-1);
    let direction = obj.get("direction").and_then(|v| v.as_u64()).unwrap_or(0);
    let vault_step = obj.get("vault_step").and_then(|v| v.as_u64()).unwrap_or(0);
    let confs = obj.get("confirmations").and_then(|v| v.as_u64()).unwrap_or(0);
    let is_safe = obj.get("is_safe").and_then(|v| v.as_bool()).unwrap_or(false);
    let is_spent = obj.get("is_spent").and_then(|v| v.as_bool()).unwrap_or(false);
    let base_claimed = obj.get("base_claimed").and_then(|v| v.as_bool()).unwrap_or(false);
    let has_secret = obj.get("has_secret").and_then(|v| v.as_bool()).unwrap_or(false);
    let hours_remaining = obj
        .get("hours_remaining")
        .and_then(|v| v.as_f64())
        .unwrap_or(1.0);
    let chain_raw = obj.get("chain").and_then(|v| v.as_str()).unwrap_or("base");
    let chain_label = if chain_raw.to_lowercase().contains("solana") {
        "Solana USDC"
    } else {
        "Base USDC"
    };
    let has_tru_tx = !obj
        .get("txid")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .is_empty();
    let has_counterchain = !obj
        .get("base_swap_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .is_empty()
        || !obj
            .get("solana_swap_id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .is_empty()
        || !obj
            .get("base_lock_tx")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .is_empty();

    if vault_status == 3 || status == "Aborted" {
        return ("aborted", "Swap aborted automatically — no funds locked".to_string());
    }
    if vault_status == 1 || status == "Claimed" || (is_spent && base_claimed) {
        return ("settled", "Swap settled autonomously".to_string());
    }
    if vault_status == 2 || status == "Refunded" {
        return ("refunded", "HTLC expired and refunded autonomously".to_string());
    }
    let timelock = obj.get("timelock").and_then(|v| v.as_u64()).unwrap_or(0);
    if (timelock > 0 && hours_remaining <= 0.0) || status == "Expired" {
        return (
            "auto_refunding",
            "Timelock expired — autonomous refund pending".to_string(),
        );
    }

    if (direction == 2 || direction == 0) && has_secret && has_tru_tx && !is_spent {
        if !is_safe {
            return (
                "waiting_tru_confirmations",
                format!(
                    "Waiting for TRU finality ({}/6 confirmations) before autonomous claim",
                    confs.min(6)
                ),
            );
        }
        return (
            "auto_claiming_tru",
            "TRU finality reached (6/6) — autonomous claim in progress".to_string(),
        );
    }

    if direction == 1 {
        if !has_tru_tx {
            return (
                "auto_locking_tru",
                "Matched — autonomous TRU HTLC lock queued".to_string(),
            );
        }
        if !is_safe {
            return (
                "waiting_tru_confirmations",
                format!(
                    "Confirming your TRU HTLC ({}/6) for {}",
                    confs.min(6),
                    chain_label
                ),
            );
        }
        if !has_counterchain {
            return (
                "waiting_counterparty_lock",
                format!(
                    "TRU finalized (6/6) — awaiting counterparty {} escrow",
                    chain_label
                ),
            );
        }
        if !base_claimed {
            return (
                "auto_claiming_usdc",
                format!(
                    "{} escrow verified — autonomous USDC claim in progress",
                    chain_label
                ),
            );
        }
        return (
            "settling",
            format!("{} claimed — finalizing TRU settlement", chain_label),
        );
    }

    if !has_tru_tx {
        if has_counterchain {
            return (
                "waiting_seller_tru_lock",
                format!("{} escrow locked — awaiting seller TRU HTLC", chain_label),
            );
        }
        return (
            "waiting_seller_tru_lock",
            if vault_step >= 2 {
                "Matched — awaiting seller TRU HTLC lock".to_string()
            } else {
                "Order active — waiting for match".to_string()
            },
        );
    }
    if !is_safe {
        return (
            "waiting_tru_confirmations",
            format!(
                "Verifying seller TRU HTLC ({}/6) before autonomous {} lock",
                confs.min(6),
                chain_label
            ),
        );
    }
    if !has_counterchain {
        return (
            "auto_locking_usdc",
            format!(
                "Seller TRU finalized (6/6) — autonomous {} lock in progress",
                chain_label
            ),
        );
    }
    if base_claimed {
        return (
            "auto_claiming_tru",
            format!(
                "Preimage revealed on {} — autonomous TRU claim in progress",
                chain_label
            ),
        );
    }
    (
        "waiting_seller_claim",
        format!("{} locked — awaiting seller preimage reveal", chain_label),
    )
}

/// Detects an unrecovered Buyer-side canonical HTLC whose `claim_pubkey` matches a local vault account.
fn detect_orphaned_buyer_account(
    raw_script_hex: &str,
    own_pubkeys: &[(u32, [u8; 33])],
) -> Option<u32> {
    if raw_script_hex.trim().is_empty() || own_pubkeys.is_empty() {
        return None;
    }
    let script_bytes = hex::decode(raw_script_hex.trim()).ok()?;
    let parsed = crate::core::script::inspect_canonical_htlc_script(&script_bytes)?;
    own_pubkeys
        .iter()
        .find(|(_, pk)| *pk == parsed.claim_pubkey)
        .map(|(acc_idx, _)| *acc_idx)
}

#[cfg(test)]
mod tests {
    use super::{classify_swap_automation_status, detect_orphaned_buyer_account};
    use crate::core::script::build_canonical_htlc_script;
    use crate::wallet::keystore::EncryptedVault;
    use std::fs;

    #[test]
    fn detect_orphaned_buyer_matches_claim_pubkey_across_accounts() {
        let mut claim_pk_acc0 = [0x02u8; 33];
        claim_pk_acc0[1] = 0xaa;
        let claim_pk_acc2 = [0x03u8; 33];
        let seller_refund_pk = [0x02u8; 33];
        let script = build_canonical_htlc_script(&[0x55u8; 20], &claim_pk_acc2, &seller_refund_pk, 1_794_644_842);
        let script_hex = hex::encode(&script);
        let own = vec![(0, claim_pk_acc0), (2, claim_pk_acc2)];
        assert_eq!(detect_orphaned_buyer_account(&script_hex, &own), Some(2));
    }

    #[test]
    fn detect_orphaned_buyer_ignores_refund_only_and_invalid_scripts() {
        let other_claim_pk = [0x02u8; 33];
        let own_pk = [0x03u8; 33];
        let script = build_canonical_htlc_script(&[0x77u8; 20], &other_claim_pk, &own_pk, 1_794_644_883);
        let script_hex = hex::encode(&script);
        assert_eq!(detect_orphaned_buyer_account(&script_hex, &[(0, own_pk)]), None);
        assert_eq!(detect_orphaned_buyer_account("", &[(0, own_pk)]), None);
        assert_eq!(detect_orphaned_buyer_account("zzzz", &[(0, own_pk)]), None);
        assert_eq!(detect_orphaned_buyer_account("51", &[(0, own_pk)]), None);
    }

    #[test]
    fn vault_get_all_tru_pubkeys_is_non_mutating_and_detects_htlc() {
        let temp_dir = std::env::temp_dir().join(format!("truswap_ledger_rec_{}", rand::random::<u32>()));
        let mut vault = EncryptedVault::open(&temp_dir).expect("Failed to open test vault");

        // Fresh uninitialized vault must not auto-create a wallet just from querying pubkeys.
        assert!(vault.get_all_tru_pubkeys().is_empty());

        let kp0 = vault.get_or_create_wallet().expect("Failed to init vault");
        let acc1 = vault.create_account(Some("Secondary".to_string())).expect("Failed to create acc1");
        let pubkeys = vault.get_all_tru_pubkeys();
        assert_eq!(pubkeys.len(), 2);
        assert!(pubkeys.iter().any(|(idx, pk)| *idx == 0 && *pk == kp0.pub_key));

        let (_, _, acc1_pk) = vault.get_account_tru_key(acc1.index).expect("Failed to get acc1 key");
        let script = build_canonical_htlc_script(&[0x99u8; 20], &acc1_pk, &[0x02u8; 33], 1_794_650_000);
        assert_eq!(
            detect_orphaned_buyer_account(&hex::encode(script), &pubkeys),
            Some(acc1.index)
        );

        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn classify_swap_automation_status_reports_wait_reasons() {
        let waiting_confs = serde_json::json!({
            "status": "Active",
            "vault_status": 0,
            "direction": 0,
            "vault_step": 2,
            "confirmations": 3,
            "is_safe": false,
            "is_spent": false,
            "has_secret": false,
            "hours_remaining": 4.0,
            "chain": "base",
            "txid": "abcd"
        });
        let (st, reason) = classify_swap_automation_status(waiting_confs.as_object().unwrap());
        assert_eq!(st, "waiting_tru_confirmations");
        assert!(reason.contains("3/6"));
        assert!(reason.contains("Base USDC"));

        let auto_claim = serde_json::json!({
            "status": "Active",
            "vault_status": 0,
            "direction": 1,
            "vault_step": 3,
            "confirmations": 6,
            "is_safe": true,
            "is_spent": false,
            "base_claimed": false,
            "hours_remaining": 3.0,
            "chain": "solana",
            "txid": "abcd",
            "base_swap_id": "1234"
        });
        let (st2, reason2) = classify_swap_automation_status(auto_claim.as_object().unwrap());
        assert_eq!(st2, "auto_claiming_usdc");
        assert!(reason2.contains("Solana USDC"));

        let expired = serde_json::json!({
            "status": "Expired",
            "vault_status": 0,
            "hours_remaining": 0.0
        });
        let (st3, _) = classify_swap_automation_status(expired.as_object().unwrap());
        assert_eq!(st3, "auto_refunding");

        let taker_buyer_pre_lock = serde_json::json!({
            "status": "Active",
            "vault_status": 0,
            "direction": 2,
            "vault_step": 2,
            "confirmations": 0,
            "is_safe": false,
            "is_spent": false,
            "has_secret": false,
            "timelock": 0,
            "hours_remaining": 0.0,
            "chain": "base",
            "txid": ""
        });
        let (st4, reason4) = classify_swap_automation_status(taker_buyer_pre_lock.as_object().unwrap());
        assert_eq!(st4, "waiting_seller_tru_lock");
        assert!(reason4.contains("awaiting seller TRU HTLC"));

        let taker_buyer_confirming_tru = serde_json::json!({
            "status": "Active",
            "vault_status": 0,
            "direction": 2,
            "vault_step": 2,
            "confirmations": 2,
            "is_safe": false,
            "is_spent": false,
            "has_secret": false,
            "timelock": 1800000000,
            "hours_remaining": 4.0,
            "chain": "base",
            "txid": "192c2c0f"
        });
        let (st5, reason5) = classify_swap_automation_status(taker_buyer_confirming_tru.as_object().unwrap());
        assert_eq!(st5, "waiting_tru_confirmations");
        assert!(reason5.contains("before autonomous Base USDC lock"));

        let taker_buyer_ready_to_lock = serde_json::json!({
            "status": "Active",
            "vault_status": 0,
            "direction": 2,
            "vault_step": 2,
            "confirmations": 6,
            "is_safe": true,
            "is_spent": false,
            "has_secret": false,
            "timelock": 1800000000,
            "hours_remaining": 4.0,
            "chain": "base",
            "txid": "192c2c0f"
        });
        let (st6, reason6) = classify_swap_automation_status(taker_buyer_ready_to_lock.as_object().unwrap());
        assert_eq!(st6, "auto_locking_usdc");
        assert!(reason6.contains("Base USDC"));

        let maker_buyer_waiting_tru = serde_json::json!({
            "status": "Active",
            "vault_status": 0,
            "direction": 2,
            "vault_step": 3,
            "confirmations": 0,
            "is_safe": false,
            "is_spent": false,
            "has_secret": true,
            "solana_swap_id": "35eee55e",
            "timelock": 0,
            "hours_remaining": 0.0,
            "chain": "solana",
            "txid": ""
        });
        let (st7, reason7) = classify_swap_automation_status(maker_buyer_waiting_tru.as_object().unwrap());
        assert_eq!(st7, "waiting_seller_tru_lock");
        assert!(reason7.contains("Solana USDC escrow locked"));

        let maker_buyer_confirming_claim = serde_json::json!({
            "status": "Active",
            "vault_status": 0,
            "direction": 2,
            "vault_step": 3,
            "confirmations": 3,
            "is_safe": false,
            "is_spent": false,
            "has_secret": true,
            "solana_swap_id": "35eee55e",
            "timelock": 1800000000,
            "hours_remaining": 4.0,
            "chain": "solana",
            "txid": "d1beae4f"
        });
        let (st8, reason8) = classify_swap_automation_status(maker_buyer_confirming_claim.as_object().unwrap());
        assert_eq!(st8, "waiting_tru_confirmations");
        assert!(reason8.contains("before autonomous claim"));

        let real_expired_timelock = serde_json::json!({
            "status": "Active",
            "vault_status": 0,
            "direction": 1,
            "timelock": 1700000000,
            "hours_remaining": 0.0
        });
        let (st9, _) = classify_swap_automation_status(real_expired_timelock.as_object().unwrap());
        assert_eq!(st9, "auto_refunding");
    }
}

