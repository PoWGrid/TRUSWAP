use std::time::{Duration, Instant};
use serde_json::Value;
use tracing::{debug, info};

use crate::relay::protocol::RelayOrderSide;
use crate::relay::state::HotOrderbookState;
use super::types::{
    SolanaWatcher, MIN_SOL_CLAIM_LAMPORTS, MIN_SOL_CLAIM_NEW_ATA_LAMPORTS,
};

pub(crate) use crate::chains::solana::rpc::parse_canonical_ata_spl_token_atomic;

pub(crate) fn has_canonical_spl_ata(accounts: &[Value], owner: &str, expected_mint: &str) -> bool {
    let Ok(expected_ata) = crate::chains::solana::pda::find_associated_token_address(
        owner.trim(),
        expected_mint.trim(),
    ) else {
        return false;
    };
    accounts.iter().any(|acc| {
        acc.get("pubkey")
            .and_then(|p| p.as_str())
            .is_some_and(|pk| pk == expected_ata)
    })
}
#[cfg(test)]
pub(crate) use crate::chains::solana::rpc::parse_spendable_spl_token_atomic as parse_spendable_spl_usdc_atomic;

impl SolanaWatcher {
    /// Dispatches a JSON-RPC payload to Solana RPC
    pub(crate) async fn send_rpc(&self, payload: &Value) -> Result<Value, String> {
        let _permit = self
            .rpc_semaphore
            .acquire()
            .await
            .map_err(|e| format!("Semaphore error: {}", e))?;

        let endpoints: Vec<&str> = if !self.endpoints.is_empty() {
            self.endpoints.iter().map(String::as_str).collect()
        } else {
            vec![self.rpc_url.as_str()]
        };

        let method = payload.get("method").and_then(|m| m.as_str()).unwrap_or("rpc");
        crate::chains::solana::rpc::post_json_rpc_envelope(
            &self.http_client,
            &endpoints,
            payload,
            method,
            true,
        )
        .await
        .map_err(|e| format!("All Solana RPC endpoints failed: {}", e))
    }

