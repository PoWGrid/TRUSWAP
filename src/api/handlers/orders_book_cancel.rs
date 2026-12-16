use crate::api::routes::AppState;
use crate::api::handlers::htlc_lock_common::{inspect_step3_onchain_lock, Step3CancelAction};

#[derive(Default)]
pub(super) struct VaultCancelMeta {
    pub has_secret: bool,
    pub matched_hash160: Option<String>,
    pub matched_order_id: Option<String>,
    pub matched_acc_idx: Option<u32>,
    /// True when the local vault record is an unmatched `step <= 1` order whose status update
    /// must wait for Relay cancel acknowledgement before mutating `vault.dat`.
    pub pending_step1_cancel: bool,
}

/// Inspects and cancels matching local vault swap records without holding `state.vault` across `.await`.
/// Refuses cancelling active matched (`step == 2`) swaps (use fail-closed `abort_stuck_swap` instead),
/// defers `step == 1` local mutation until Relay confirms cancellation, and verifies on-chain state for `step >= 3`.
pub(super) async fn cancel_vault_record_safely(
    state: &AppState,
    clean_id: &str,
    clean_hash: &str,
) -> Result<VaultCancelMeta, String> {
    let mut meta = VaultCancelMeta::default();
    let mut deferred_step3: Option<(crate::wallet::keystore::SwapRecord, String, String)> = None;

    {
        let mut vault_lock = state.vault.lock().await;
        if let Ok(mut records) = vault_lock.load_records() {
            let mut modified = false;
            for r in &mut records {
                let rec_id = hex::encode(r.swap_id).to_lowercase();
                let rec_hash = hex::encode(r.hash160).to_lowercase();
                let matches = (!clean_id.is_empty() && (rec_id == clean_id || rec_hash == clean_id))
                    || (!clean_hash.is_empty() && (rec_id == clean_hash || rec_hash == clean_hash));
                if matches {
                    if r.status == 1 {
                        meta.has_secret = r.secret != [0u8; 32];
                        meta.matched_hash160 = Some(rec_hash);
                        meta.matched_order_id = Some(rec_id);
                        meta.matched_acc_idx = Some(r.account_index);
                        break;
                    }
                    if r.step == 2 && r.status == 0 {
                        return Err(
                            "Cannot cancel a matched in-progress swap (step 2). Wait for handshake expiry or use Abort Stuck Swap if no on-chain lock exists."
                                .to_string(),
                        );
                    }
                    if r.step >= 3 && r.status == 0 {
                        deferred_step3 = Some((r.clone(), rec_hash, rec_id));
                        break;
                    }
                    meta.has_secret = r.secret != [0u8; 32];
                    meta.matched_hash160 = Some(rec_hash);
                    meta.matched_order_id = Some(rec_id);
                    meta.matched_acc_idx = Some(r.account_index);
                    if r.status == 0 && r.step <= 1 {
                        meta.pending_step1_cancel = true;
                    } else if r.status != 2 {
                        r.status = 2;
                        modified = true;
                    }
                    break;
                }
            }
            if modified {
                let _ = vault_lock.save_records(&records);
            }
        }
    }

    if let Some((rec, hash_hex, base_swap_id)) = deferred_step3 {
        let is_solana = rec.is_solana()
            || (!rec.is_base()
                && state
                    .orderbook
                    .get_order_by_hash(&hash_hex)
                    .await
                    .map(|o| {
                        o.source_chain.to_lowercase().contains("solana")
                            || o.chain.as_deref().unwrap_or("").to_lowercase().contains("solana")
                            || o.counter_chain.as_deref().unwrap_or("").to_lowercase().contains("solana")
                    })
                    .unwrap_or(false));

        let action = inspect_step3_onchain_lock(state, &rec, is_solana, &hash_hex, &base_swap_id).await;
        let new_status = match action {
            Step3CancelAction::ArchiveClaimed => 1,
            Step3CancelAction::ArchiveUnlocked => 2,
            Step3CancelAction::BlockOnchainLocked => {
                return Err("Cannot cancel order: atomic swap funds are already committed on-chain in HTLC. Funds will be autonomously refunded upon timelock expiration.".to_string());
            }
        };

        let mut vault_lock = state.vault.lock().await;
        if let Ok(mut records) = vault_lock.load_records() {
            let mut modified = false;
            for r in &mut records {
                if r.hash160 == rec.hash160 && r.swap_id == rec.swap_id && r.status == 0 && r.step >= 3 {
                    r.status = new_status;
                    modified = true;
                    meta.has_secret = r.secret != [0u8; 32];
                    meta.matched_hash160 = Some(hash_hex);
                    meta.matched_order_id = Some(base_swap_id);
                    meta.matched_acc_idx = Some(r.account_index);
                    break;
                }
            }
            if modified {
                let _ = vault_lock.save_records(&records);
            }
        }
    }

    Ok(meta)
}

