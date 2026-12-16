use std::sync::Arc;
use tracing::{info, warn};

use super::types::{BaseSwapOrder, EvmWatcher, TOPIC_SWAP_CLAIMED, TOPIC_SWAP_CREATED};
use crate::chains::BoundedSeenIds;

impl EvmWatcher {
    /// Fetches all active swap orders from HTLC contract using chunked log scanning.
    /// Strictly requires at least 5 confirmations on Base L2 (configurable via BASE_CONFIRMATION_DEPTH) before notifying engine.
    pub async fn fetch_active_orders(&self) -> Result<Vec<BaseSwapOrder>, String> {
        let tip = self.fetch_block_number().await?;
        let depth = std::env::var("BASE_CONFIRMATION_DEPTH")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(5);
        let safe_tip = tip.saturating_sub(depth);
        let last = self
            .last_scanned_order_block
            .load(std::sync::atomic::Ordering::Relaxed);
        let lookback = std::env::var("BASE_STARTUP_LOOKBACK_BLOCKS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(7200);
        let from_block = if last == 0 || last > safe_tip + 200 {
            // Initial scan: look back ~4 hours (7200 blocks) on Base L2
            safe_tip.saturating_sub(lookback)
        } else {
            // Subsequent polls: re-check last 20 blocks for safety up to safe_tip
            last.saturating_sub(20)
        };
        let to_block = safe_tip;

        if from_block > to_block {
            return Ok(Vec::new());
        }

        let logs = self
            .fetch_logs_in_chunks(from_block, to_block, TOPIC_SWAP_CREATED)
            .await?;

        let mut orders = Vec::new();
        let mut all_verified = true;
        for log in logs {
            match self.parse_created_log_checked(&log).await {
                Ok(Some(order)) => {
                    if !order.claimed && !order.refunded {
                        orders.push(order);
                    }
                }
                Ok(None) => {}
                Err(e) => {
                    all_verified = false;
                    warn!(
                        "[{}] Deferring Base order scan cursor past block #{}: {}",
                        self.chain_id.display_name(),
                        to_block,
                        e
                    );
                }
            }
        }
        if all_verified {
            self.last_scanned_order_block
                .store(safe_tip, std::sync::atomic::Ordering::Relaxed);
        }

        Ok(orders)
    }

    /// Fetches all claimed events from HTLC to extract revealed preimages and confirmation flags.
    pub(crate) async fn fetch_claimed_preimage_events(&self) -> Result<Vec<(String, Vec<u8>, bool)>, String> {
        let tip = self.fetch_block_number().await?;
        let confirm_depth = std::env::var("BASE_CLAIM_CONFIRMATION_DEPTH")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(2);
        let safe_tip = tip.saturating_sub(confirm_depth);
        let last = self
            .last_scanned_claim_block
            .load(std::sync::atomic::Ordering::Relaxed);
        let lookback = std::env::var("BASE_STARTUP_LOOKBACK_BLOCKS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(7200);
        let from_block = if last == 0 || last > tip + 200 {
            tip.saturating_sub(lookback)
        } else {
            last.saturating_sub(20)
        };
        let to_block = tip;

        if from_block > to_block {
            return Ok(Vec::new());
        }

        let logs = self
            .fetch_logs_in_chunks(from_block, to_block, TOPIC_SWAP_CLAIMED)
            .await?;
        // Only advance cursor to safe_tip so unconfirmed claim logs remain in window until confirmed.
        let next_cursor = advance_claim_cursor(last, safe_tip);
        self.last_scanned_claim_block
            .store(next_cursor, std::sync::atomic::Ordering::Relaxed);

        let mut claims = Vec::new();
        for log in logs {
            if let Some((swap_id, preimage, block_num_opt)) = self.parse_claimed_log_with_block(&log) {
                let is_confirmed = block_num_opt
                    .map(|bn| bn <= safe_tip)
                    .unwrap_or(false);
                claims.push((swap_id, preimage, is_confirmed));
            }
        }
        Ok(claims)
    }

    /// Fetches all claimed events from HTLC to extract revealed preimages using chunked log scanning.
    pub async fn fetch_claimed_preimages(&self) -> Result<Vec<(String, Vec<u8>)>, String> {
        Ok(self
            .fetch_claimed_preimage_events()
            .await?
            .into_iter()
            .map(|(sid, preimage, _)| (sid, preimage))
            .collect())
    }

    /// Background task: Polls for newly created swaps and revealed secrets.
    pub async fn start_background_polling(
        self: Arc<Self>,
        orderbook: Arc<crate::swap::orderbook::Orderbook>,
        swap_engine: Arc<crate::swap::engine::SwapEngine>,
    ) {
        tokio::spawn(async move {
            info!(
                "[{}] On-chain HTLC watcher loop started",
                self.chain_id.display_name()
            );
            let mut seen_claimed_ids = BoundedSeenIds::new(5000);
            let mut seen_confirmed_ids = BoundedSeenIds::new(5000);
            loop {
                // 1. Scan for newly created swap orders
                match self.fetch_active_orders().await {
                    Ok(orders) => {
                        for order in orders {
                            orderbook.upsert_base_order(order.clone()).await;
                            swap_engine.handle_base_swap_detected(&order).await;
                            let _ = self.tx_events.send(order);
                        }
                    }
                    Err(e) => {
                        warn!(
                            "[{}] Watcher order poll error: {}",
                            self.chain_id.display_name(),
                            e
                        );
                    }
                }

                // 2. Scan for revealed secrets / preimages
                match self.fetch_claimed_preimage_events().await {
                    Ok(claims) => {
                        for (swap_id, mut preimage, is_confirmed) in claims {
                            // Security [C-1]: mark only the exact on-chain swap_id after confirmations,
                            // never raw hash160 (prevents cross-swap claim poisoning from fake 1-wei HTLCs).
                            if is_confirmed {
                                let sid_lower = swap_id.to_lowercase();
                                if seen_confirmed_ids.insert(sid_lower) {
                                    orderbook.mark_base_swap_claimed(&swap_id).await;
                                }
                            }
                            if seen_claimed_ids.insert(swap_id.to_lowercase()) {
                                swap_engine
                                    .handle_base_preimage_revealed(&swap_id, &preimage)
                                    .await;
                            }
                            zeroize::Zeroize::zeroize(&mut preimage);
                        }
                    }
                    Err(e) => {
                        warn!(
                            "[{}] Watcher claim poll error: {}",
                            self.chain_id.display_name(),
                            e
                        );
                    }
                }

                // 3. Asynchronously refresh signer cached balances
                if let Some(signer) = swap_engine.evm_signer.read().await.as_ref() {
                    signer.refresh_cached_balances().await;
                }

                tokio::time::sleep(tokio::time::Duration::from_millis(3500)).await;
            }
        });
    }
}

fn advance_claim_cursor(last: u64, tip: u64) -> u64 {
    if last == 0 || last > tip + 200 { tip } else { last.max(tip) }
}

#[cfg(test)]
mod tests {
    use super::advance_claim_cursor;
    use crate::chains::BoundedSeenIds;

    #[test]
    fn test_bounded_seen_ids_fifo_eviction_and_cursor_monotonicity() {
        let mut seen = BoundedSeenIds::new(3);
        assert!(seen.insert("a".to_string()));
        assert!(!seen.insert("a".to_string()));
        assert!(seen.insert("b".to_string()));
        assert!(seen.insert("c".to_string()));
        assert!(seen.insert("d".to_string()));
        assert!(seen.insert("a".to_string()), "Oldest entry must be FIFO evicted");
        assert!(!seen.insert("d".to_string()), "Newest entry must remain deduplicated");

        assert_eq!(advance_claim_cursor(0, 100), 100);
        assert_eq!(advance_claim_cursor(105, 100), 105, "Small RPC lag must not regress cursor");
        assert_eq!(advance_claim_cursor(500, 100), 100, "Deep chain reset >200 blocks must reset cursor");
    }

    #[test]
    fn test_parse_claimed_log_with_block_extracts_confirmation_height() {
        let (tx, _) = tokio::sync::broadcast::channel(8);
        let watcher = super::super::types::EvmWatcher::new(
            crate::chains::ChainId::BaseSepolia,
            "http://127.0.0.1:8545".into(),
            "0x1111111111111111111111111111111111111111".into(),
            tx,
        );
        let secret = "22".repeat(32);
        let data = format!(
            "0x{:0>64}{:0>64}{}",
            "20", "20", secret
        );
        let log = serde_json::json!({
            "address": "0x1111111111111111111111111111111111111111",
            "blockNumber": "0x64",
            "topics": [
                super::TOPIC_SWAP_CLAIMED,
                format!("0x{}", "33".repeat(32))
            ],
            "data": data,
            "removed": false
        });
        let (sid, sec, bn) = watcher.parse_claimed_log_with_block(&log).expect("valid log");
        assert_eq!(sid, format!("0x{}", "33".repeat(32)));
        assert_eq!(sec.len(), 32);
        assert_eq!(bn, Some(100));
    }
}

