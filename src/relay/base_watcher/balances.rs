use std::time::{Duration, Instant};
use serde_json::Value;
use tracing::{debug, info};

use crate::relay::protocol::RelayOrderSide;
use crate::relay::state::HotOrderbookState;
use super::types::BaseWatcher;

impl BaseWatcher {
    /// Dispatches a JSON-RPC payload trying primary RPC and fallback endpoints
    pub(crate) async fn send_rpc(&self, payload: &Value) -> Result<Value, String> {
        let _permit = self
            .rpc_semaphore
            .acquire()
            .await
            .map_err(|e| format!("Semaphore error: {}", e))?;

        let mut fallbacks = vec![self.rpc_url.as_str()];
        if crate::config::networks::is_official_base_rpc_for_network(&self.rpc_url, self.is_testnet) {
            let defaults = if self.is_testnet {
                crate::config::BASE_SEPOLIA_FALLBACK_RPCS
            } else {
                crate::config::BASE_MAINNET_FALLBACK_RPCS
            };
            for fb in defaults {
                if *fb != self.rpc_url.as_str() {
                    fallbacks.push(*fb);
                }
            }
        }

        let mut last_err = String::new();
        for ep in fallbacks {
            match self.http_client.post(ep).json(payload).send().await {
                Ok(resp) => {
                    if resp.status().is_success() {
                        if let Ok(body) = resp.json::<Value>().await {
                            let ok = if payload.is_array() {
                                body.as_array().is_some_and(|arr| {
                                    !arr.is_empty()
                                        && arr.iter().all(|item| {
                                            item.get("error").is_none_or(|e| e.is_null())
                                        })
                                })
                            } else {
                                body.get("error").is_none_or(|e| e.is_null())
                            };
                            if ok {
                                return Ok(body);
                            } else {
                                last_err = format!("RPC error on {}: {:?}", ep, body);
                            }
                        }
                    } else {
                        last_err = format!("HTTP error {} on {}", resp.status(), ep);
                    }
                }
                Err(e) => {
                    last_err = format!("Connection error on {}: {}", ep, e);
                }
            }
        }
        Err(format!("All Base RPC endpoints failed: {}", last_err))
    }

