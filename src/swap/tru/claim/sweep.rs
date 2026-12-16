use std::sync::Arc;
use tokio::sync::{Mutex, RwLock};
use crate::swap::orderbook::Orderbook;
use crate::tru_p2p::scanner::BlockScanner;
use crate::tui::TuiManager;
use crate::wallet::keystore::EncryptedVault;
use crate::wallet::vault::TruLiteClient;

pub async fn sweep_claim(
    vault: &Arc<Mutex<EncryptedVault>>,
    block_scanner: &Arc<RwLock<Option<Arc<BlockScanner>>>>,
    tru_client: &Arc<TruLiteClient>,
    orderbook: &Arc<Orderbook>,
    tui: &Arc<TuiManager>,
    hash160_hex: &str,
    preimage: &[u8],
) -> Result<String, String> {
    let clean_hash = crate::core::strip_0x_prefix(hash160_hex).to_lowercase();
    if preimage.len() != 32 || preimage.iter().all(|&b| b == 0) {
        return Err("Invalid or all-zero preimage".to_string());
    }
    if clean_hash.len() != 40 || clean_hash.chars().all(|c| c == '0') {
        return Err("Invalid or all-zero hash160".to_string());
    }
    let computed_h160 = crate::core::keys::hash160(preimage);
    let computed_hex = hex::encode(computed_h160).to_lowercase();
    if computed_hex != clean_hash {
        return Err(format!(
            "Preimage hash160 mismatch: computed 0x{}, expected 0x{}",
            computed_hex, clean_hash
        ));
    }

    let all_keys = super::super::collect_ordered_tru_keys(vault, &clean_hash).await;

    if all_keys.is_empty() {
        return Err("Vault private key not unlocked".to_string());
    }

    let scanner = block_scanner
        .read()
        .await
        .clone()
        .ok_or_else(|| "Block scanner not initialized".to_string())?;

    let expected_atoms = {
        let v = vault.lock().await;
        v.load_records()
            .ok()
            .and_then(|recs| {
                recs.iter()
                    .find(|r| hex::encode(r.hash160).to_lowercase() == clean_hash)
                    .map(|r| r.tru_atoms)
            })
            .unwrap_or(0)
    };
    let expected_atoms = if expected_atoms > 0 {
        expected_atoms
    } else if let Some(order) = orderbook.get_order_by_hash(&clean_hash).await {
        crate::core::units::tru_to_atoms(order.amount_tru).unwrap_or(0)
    } else {
        0
    };

    if expected_atoms == 0 {
        return Err("Expected TRU amount is zero or unknown; refusing fail-open sweep".to_string());
    }

    let h160_bytes = hex::decode(&clean_hash)
        .map_err(|e| format!("Invalid hex hash160 '{}': {}", clean_hash, e))?;
    let expected_h160: [u8; 20] = h160_bytes
        .try_into()
        .map_err(|_| "hash160 must be exactly 20 bytes".to_string())?;
    if expected_h160 == [0u8; 20] {
        return Err("Invalid or all-zero hash160".to_string());
    }

    let mut min_tl = super::safe_claim_min_timelock(orderbook, &clean_hash).await;
    if min_tl > 0 {
        let mtp = scanner.get_median_time_past().await.min(u32::MAX as u64) as u32;
        min_tl = min_tl.max(mtp.saturating_add(super::MIN_MAKER_BUYER_CLAIM_SAFETY_SECS));
    }
    // When min_tl == 0 the counter-chain preimage is already public (Taker Buyer recovery: 1 conf suffices);
    // otherwise Maker Buyer is about to reveal the secret on TRU and MUST verify >= 6 confs on the exact validated UTXO.
    let min_confs: u32 = if min_tl == 0 { 1 } else { 6 };
    let min_claimable_atoms = expected_atoms.max(
        crate::wallet::vault::TruLiteClient::DUST_LIMIT_ATOMS
            + crate::wallet::vault::TruLiteClient::HTLC_CLAIM_FEE_SURPLUS_ATOMS,
    );
    let mut target = None;
    let active_swaps = scanner.get_all_swaps().await;
    for s in &active_swaps {
        if s.hash160_hex.to_lowercase() == clean_hash && !s.is_spent {
            if s.block_height == 0 || s.confirmations < min_confs {
                continue;
            }
            if let Ok(script_bytes) = hex::decode(&s.raw_script) {
                let mut matched_key_info = None;
                for (acc_idx, pk, addr, pubk) in &all_keys {
                    if crate::core::script::validate_buyer_tru_htlc(
                        &script_bytes,
                        s.amount_atoms,
                        &expected_h160,
                        pubk,
                        min_claimable_atoms,
                        min_tl,
                    ).is_ok() {
                        matched_key_info = Some((*acc_idx, pk.clone(), addr.clone()));
                        break;
                    }
                }
                if let Some((acc_idx, pk, addr)) = matched_key_info {
                    target = Some((s.txid.clone(), s.vout, s.amount_atoms, script_bytes, pk, addr, acc_idx));
                    break;
                } else {
                    tracing::warn!(
                        "[SECURITY DEFENSE] Skipping TRU HTLC {}:{} for 0x{} during sweep: script claim pubkey does not match any vault account",
                        s.txid, s.vout, &clean_hash[..8]
                    );
                }
            }
        }
    }

    let (htlc_txid, htlc_vout, htlc_atoms, htlc_script, matched_pk, matched_addr, matched_acc_idx) =
        target.ok_or_else(|| {
            format!(
                "No active or unspent confirmed TRU HTLC found for hash 0x{}",
                clean_hash
            )
        })?;

    let pk = matched_pk;
    let addr = matched_addr;

    let amount_tru = crate::core::units::atoms_to_tru(
        htlc_atoms.saturating_sub(crate::wallet::vault::TruLiteClient::HTLC_CLAIM_FEE_SURPLUS_ATOMS),
    );
    let h_short = &clean_hash[..clean_hash.len().min(8)];
    tui.log(format!(
        "Claiming {:.4} TRU from HTLC (0x{}...): TXID {}",
        amount_tru, h_short, htlc_txid
    ))
    .await;
    // P0-2: Rate-limit repeated unconfirmed P2P broadcasts (30s) and NEVER finalize `status = 1, step = 4`
    // or purge the secret until `BlockScanner` observes the TRU HTLC confirmed as `SwapStatus::Claimed` on-chain.
    {
        use std::collections::HashMap;
        use std::sync::{Mutex as StdMutex, OnceLock};
        static LAST_TRU_CLAIM_BROADCAST: OnceLock<StdMutex<HashMap<String, u64>>> = OnceLock::new();
        let now_sec = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let map = LAST_TRU_CLAIM_BROADCAST.get_or_init(|| StdMutex::new(HashMap::new()));
        if let Ok(mut guard) = map.lock() {
            if let Some(&last_ts) = guard.get(&clean_hash) {
                if now_sec.saturating_sub(last_ts) < 30 {
                    return Err(format!(
                        "TRU claim broadcast for 0x{} already in flight; awaiting confirmation before retry",
                        &clean_hash[..clean_hash.len().min(8)]
                    ));
                }
            }
            if guard.len() > 2048 {
                guard.retain(|_, ts| now_sec.saturating_sub(*ts) < 300);
            }
            guard.insert(clean_hash.clone(), now_sec);
        }
    }

    let claim_txid = tru_client
        .claim_htlc(
            &htlc_txid,
            htlc_vout,
            htlc_atoms,
            &htlc_script,
            preimage,
            &pk,
            &addr,
        )
        .await
        .map_err(|e| format!("Failed to broadcast TRU claim: {}", e))?;

    scanner.mark_spent_outpoints(&[format!("{}:{}", htlc_txid, htlc_vout)]).await;

    tui.log(format!(
        "TRU claim broadcast (0x{}..., awaiting on-chain confirmation): TXID {}",
        h_short, claim_txid
    ))
    .await;

    // Persist matched account_index + secret and keep `status = 0, step = 3` so rebroadcast retries
    // remain possible if the P2P tx is dropped or orphaned; pipeline/scanner finalizes to `status = 1, step = 4`
    // once `SwapStatus::Claimed` is confirmed in a block.
    {
        let mut vault_lock = vault.lock().await;
        if let Ok(mut records) = vault_lock.load_records() {
            let mut modified = false;
            for r in &mut records {
                if hex::encode(r.hash160).to_lowercase() == clean_hash && r.status == 0 {
                    if r.step < 3 {
                        r.step = 3;
                    }
                    r.account_index = matched_acc_idx;
                    if preimage.len() == 32 && r.secret == [0u8; 32] {
                        r.secret.copy_from_slice(preimage);
                    }
                    modified = true;
                }
            }
            if modified {
                let _ = vault_lock.save_records(&records);
            }
        }
    }

    Ok(claim_txid)
}
