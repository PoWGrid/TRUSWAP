use tracing::{info, warn};

use crate::swap::context::SwapContext;
use crate::tru_p2p::scanner::SwapStatus;
use crate::wallet::keystore::SwapRecord;

/// Fail-closed check before allowing destructive abort/zeroization on a `step >= 3` swap.
async fn is_step3_safe_to_abort(ctx: &SwapContext, rec: &SwapRecord, hash_hex: &str, id_hex: &str) -> bool {
    if ctx.orderbook.get_tru_lock_tx(hash_hex).await.is_some()
        || ctx.orderbook.get_base_lock_tx(hash_hex).await.is_some()
    {
        return false;
    }

    let Some(scanner) = ctx.block_scanner.read().await.clone() else {
        // Fail closed when TRU BlockScanner is not ready: cannot prove no TRU HTLC lock exists.
        return false;
    };
    // P1-5: Fail closed while TRU BlockScanner is unsynced or actively catching up.
    let verified = scanner.verified_height.load(std::sync::atomic::Ordering::Relaxed);
    let target = scanner.target_height.load(std::sync::atomic::Ordering::Relaxed);
    if verified == 0 || target == 0 || verified < target || scanner.is_scanning() {
        return false;
    }
    {
        let tru_active = scanner.get_all_swaps().await.iter().any(|s| {
            s.hash160_hex.eq_ignore_ascii_case(hash_hex)
                && (!s.is_spent || s.status == SwapStatus::Claimed)
        });
        let tru_mempool = scanner.get_mempool().await.into_iter().any(|m| {
            m.inputs_verified
                && m.is_htlc
                && m.htlc_hash160.as_deref().map(|h| h.eq_ignore_ascii_case(hash_hex)).unwrap_or(false)
        });
        if tru_active || tru_mempool {
            return false;
        }
    }

    let is_solana = rec.is_solana()
        || (!rec.is_base()
            && ctx
                .orderbook
                .get_order_by_hash(hash_hex)
                .await
                .map(|o| {
                    o.source_chain.to_lowercase().contains("solana")
                        || o.chain.as_deref().unwrap_or("").to_lowercase().contains("solana")
                        || o.counter_chain.as_deref().unwrap_or("").to_lowercase().contains("solana")
                })
                .unwrap_or(false));

    let min_usdc = rec.usdc_atomic.max(1);
    if is_solana {
        let own_sol = {
            let mut v = ctx.vault.lock().await;
            v.get_account_solana_address(rec.account_index)
                .ok()
                .filter(|a| !a.is_empty())
        };
        let (req_sender, req_recv) = if rec.direction == 2 {
            (own_sol.as_deref(), None)
        } else {
            (None, own_sol.as_deref())
        };
        let Some(watcher) = ctx.solana_watcher.read().await.clone() else {
            return false;
        };
        if watcher
            .resolve_onchain_swap_id_filtered(hash_hex, min_usdc, req_sender, req_recv)
            .await
            .is_some()
        {
            return false;
        }
        if rec.swap_id != [0u8; 32] {
            match watcher.get_swap_pda_status_and_timelock(rec.swap_id).await {
                // Fail closed while PDA is Active (1) or PendingWithdrawal (4), or on RPC failure.
                Ok(Some((1 | 4, _))) | Err(_) => return false,
                Ok(Some(_)) | Ok(None) => {}
            }
        }
        true
    } else {
        let Ok(signer) = ctx.get_evm_signer_for_account(rec.account_index).await else {
            return false;
        };
        let own_base = signer.address();
        let (req_sender, req_bene) = if rec.direction == 2 {
            (Some(own_base), None)
        } else {
            (None, Some(own_base))
        };
        let now_sec = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let lookback = if rec.created_at > 0 && now_sec >= rec.created_at {
            (now_sec.saturating_sub(rec.created_at).saturating_add(3600) / 2).clamp(43_200, 302_400)
        } else {
            302_400
        };
        match signer
            .resolve_onchain_swap_id_filtered_checked(hash_hex, lookback, min_usdc, req_sender, req_bene)
            .await
        {
            // Fail closed on any matching active/claimed swap OR on RPC scan error
            Ok(Some(_)) | Err(_) => return false,
            Ok(None) => {}
        }
        if rec.swap_id != [0u8; 32] {
            match signer.query_swap_status(id_hex).await {
                // Fail closed while active (false, false), on RPC error, OR if Buyer (direction == 2)
                // had their Base USDC claimed (true, _) without a confirmed TRU sweep.
                Ok(Some((false, false))) | Err(_) => return false,
                Ok(Some((true, _))) if rec.direction == 2 => return false,
                Ok(Some((_, true))) | Ok(Some((true, _))) | Ok(None) => {}
            }
        }
        true
    }
}