    /// Fetches fresh native SOL balance directly from RPC (in lamports)
    async fn fetch_sol_balance_rpc(&self, clean: &str) -> Result<u64, String> {
        let payload = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "getBalance",
            "params": [clean, { "commitment": "confirmed" }]
        });

        let body = self.send_rpc(&payload).await?;
        body.get("result")
            .and_then(|r| r.get("value"))
            .and_then(|v| v.as_u64())
            .ok_or_else(|| "Failed to parse Solana getBalance result".to_string())
    }

    /// Fetches fresh SPL USDC balance and canonical ATA existence directly from RPC
    pub(crate) async fn fetch_usdc_balance_and_ata_rpc(&self, clean: &str) -> Result<(f64, bool), String> {
        let payload = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "getTokenAccountsByOwner",
            "params": [
                clean,
                { "mint": self.usdc_mint },
                { "encoding": "jsonParsed", "commitment": "confirmed" }
            ]
        });

        let body = self.send_rpc(&payload).await?;
        let arr = body
            .get("result")
            .and_then(|r| r.get("value"))
            .and_then(|v| v.as_array())
            .ok_or_else(|| "Failed to parse Solana getTokenAccountsByOwner result".to_string())?;

        let total_atomic = parse_canonical_ata_spl_token_atomic(arr, clean, &self.usdc_mint);
        let has_ata = has_canonical_spl_ata(arr, clean, &self.usdc_mint);
        Ok((crate::core::units::atomic_to_usdc(total_atomic), has_ata))
    }

    /// Fetches fresh SPL USDC balance directly from RPC (canonical ATA only; fails closed on malformed RPC responses)
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) async fn fetch_usdc_balance_rpc(&self, clean: &str) -> Result<f64, String> {
        self.fetch_usdc_balance_and_ata_rpc(clean).await.map(|(usdc, _)| usdc)
    }

    /// Returns `(sol_lamports, usdc_bal, has_canonical_usdc_ata)` with a 2-second in-memory cache
    pub async fn get_balances_with_ata_status(&self, address: &str) -> Result<(u64, f64, bool), String> {
        let clean = address.trim();
        if clean.len() < 32 || clean.len() > 44 {
            return Err("Invalid Solana address length".to_string());
        }
        let decoded = match crate::core::keys::base58_decode(clean) {
            Some(b) if b.len() == 32 => b,
            _ => return Err("Invalid Solana address base58 format".to_string()),
        };
        if decoded.iter().all(|&b| b == 0) {
            return Err("Solana address cannot be zero/system address".to_string());
        }

        // 1. Check unified atomic in-memory cache (TTL: 2s)
        {
            let cache = self.balance_cache.read().await;
            if let Some((instant, sol, usdc, has_ata)) = cache.get(clean) {
                if instant.elapsed() < Duration::from_secs(2) {
                    return Ok((*sol, *usdc, *has_ata));
                }
            }
        }

        // 2. Fetch fresh balances + ATA presence from RPC
        let sol = self.fetch_sol_balance_rpc(clean).await?;
        let (usdc, has_ata) = self.fetch_usdc_balance_and_ata_rpc(clean).await?;

        // 3. Atomically update single bounded cache with consistent (sol, usdc, has_ata)
        let now = Instant::now();
        {
            let mut cache = self.balance_cache.write().await;
            if cache.len() >= 4096 {
                cache.retain(|_, (t, _, _, _)| t.elapsed() < Duration::from_secs(10));
                if cache.len() >= 8192 {
                    let excess = cache.len() - 4096;
                    let drop_keys: Vec<String> = cache.keys().take(excess).cloned().collect();
                    for k in drop_keys {
                        cache.remove(&k);
                    }
                }
            }
            cache.insert(clean.to_string(), (now, sol, usdc, has_ata));
        }

        Ok((sol, usdc, has_ata))
    }

    /// Returns `(sol_lamports, usdc_bal)` with a 2-second in-memory cache
    pub async fn get_balances_batch(&self, address: &str) -> Result<(u64, f64), String> {
        self.get_balances_with_ata_status(address)
            .await
            .map(|(sol, usdc, _)| (sol, usdc))
    }

    /// Queries SOL balance (in lamports) using cached batch lookup
    pub async fn get_sol_balance(&self, address: &str) -> Result<u64, String> {
        self.get_balances_batch(address).await.map(|(sol, _)| sol)
    }

    /// Queries SPL-token USDC balance using cached batch lookup
    pub async fn get_usdc_balance(&self, address: &str) -> Result<f64, String> {
        self.get_balances_batch(address).await.map(|(_, usdc)| usdc)
    }

    /// Verifies maker balances and removes invalid/depleted orders from HotOrderbookState
    pub async fn verify_maker_balances(
        &self,
        orderbook: &HotOrderbookState,
        maker_solana_address: &str,
    ) {
        let order_ids = orderbook.get_orders_by_solana_maker(maker_solana_address).await;
        if order_ids.is_empty() {
            return;
        }

        let (committed_usdc_atomic, _has_committed_lock) = orderbook
            .get_unconfirmed_usdc_commitments(
                maker_solana_address,
                true,
                crate::relay::state::ORDER_RESERVATION_TTL_SECS,
            )
            .await;

        let orders_map = orderbook.orders.read().await;
        let mut total_atomic_needed = 0u64;
        let mut has_buy_tru = false;
        let mut has_sell_tru = false;

        for id in &order_ids {
            if let Some(order) = orders_map.get(id) {
                if !order.is_matched && order.chain == "solana" {
                    if order.side == RelayOrderSide::BuyTru {
                        has_buy_tru = true;
                        let order_atomic = crate::core::units::usdc_to_atomic(order.amount_usdc).unwrap_or(0);
                        total_atomic_needed = total_atomic_needed.saturating_add(order_atomic);
                    } else {
                        has_sell_tru = true;
                    }
                }
            }
        }
        drop(orders_map);

        if !has_buy_tru && !has_sell_tru {
            return;
        }

        let (sol_lamports, usdc_bal, has_ata) = match self.get_balances_with_ata_status(maker_solana_address).await {
            Ok(b) => b,
            Err(e) => {
                debug!("[SOLANA-WATCHER] Failed to fetch balances for {}: {}", maker_solana_address, e);
                return;
            }
        };

        // 1. Verify minimum SOL for gas/rent (3.0m if canonical USDC ATA is not yet created, else 0.9m)
        let claim_min_lamports = if has_ata {
            MIN_SOL_CLAIM_LAMPORTS
        } else {
            MIN_SOL_CLAIM_NEW_ATA_LAMPORTS
        };
        if sol_lamports < claim_min_lamports {
            info!(
                "[SOLANA-WATCHER] Maker {} SOL balance ({} lamports) below claim threshold ({} lamports, has_ata={}), pruning all orders",
                maker_solana_address, sol_lamports, claim_min_lamports, has_ata
            );
            for id in &order_ids {
                let should_remove = orderbook.orders.read().await.get(id).map(|o| !o.is_matched && o.chain == "solana").unwrap_or(false);
                if should_remove {
                    orderbook.remove_order_if_unmatched(id, "Insufficient SOL for network fees on Solana").await;
                }
            }
            return;
        }

        if has_buy_tru && sol_lamports < self.min_sol_lamports {
            info!(
                "[SOLANA-WATCHER] Maker {} SOL balance ({} lamports) below buy lock rent threshold ({} lamports), pruning buy orders",
                maker_solana_address, sol_lamports, self.min_sol_lamports
            );
            for id in &order_ids {
                let is_unmatched_buy = orderbook.orders.read().await.get(id).map(|o| o.chain == "solana" && o.side == RelayOrderSide::BuyTru && !o.is_matched).unwrap_or(false);
                if is_unmatched_buy {
                    orderbook.remove_order_if_unmatched(id, "Insufficient SOL for PDA rent on Solana").await;
                }
            }
        }

        // 2. Verify SPL-USDC balance for unmatched BUY_TRU orders after deducting unconfirmed in-flight commitments
        let still_has_buy = {
            let ol = orderbook.orders.read().await;
            order_ids.iter().any(|id| ol.get(id).map(|o| o.chain == "solana" && o.side == RelayOrderSide::BuyTru && !o.is_matched).unwrap_or(false))
        };

        let usdc_avail_atomic = crate::core::units::usdc_to_atomic(usdc_bal)
            .unwrap_or(0)
            .saturating_sub(committed_usdc_atomic);
        if still_has_buy && usdc_avail_atomic < total_atomic_needed {
            info!(
                "[SOLANA-WATCHER] Maker {} free SPL-USDC balance ({:.2}, committed {:.2}) below required ({:.2}), pruning excess buy orders",
                maker_solana_address,
                crate::core::units::atomic_to_usdc(usdc_avail_atomic),
                crate::core::units::atomic_to_usdc(committed_usdc_atomic),
                crate::core::units::atomic_to_usdc(total_atomic_needed)
            );
            let mut cumulative_atomic = 0u64;
            for id in &order_ids {
                let (is_unmatched_buy, amount_usdc) = orderbook.orders.read().await
                    .get(id)
                    .map(|o| (o.chain == "solana" && o.side == RelayOrderSide::BuyTru && !o.is_matched, o.amount_usdc))
                    .unwrap_or((false, 0.0));
                if is_unmatched_buy {
                    let order_atomic = crate::core::units::usdc_to_atomic(amount_usdc).unwrap_or(0);
                    if cumulative_atomic.saturating_add(order_atomic) <= usdc_avail_atomic {
                        cumulative_atomic = cumulative_atomic.saturating_add(order_atomic);
                    } else {
                        orderbook.remove_order_if_unmatched(id, "Insufficient SPL-USDC balance on Solana for excess order").await;
                    }
                }
            }
        }
    }
}

