use std::sync::Arc;
use std::time::Duration;
use tracing::{debug, info};
use super::watcher::SolanaWatcher;

async fn dispatch_revealed_secret(
    chain_name: &str,
    orderbook: &Arc<crate::swap::orderbook::Orderbook>,
    swap_engine: &Arc<crate::swap::engine::SwapEngine>,
    seen_claimed_hashes: &mut crate::chains::BoundedSeenIds,
    tx_sig: &str,
    secret_hex: &str,
) {
    if let Ok(mut preimage_bytes) = hex::decode(secret_hex) {
        if preimage_bytes.len() == 32 {
            let mut secret_arr = [0u8; 32];
            secret_arr.copy_from_slice(&preimage_bytes);
            zeroize::Zeroize::zeroize(&mut preimage_bytes);
            let h160 = crate::core::keys::hash160(&secret_arr);
            let h160_hex = hex::encode(h160);

            // Security [C-1]: do not globally mark hash160 as counter-chain claimed from
            // untrusted log observation (prevents fake-swap claim poisoning); register secret
            // so matching buyers can claim TRU after verifying their own HTLC terms.
            orderbook.register_secret(&h160_hex, secret_hex).await;
            if seen_claimed_hashes.insert(h160_hex.clone()) {
                let sec_prefix = &secret_hex[..secret_hex.len().min(8)];
                info!(
                    "[{}] Solana claim secret revealed: {}... (hash160: {}) in tx {}",
                    chain_name, sec_prefix, h160_hex, tx_sig
                );
                swap_engine
                    .handle_base_preimage_revealed(&h160_hex, &secret_arr)
                    .await;
            }
            zeroize::Zeroize::zeroize(&mut secret_arr);
        } else {
            zeroize::Zeroize::zeroize(&mut preimage_bytes);
        }
    }
}

impl SolanaWatcher {
    /// Background task: Polls for revealed secrets from Solana HTLC transactions
    /// and dispatches auto-claim to the atomic swap engine.
    pub async fn start_background_polling(
        self: Arc<Self>,
        orderbook: Arc<crate::swap::orderbook::Orderbook>,
        swap_engine: Arc<crate::swap::engine::SwapEngine>,
    ) {
        self.is_running.store(true, std::sync::atomic::Ordering::Relaxed);
        let watcher = self.clone();

        tokio::spawn(async move {
            info!("[{}] Solana HTLC watcher background loop started", watcher.chain_id.display_name());
            let mut seen_claimed_hashes = crate::chains::BoundedSeenIds::new(5000);
            let mut last_deposits_check = std::time::Instant::now() - Duration::from_secs(15);
            let mut deposit_backoff_until: Option<std::time::Instant> = None;
            let mut last_balance_check = std::time::Instant::now() - Duration::from_secs(10);
            let mut last_recovery_check = std::time::Instant::now() - Duration::from_secs(10);

            loop {
                // 1. Poll active Solana HTLC deposits every 12s (throttled to avoid RPC 429s) and notify SwapEngine
                let backoff_active = deposit_backoff_until
                    .map(|until| std::time::Instant::now() < until)
                    .unwrap_or(false);
                if !backoff_active && last_deposits_check.elapsed() >= Duration::from_secs(12) {
                    last_deposits_check = std::time::Instant::now();
                    match watcher.poll_active_deposits().await {
                        Ok(deposits) => {
                            deposit_backoff_until = None;
                            for dep in deposits {
                                swap_engine.handle_solana_swap_detected(&dep).await;
                            }
                        }
                        Err(e) => {
                            let low = e.to_ascii_lowercase();
                            if low.contains("429") || low.contains("rate") || low.contains("too many") {
                                deposit_backoff_until =
                                    Some(std::time::Instant::now() + Duration::from_secs(30));
                            }
                            debug!("[{}] Solana deposit poll error: {}", watcher.chain_id.display_name(), e);
                        }
                    }
                }

                // 2. Poll claim secrets with dedup to avoid redundant RPC calls
                match watcher.poll_recent_claim_secrets(50).await {
                    Ok(claims) => {
                        let cname = watcher.chain_id.display_name();
                        for (tx_sig, secret_hex) in claims {
                            dispatch_revealed_secret(
                                cname,
                                &orderbook,
                                &swap_engine,
                                &mut seen_claimed_hashes,
                                &tx_sig,
                                &secret_hex,
                            )
                            .await;
                        }
                    }
                    Err(e) => {
                        debug!("[{}] Solana claim secret poll error: {}", watcher.chain_id.display_name(), e);
                    }
                }

                // 2b. Per-swap targeted secret recovery (beyond global 50-tx window & PendingWithdrawal PDAs)
                // Also include active Solana Buyer records whose secret is already persisted locally (e.g.
                // restarted Taker Buyer) so `orderbook.register_secret` is repopulated if Seller claimed Solana.
                if last_recovery_check.elapsed() >= Duration::from_secs(10) {
                    last_recovery_check = std::time::Instant::now();
                    let pending_swaps: Vec<([u8; 32], [u8; 20])> = {
                        let v = swap_engine.ctx.vault.lock().await;
                        v.load_records()
                            .unwrap_or_default()
                            .into_iter()
                            .filter(|r| {
                                r.status == 0
                                    && r.is_solana()
                                    && (r.secret == [0u8; 32] || (r.direction == 2 && r.step >= 3))
                            })
                            .map(|r| (r.swap_id, r.hash160))
                            .collect()
                    };
                    let cname = watcher.chain_id.display_name();
                    for (swap_id, h160) in pending_swaps {
                        let h160_hex = hex::encode(h160);
                        if seen_claimed_hashes.set.contains(&h160_hex)
                            || orderbook.get_secret(&h160_hex).await.is_some()
                        {
                            continue;
                        }
                        if let Some((sig, sec_hex)) =
                            watcher.recover_secret_for_swap(&orderbook, swap_id, &h160).await
                        {
                            dispatch_revealed_secret(
                                cname,
                                &orderbook,
                                &swap_engine,
                                &mut seen_claimed_hashes,
                                &sig,
                                &sec_hex,
                            )
                            .await;
                        }
                    }
                }

                // 3. Background asynchronous balance refresher (runs every 5s without blocking swap loop)
                if last_balance_check.elapsed() >= Duration::from_secs(5) {
                    last_balance_check = std::time::Instant::now();
                    let sol_addr = {
                        let mut v = swap_engine.ctx.vault.lock().await;
                        v.get_solana_address().unwrap_or_default()
                    };
                    if !sol_addr.is_empty() {
                        let _ = watcher.get_sol_balance(&sol_addr).await;
                        let _ = watcher.get_spl_token_balance(&sol_addr, &watcher.usdc_mint).await;
                    }
                }

                // Responsive 2.5s loop for near instant reaction times
                tokio::time::sleep(Duration::from_millis(2500)).await;
            }
        });
    }
}