pub(super) async fn execute_abort_stuck_swap(ctx: &SwapContext, hash160_or_id: &str) -> bool {
    let clean = crate::core::strip_0x_prefix(hash160_or_id).to_lowercase();
    if clean.is_empty() {
        return false;
    }
    let hash_bytes = hex::decode(&clean).ok();

    let candidate = {
        let v = ctx.vault.lock().await;
        v.load_records().ok().and_then(|recs| {
            recs.into_iter().find(|r| {
                let r_hash = hex::encode(r.hash160).to_lowercase();
                let r_id = hex::encode(r.swap_id).to_lowercase();
                let matches = r_hash == clean
                    || r_id == clean
                    || hash_bytes.as_ref().map(|b| b.len() == 20 && b.as_slice() == r.hash160).unwrap_or(false)
                    || hash_bytes.as_ref().map(|b| b.len() == 32 && b.as_slice() == r.swap_id).unwrap_or(false);
                matches && (r.status == 0 || r.status == 2)
            })
        })
    };

    let Some(cand) = candidate else {
        return false;
    };
    let cand_hash = hex::encode(cand.hash160).to_lowercase();
    let cand_id = hex::encode(cand.swap_id).to_lowercase();

    if cand.step >= 2 && !is_step3_safe_to_abort(ctx, &cand, &cand_hash, &cand_id).await {
        warn!(
            "[SWAP-ENGINE] Refused destructive abort for step={} swap 0x{}: HTLC lock still active or unverified on-chain.",
            cand.step,
            &cand_hash[..8.min(cand_hash.len())]
        );
        return false;
    }

    // Refuse abort if ANY in-flight pipeline task currently owns a guard for this swap.
    // Never remove another running task's guard (that would allow duplicate lock/claim/refund).
    let keys_to_check = [clean.as_str(), cand_hash.as_str(), cand_id.as_str()];
    let sol_keys = [
        format!("sol:{}", clean),
        format!("sol:{}", cand_hash),
        format!("sol:{}", cand_id),
    ];
    let has_active_guard = {
        let bg = ctx.active_buyer_guards.lock().await;
        keys_to_check.iter().any(|k| bg.contains(*k)) || sol_keys.iter().any(|k| bg.contains(k))
    } || {
        let mb = ctx.active_maker_base_guards.lock().await;
        keys_to_check.iter().any(|k| mb.contains(*k))
    } || {
        let ms = ctx.active_maker_solana_guards.lock().await;
        keys_to_check.iter().any(|k| ms.contains(*k))
    } || {
        let cg = ctx.active_claim_guards.lock().await;
        cg.iter().any(|g| {
            keys_to_check
                .iter()
                .any(|k| !k.is_empty() && (g == *k || g.contains(*k)))
        })
    } || {
        let sg = ctx.active_sweep_guards.lock().await;
        keys_to_check.iter().any(|k| sg.contains(*k))
    } || {
        let tg = ctx.active_tru_lock_guards.lock().await;
        keys_to_check.iter().any(|k| tg.contains(*k))
    };
    if has_active_guard {
        warn!(
            "[SWAP-ENGINE] Refused destructive abort for swap 0x{}: active pipeline/claim/sweep guard is in flight.",
            &cand_hash[..8.min(cand_hash.len())]
        );
        return false;
    }

    ctx.orderbook.cancel_order(&clean).await;

    let mut v = ctx.vault.lock().await;
    if let Ok(mut recs) = v.load_records() {
        let mut modif = false;
        let mut aborted_pairs = Vec::new();
        for r in &mut recs {
            let r_hash = hex::encode(r.hash160).to_lowercase();
            let r_id = hex::encode(r.swap_id).to_lowercase();
            if r.hash160 == cand.hash160 && (r.status == 0 || r.status == 2) && r.step == cand.step {
                info!("[SWAP-ENGINE] Aborted swap 0x{} (step {})", &r_hash[..8], r.step);
                r.status = 3;
                zeroize::Zeroize::zeroize(&mut r.secret);
                aborted_pairs.push((r_hash, r_id));
                modif = true;
            }
        }
        if modif {
            let _ = v.save_records(&recs);
            drop(v);
            for (r_hash, r_id) in aborted_pairs {
                ctx.orderbook.purge_secret(&r_hash).await;
                ctx.orderbook.purge_secret(&r_id).await;
            }
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::execute_abort_stuck_swap;
    use super::super::tests_v74::build_v74_engine;
    use crate::chains::ChainId;
    use crate::chains::solana::SolanaWatcher;
    use crate::core::keys::hash160;
    use crate::wallet::keystore::SwapRecord;

    #[tokio::test]
    async fn test_execute_abort_stuck_swap_blocks_solana_status4_pending_withdrawal() {
        use base64::Engine;

        let (engine, _p2p, temp_dir) = build_v74_engine("abort_sol_status4");
        let secret = [0x33u8; 32];
        let swap_id = [0x55u8; 32];
        let h160 = hash160(&secret);
        let rec = SwapRecord {
            swap_id,
            secret,
            hash160: h160,
            direction: 3, // BuyTru Solana
            step: 2,
            status: 0,
            tru_atoms: 100_000_000,
            usdc_atomic: 1_000_000,
            timelock: 1_800_000_000,
            created_at: 1_750_000_000,
            beneficiary: String::new(),
            account_index: 0,
        };
        engine.ctx.vault.lock().await.save_records(std::slice::from_ref(&rec)).unwrap();

        let mut pda_data = vec![0u8; 231];
        pda_data[0] = 1; // initialized
        pda_data[1] = 4; // SwapStatus::PendingWithdrawal
        let b64 = base64::engine::general_purpose::STANDARD.encode(&pda_data);
        let resp_body = format!(
            r#"{{"jsonrpc":"2.0","id":1,"result":{{"context":{{"slot":1}},"value":{{"data":["{}","base64"]}}}}}}"#,
            b64
        );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = vec![0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    resp_body.len(),
                    resp_body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });

        let (tx, _rx) = tokio::sync::broadcast::channel(8);
        let mock_url = format!("http://{}", addr);
        let mut watcher = SolanaWatcher::new(
            ChainId::SolanaMainnet,
            mock_url.clone(),
            "Ei25k7xHyc21E5XffxvHpiJHNdwaiXF4TEpnVZv6EjKt".to_string(),
            "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v".to_string(),
            tx,
        );
        watcher.endpoints = vec![mock_url];
        *engine.ctx.solana_watcher.write().await = Some(Arc::new(watcher));

        let aborted = execute_abort_stuck_swap(&engine.ctx, &hex::encode(h160)).await;
        assert!(
            !aborted,
            "Aborting a step>=2 Solana swap in Status=4 PendingWithdrawal must fail closed"
        );
        let saved = engine.ctx.vault.lock().await.load_records().unwrap();
        assert_eq!(saved[0].status, 0);
        assert_eq!(saved[0].secret, secret, "Secret preimage must remain intact");
        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}