    /// Fetches native ETH balance of an address in Wei
    pub async fn get_eth_balance(&self, address: &str) -> Result<u128, String> {
        let clean_addr = address.strip_prefix("0x").unwrap_or(address).trim().to_lowercase();
        let addr_bytes = hex::decode(&clean_addr).map_err(|e| format!("Invalid Base address hex: {}", e))?;
        if addr_bytes.len() != 20 || addr_bytes.iter().all(|&b| b == 0) {
            return Err("Base address must be exactly 20 non-zero bytes (40 hex characters)".to_string());
        }

        let payload = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "eth_getBalance",
            "params": [format!("0x{}", hex::encode(&addr_bytes)), "latest"]
        });

        let body = self.send_rpc(&payload).await?;
        let hex_val = body
            .get("result")
            .and_then(|r| r.as_str())
            .ok_or_else(|| "Failed to parse eth_getBalance result".to_string())?;

        let clean = hex_val.strip_prefix("0x").unwrap_or(hex_val);
        let balance_wei = u128::from_str_radix(clean, 16)
            .map_err(|e| format!("Failed to parse ETH balance hex: {}", e))?;

        let gas_stale = {
            let guard = self.last_gas_price_updated.read().await;
            guard.map(|t| t.elapsed() >= Duration::from_secs(30)).unwrap_or(true)
        };
        if gas_stale {
            let gp_payload = serde_json::json!({
                "jsonrpc": "2.0",
                "id": 9,
                "method": "eth_gasPrice",
                "params": []
            });
            if let Ok(gp_body) = self.send_rpc(&gp_payload).await {
                if let Some(hex_gp) = gp_body.get("result").and_then(|r| r.as_str()) {
                    let clean_gp = hex_gp.strip_prefix("0x").unwrap_or(hex_gp);
                    if let Ok(gp) = u128::from_str_radix(clean_gp, 16) {
                        *self.last_gas_price_wei.write().await = gp;
                        *self.last_gas_price_updated.write().await = Some(Instant::now());
                    }
                }
            }
        }

        Ok(balance_wei)
    }

    /// Fetches ERC-20 USDC balance of an address via standard `balanceOf(address)` ABI
    pub async fn get_usdc_balance(&self, address: &str) -> Result<f64, String> {
        let clean_addr = address.strip_prefix("0x").unwrap_or(address).trim().to_lowercase();
        let addr_bytes = hex::decode(&clean_addr).map_err(|e| format!("Invalid Base address hex: {}", e))?;
        if addr_bytes.len() != 20 || addr_bytes.iter().all(|&b| b == 0) {
            return Err("Base address must be exactly 20 non-zero bytes (40 hex characters)".to_string());
        }

        let mut data = Vec::with_capacity(36);
        data.extend_from_slice(&[0x70, 0xa0, 0x82, 0x31]); // balanceOf(address)
        data.extend_from_slice(&[0u8; 12]);
        data.extend_from_slice(&addr_bytes);

        let payload = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "eth_call",
            "params": [
                {
                    "to": self.usdc_contract,
                    "data": format!("0x{}", hex::encode(&data))
                },
                "latest"
            ]
        });

        let body = self.send_rpc(&payload).await?;
        let hex_val = body
            .get("result")
            .and_then(|r| r.as_str())
            .ok_or_else(|| "Failed to parse eth_call balanceOf result".to_string())?;

        let clean = hex_val.strip_prefix("0x").unwrap_or(hex_val);
        let raw_units = u128::from_str_radix(clean, 16).map_err(|e| format!("Failed to parse USDC balance hex: {}", e))?;
        let atomic = u64::try_from(raw_units).unwrap_or(u64::MAX);

        // USDC uses 6 decimals: 1 USDC = 1,000,000 units
        Ok(crate::core::units::atomic_to_usdc(atomic))
    }

    /// Fetches all required balances in a single optimized JSON-RPC multicall batch
    pub async fn get_balances_batch(&self, address: &str) -> Result<(u128, f64, u128), String> {
        let clean_addr = address.strip_prefix("0x").unwrap_or(address).trim().to_lowercase();
        let addr_bytes = hex::decode(&clean_addr).map_err(|e| format!("Invalid Base address hex: {}", e))?;
        if addr_bytes.len() != 20 || addr_bytes.iter().all(|&b| b == 0) {
            return Err("Base address must be exactly 20 non-zero bytes (40 hex characters)".to_string());
        }

        // 1. Check in-memory cache (TTL: 2s)
        {
            let cache = self.balance_cache.read().await;
            if let Some((instant, eth_wei, usdc_bal, min_gas_wei)) = cache.get(&clean_addr) {
                if instant.elapsed() < Duration::from_secs(2) {
                    return Ok((*eth_wei, *usdc_bal, *min_gas_wei));
                }
            }
        }

        // 2. Multicall batch payload
        let mut data = Vec::with_capacity(36);
        data.extend_from_slice(&[0x70, 0xa0, 0x82, 0x31]); // balanceOf(address)
        data.extend_from_slice(&[0u8; 12]);
        data.extend_from_slice(&addr_bytes);

        let batch_payload = serde_json::json!([
            { "jsonrpc": "2.0", "id": 1, "method": "eth_getBalance", "params": [format!("0x{}", hex::encode(&addr_bytes)), "latest"] },
            { "jsonrpc": "2.0", "id": 2, "method": "eth_call", "params": [{ "to": self.usdc_contract, "data": format!("0x{}", hex::encode(&data)) }, "latest"] },
            { "jsonrpc": "2.0", "id": 3, "method": "eth_gasPrice", "params": [] }
        ]);

        let body = self.send_rpc(&batch_payload).await?;
        let items = body.as_array().ok_or_else(|| "Expected JSON-RPC array batch response".to_string())?;

        let mut eth_res: Option<u128> = None;
        let mut usdc_res: Option<f64> = None;
        let mut gas_price_res: Option<u128> = None;

        for item in items {
            let id = item.get("id").and_then(|i| i.as_u64()).unwrap_or(0);
            if let Some(err) = item.get("error").filter(|e| !e.is_null()) {
                return Err(format!("RPC error for id {}: {}", id, err));
            }
            if let Some(hex_str) = item.get("result").and_then(|r| r.as_str()) {
                let clean = hex_str.strip_prefix("0x").unwrap_or(hex_str).trim();
                if id == 1 {
                    if clean.is_empty() {
                        return Err("Empty hex result for eth_getBalance in batch response".to_string());
                    }
                    let wei = u128::from_str_radix(clean, 16)
                        .map_err(|e| format!("Malformed eth_getBalance hex in batch: {}", e))?;
                    eth_res = Some(wei);
                } else if id == 2 {
                    if clean.is_empty() {
                        return Err("Empty hex result for USDC balanceOf in batch response".to_string());
                    }
                    let units = u128::from_str_radix(clean, 16)
                        .map_err(|e| format!("Malformed USDC balanceOf hex in batch: {}", e))?;
                    let atomic = u64::try_from(units).unwrap_or(u64::MAX);
                    usdc_res = Some(crate::core::units::atomic_to_usdc(atomic));
                } else if id == 3 && !clean.is_empty() {
                    if let Ok(gp) = u128::from_str_radix(clean, 16) {
                        gas_price_res = Some(gp);
                    }
                }
            }
        }

        let eth_wei = eth_res.ok_or_else(|| "Missing eth_getBalance in batch response".to_string())?;
        let usdc_bal = usdc_res.ok_or_else(|| "Missing USDC balanceOf in batch response".to_string())?;
        let gas_price_wei = gas_price_res.unwrap_or(20_000_000); // 0.02 Gwei fallback

        *self.last_gas_price_wei.write().await = gas_price_wei;
        *self.last_gas_price_updated.write().await = Some(Instant::now());

        let l2_cost = 240_000u128.saturating_mul(gas_price_wei);
        let l1_cost = 10_000_000_000_000u128; // ~0.000010 ETH typical L1 blob overhead on Base
        let min_gas_wei = l2_cost.saturating_add(l1_cost).saturating_mul(125) / 100;

        // 3. Update bounded cache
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
            cache.insert(clean_addr, (Instant::now(), eth_wei, usdc_bal, min_gas_wei));
        }

        Ok((eth_wei, usdc_bal, min_gas_wei))
    }

    /// Dynamically computes minimum required gas to claim USDC on Base (refreshing gas price if stale)
    pub async fn get_claim_gas_threshold(&self) -> u128 {
        let gas_stale = {
            let guard = self.last_gas_price_updated.read().await;
            guard.map(|t| t.elapsed() >= Duration::from_secs(30)).unwrap_or(true)
        };
        if gas_stale {
            let gp_payload = serde_json::json!({
                "jsonrpc": "2.0",
                "id": 9,
                "method": "eth_gasPrice",
                "params": []
            });
            if let Ok(gp_body) = self.send_rpc(&gp_payload).await {
                if let Some(hex_gp) = gp_body.get("result").and_then(|r| r.as_str()) {
                    let clean_gp = hex_gp.strip_prefix("0x").unwrap_or(hex_gp).trim();
                    if !clean_gp.is_empty() {
                        if let Ok(gp) = u128::from_str_radix(clean_gp, 16) {
                            *self.last_gas_price_wei.write().await = gp;
                            *self.last_gas_price_updated.write().await = Some(Instant::now());
                        }
                    }
                }
            }
        }
        let gp = *self.last_gas_price_wei.read().await;
        let l2_cost = 250_000u128.saturating_mul(gp);
        let l1_cost = 8_000_000_000_000u128; // ~0.000008 ETH typical L1 blob overhead for claim
        l2_cost.saturating_add(l1_cost).saturating_mul(125) / 100
    }

    /// Checks if a maker has sufficient ETH for gas and USDC for any active orders
    pub async fn verify_maker_balances(
        &self,
        orderbook: &HotOrderbookState,
        maker_base_address: &str,
    ) {
        let order_ids = orderbook.get_orders_by_base_maker(maker_base_address).await;
        if order_ids.is_empty() {
            return;
        }

        let (committed_usdc_atomic, _has_committed_lock) = orderbook
            .get_unconfirmed_usdc_commitments(
                maker_base_address,
                false,
                crate::relay::state::ORDER_RESERVATION_TTL_SECS,
            )
            .await;

        let orders_map = orderbook.orders.read().await;
        let mut max_atomic_needed = 0u64;
        let mut has_buy_tru = false;
        let mut has_sell_tru = false;

        for id in &order_ids {
            if let Some(order) = orders_map.get(id) {
                if order.chain == "base" && !order.is_matched {
                    if order.side == RelayOrderSide::BuyTru {
                        has_buy_tru = true;
                        let order_atomic = crate::core::units::usdc_to_atomic(order.amount_usdc).unwrap_or(0);
                        max_atomic_needed = max_atomic_needed.saturating_add(order_atomic);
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

        let (eth_wei, usdc_available, min_gas_wei) = match self.get_balances_batch(maker_base_address).await {
            Ok(b) => b,
            Err(e) => {
                debug!("[BASE-WATCHER] Could not fetch balances for {}: {}", maker_base_address, e);
                return;
            }
        };

        // 1. Verify minimum ETH for gas: < claim_threshold prunes all unmatched Base orders;
        //    < lock_gas prunes unmatched BuyTru orders while keeping unmatched SellTru orders.
        let claim_threshold = self.get_claim_gas_threshold().await;
        if eth_wei < claim_threshold {
            info!(
                "[BASE-WATCHER] Maker {} ETH balance ({} Wei) below claim gas threshold ({} Wei), pruning all unmatched orders",
                maker_base_address, eth_wei, claim_threshold
            );
            for id in &order_ids {
                let should_remove = orderbook
                    .orders
                    .read()
                    .await
                    .get(id)
                    .map(|o| o.chain == "base" && !o.is_matched)
                    .unwrap_or(false);
                if should_remove {
                    orderbook.remove_order_if_unmatched(id, "Insufficient ETH for gas on Base").await;
                }
            }
            return;
        }

        let lock_gas = min_gas_wei.max(self.min_eth_gas_wei);
        if has_buy_tru && eth_wei < lock_gas {
            info!(
                "[BASE-WATCHER] Maker {} ETH balance ({} Wei) below buy lock gas threshold ({} Wei), pruning buy orders",
                maker_base_address, eth_wei, lock_gas
            );
            for id in &order_ids {
                let is_unmatched_buy = orderbook
                    .orders
                    .read()
                    .await
                    .get(id)
                    .map(|o| o.chain == "base" && o.side == RelayOrderSide::BuyTru && !o.is_matched)
                    .unwrap_or(false);
                if is_unmatched_buy {
                    orderbook.remove_order_if_unmatched(id, "Insufficient ETH for gas on Base").await;
                }
            }
        }

        // 2. Verify USDC balance for unmatched BUY_TRU orders after deducting unconfirmed in-flight commitments
        let still_has_buy = {
            let ol = orderbook.orders.read().await;
            order_ids
                .iter()
                .any(|id| ol.get(id).map(|o| o.chain == "base" && o.side == RelayOrderSide::BuyTru && !o.is_matched).unwrap_or(false))
        };
        if still_has_buy {
            let usdc_avail_atomic = crate::core::units::usdc_to_atomic(usdc_available)
                .unwrap_or(0)
                .saturating_sub(committed_usdc_atomic);
            if usdc_avail_atomic < max_atomic_needed {
                info!(
                    "[BASE-WATCHER] Maker {} free USDC balance ({:.2}, committed {:.2}) below required ({:.2}), pruning excess buy orders",
                    maker_base_address,
                    crate::core::units::atomic_to_usdc(usdc_avail_atomic),
                    crate::core::units::atomic_to_usdc(committed_usdc_atomic),
                    crate::core::units::atomic_to_usdc(max_atomic_needed)
                );
                let mut cumulative_atomic = 0u64;
                for id in &order_ids {
                    let (is_unmatched_buy, amount_usdc) = orderbook
                        .orders
                        .read()
                        .await
                        .get(id)
                        .map(|o| (o.chain == "base" && o.side == RelayOrderSide::BuyTru && !o.is_matched, o.amount_usdc))
                        .unwrap_or((false, 0.0));

                    if is_unmatched_buy {
                        let order_atomic = crate::core::units::usdc_to_atomic(amount_usdc).unwrap_or(0);
                        if cumulative_atomic.saturating_add(order_atomic) <= usdc_avail_atomic {
                            cumulative_atomic = cumulative_atomic.saturating_add(order_atomic);
                        } else {
                            orderbook.remove_order_if_unmatched(id, "Insufficient USDC balance on Base for excess order").await;
                        }
                    }
                }
            }
        }
    }
}