/// Marks an unmatched `step <= 1` local vault record as cancelled (`status = 2`) ONLY after Relay
/// confirms cancellation (or reports the order absent), re-checking `r.step <= 1` under the vault lock
/// so a concurrent `OrderMatched` transition to `step == 2` is never overwritten.
pub(super) async fn finalize_step1_vault_cancel(
    state: &AppState,
    clean_id: &str,
    clean_hash: &str,
) -> Result<(), String> {
    let mut vault_lock = state.vault.lock().await;
    if let Ok(mut records) = vault_lock.load_records() {
        let mut modified = false;
        for r in &mut records {
            let rec_id = hex::encode(r.swap_id).to_lowercase();
            let rec_hash = hex::encode(r.hash160).to_lowercase();
            let matches = (!clean_id.is_empty() && (rec_id == clean_id || rec_hash == clean_id))
                || (!clean_hash.is_empty() && (rec_id == clean_hash || rec_hash == clean_hash));
            if matches {
                if r.status == 0 && r.step >= 2 {
                    return Err(
                        "Order was matched concurrently before cancellation completed; keeping active swap record."
                            .to_string(),
                    );
                }
                if r.status == 0 && r.step <= 1 {
                    r.status = 2;
                    modified = true;
                }
                break;
            }
        }
        if modified {
            let _ = vault_lock.save_records(&records);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_prepare_order_cancel_refuses_step2_matched_swap() {
        let dir = std::env::temp_dir().join(format!("truswap_cancel_s2_{}", rand::random::<u64>()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut v = crate::wallet::keystore::EncryptedVault::open(&dir).unwrap();
        v.get_or_create_wallet().unwrap();
        let swap_id = [0x44u8; 32];
        let hash160 = [0x55u8; 20];
        v.save_records(&[crate::wallet::keystore::SwapRecord {
            swap_id,
            secret: [0x66u8; 32],
            hash160,
            direction: 1,
            step: 2, // Matched / awaiting on-chain lock
            status: 0,
            tru_atoms: 100_000_000,
            usdc_atomic: 5_000_000,
            timelock: 1_900_000_000,
            created_at: 1_700_000_000,
            beneficiary: String::new(),
            account_index: 0,
        }])
        .unwrap();

        let vault = std::sync::Arc::new(tokio::sync::Mutex::new(v));
        let p2p = std::sync::Arc::new(crate::tru_p2p::client::TruP2PNode::new(vec![]));
        let ob = std::sync::Arc::new(crate::swap::orderbook::Orderbook::new());
        let scanner = std::sync::Arc::new(crate::tru_p2p::BlockScanner::new(p2p.clone(), ob.clone()));
        let tru_client = std::sync::Arc::new(crate::wallet::vault::TruLiteClient::new(p2p.clone(), vault.clone()));
        let tui = std::sync::Arc::new(crate::tui::TuiManager::new(
            String::new(),
            String::new(),
            String::new(),
            "test".into(),
        ));
        let swap_engine = std::sync::Arc::new(crate::swap::engine::SwapEngine::new(
            vault.clone(),
            tru_client.clone(),
            ob.clone(),
            tui.clone(),
        ));
        let (tx, _rx) = tokio::sync::mpsc::channel(4);
        let relay_client = std::sync::Arc::new(crate::relay::client::RelayClientHandle::new_stub(
            "ws://127.0.0.1:1",
            tx,
            false,
        ));
        let (tx_events, _) = tokio::sync::broadcast::channel(8);
        let (ui_events, _) = tokio::sync::broadcast::channel(8);
        let (sol_tx, _) = tokio::sync::broadcast::channel(8);
        let state = AppState {
            config: std::sync::Arc::new(crate::config::Config::default()),
            session_token: "test_session".into(),
            launch_token: "test_launch".into(),
            launch_token_consumed: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            vault: vault.clone(),
            orderbook: ob,
            swap_engine,
            tru_client,
            solana_watcher: std::sync::Arc::new(crate::chains::solana::SolanaWatcher::new(
                crate::chains::types::ChainId::SolanaMainnet,
                "http://127.0.0.1:1".into(),
                "3JF3sEqM796hk5WFqA6EtmEwJQ9quALszsfJyvXNQKy3".into(),
                "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v".into(),
                sol_tx,
            )),
            block_scanner: scanner,
            relay_client,
            tui,
            tx_events,
            ui_events,
        };

        let id_hex = hex::encode(swap_id);
        let err = match cancel_vault_record_safely(&state, &id_hex, &hex::encode(hash160)).await {
            Ok(_) => panic!("Expected step == 2 cancel refusal"),
            Err(e) => e,
        };
        assert!(
            err.contains("matched"),
            "Cancelling a matched step == 2 swap must be rejected, got: {}",
            err
        );

        // Vault record must remain untouched (status == 0, step == 2)
        let recs = vault.lock().await.load_records().unwrap();
        assert_eq!(recs[0].status, 0);
        assert_eq!(recs[0].step, 2);

        let _ = std::fs::remove_dir_all(&dir);
    }
}

