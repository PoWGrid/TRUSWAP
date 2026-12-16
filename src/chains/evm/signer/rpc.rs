//! JSON-RPC query and fee estimation methods for EVM.

use std::time::Duration;
use serde_json::json;
use super::EvmSigner;

pub(crate) fn extract_clean_hex<'a>(res: &'a serde_json::Value, ctx: &str) -> Result<&'a str, String> {
    let hex_val = res.get("result").and_then(|r| r.as_str()).ok_or_else(|| {
        let msg = res.get("error").and_then(|e| e.get("message")).and_then(|m| m.as_str()).unwrap_or("missing result");
        format!("{} RPC error: {}", ctx, msg)
    })?;
    Ok(crate::core::strip_0x_prefix(hex_val))
}

impl EvmSigner {
    pub(crate) fn validate_evm_addr_hex(addr: &str, reject_zero: bool) -> Result<String, String> {
        let trimmed = addr.trim();
        let clean = crate::core::strip_0x_prefix(trimmed).to_lowercase();
        if clean.len() != 40 || !clean.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!("Invalid EVM address '{}': expected 40 hex characters", trimmed));
        }
        if reject_zero && clean.bytes().all(|b| b == b'0') {
            return Err("EVM address cannot be the zero address (0x0000...0000)".to_string());
        }
        Ok(clean)
    }

    /// Queries current native ETH balance in Wei (u128).
    pub async fn get_eth_balance_wei(&self, addr: Option<&str>) -> Result<u128, String> {
        let clean_target = Self::validate_evm_addr_hex(addr.unwrap_or(&self.address), true)?;
        let target = format!("0x{}", clean_target);
        let payload = json!({"jsonrpc": "2.0", "id": 1, "method": "eth_getBalance", "params": [target, "latest"]});
        let res = self.send_rpc(&payload).await?;
        let clean = extract_clean_hex(&res, "eth_getBalance")?;
        if clean.is_empty() { return Ok(0); }
        u128::from_str_radix(clean, 16).map_err(|e| format!("Invalid ETH balance hex: {}", e))
    }

    /// Queries current native ETH balance in ether.
    pub async fn get_eth_balance(&self, addr: Option<&str>) -> Result<f64, String> {
        let wei = self.get_eth_balance_wei(addr).await?;
        let bal = crate::core::units::wei_to_eth(wei);
        if addr.is_none() || addr == Some(&self.address) {
            *self.cached_eth.write().await = Some(bal);
        }
        Ok(bal)
    }

    /// Returns cached ETH balance or fetches from RPC if uncached.
    pub async fn get_cached_or_fetch_eth_balance(&self, addr: Option<&str>) -> Result<f64, String> {
        if addr.is_none() || addr == Some(&self.address) {
            if let Some(bal) = *self.cached_eth.read().await {
                return Ok(bal);
            }
        }
        self.get_eth_balance(addr).await
    }

    /// Returns cached USDC balance or fetches from RPC if uncached.
    pub async fn get_cached_or_fetch_usdc_balance(&self, addr: Option<&str>) -> Result<f64, String> {
        if addr.is_none() || addr == Some(&self.address) {
            if let Some(bal) = *self.cached_usdc.read().await {
                return Ok(bal);
            }
        }
        self.get_usdc_balance(addr).await
    }

    /// Refreshes cached ETH and USDC balances asynchronously.
    pub async fn refresh_cached_balances(&self) {
        let _ = self.get_eth_balance(None).await;
        let _ = self.get_usdc_balance(None).await;
    }

    /// Queries current ERC-20 USDC balance in atomic units (6 decimals, u64).
    pub async fn get_usdc_balance_atomic(&self, addr: Option<&str>) -> Result<u64, String> {
        let clean_target = Self::validate_evm_addr_hex(addr.unwrap_or(&self.address), true)?;
        let call_data = format!("0x70a08231{:0>64}", clean_target);
        let payload = json!({"jsonrpc": "2.0", "id": 2, "method": "eth_call", "params": [{"to": self.usdc_contract, "data": call_data}, "latest"]});
        let res = self.send_rpc(&payload).await?;
        let clean = extract_clean_hex(&res, "eth_call USDC balance")?;
        if clean.is_empty() { return Ok(0); }
        let atomic = u128::from_str_radix(clean, 16).map_err(|e| format!("Invalid USDC hex: {}", e))?;
        Ok(u64::try_from(atomic).unwrap_or(u64::MAX))
    }

    /// Queries current ERC-20 USDC balance in tokens (6 decimals).
    pub async fn get_usdc_balance(&self, addr: Option<&str>) -> Result<f64, String> {
        let atomic = self.get_usdc_balance_atomic(addr).await?;
        let bal = crate::core::units::atomic_to_usdc(atomic);
        if addr.is_none() || addr == Some(&self.address) {
            *self.cached_usdc.write().await = Some(bal);
        }
        Ok(bal)
    }

    /// Queries pending nonce for transaction ordering.
    pub async fn get_nonce(&self) -> Result<u64, String> {
        let payload = json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "eth_getTransactionCount",
            "params": [&self.address, "pending"]
        });
        let res = self.send_rpc(&payload).await?;
        let clean = extract_clean_hex(&res, "get_nonce")?;
        if clean.is_empty() { return Ok(0); }
        u64::from_str_radix(clean, 16).map_err(|e| format!("Failed to parse pending nonce: {}", e))
    }

    /// Queries mined (latest confirmed) nonce from canonical blocks.
    pub async fn get_mined_nonce(&self) -> Result<u64, String> {
        let payload = json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "eth_getTransactionCount",
            "params": [&self.address, "latest"]
        });
        let res = self.send_rpc(&payload).await?;
        let clean = extract_clean_hex(&res, "get_mined_nonce")?;
        if clean.is_empty() { return Ok(0); }
        u64::from_str_radix(clean, 16).map_err(|e| format!("Failed to parse latest nonce: {}", e))
    }

    /// Queries current network gas price in wei with 30% safety margin and strict sanity cap.
    pub async fn get_gas_price(&self) -> Result<u64, String> {
        let payload = json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "eth_gasPrice",
            "params": []
        });
        let res = self.send_rpc(&payload).await?;
        super::parse_and_cap_gas_price(extract_clean_hex(&res, "eth_gasPrice")?)
    }

    /// Queries EIP-1559 fees `(max_priority_fee_per_gas, max_fee_per_gas)` from latest block base fee + priority tip.
    /// Returns `Ok(None)` if the RPC does not advertise `baseFeePerGas` (clean Type-0 fallback), or `Err` on unsafe fees.
    pub async fn get_eip1559_fees(&self) -> Result<Option<(u64, u64)>, String> {
        let block_payload = json!({
            "jsonrpc": "2.0",
            "id": 41,
            "method": "eth_getBlockByNumber",
            "params": ["latest", false]
        });
        let block_res = self.send_rpc(&block_payload).await?;
        let Some(base_fee_hex) = block_res
            .get("result")
            .and_then(|r| r.get("baseFeePerGas"))
            .and_then(|v| v.as_str())
        else {
            return Ok(None);
        };
        let clean_base = crate::core::strip_0x_prefix(base_fee_hex);
        if clean_base.is_empty() {
            return Ok(None);
        }
        let base_fee = u64::from_str_radix(clean_base, 16)
            .map_err(|e| format!("Invalid baseFeePerGas hex: {}", e))?;

        let prio_payload = json!({
            "jsonrpc": "2.0",
            "id": 42,
            "method": "eth_maxPriorityFeePerGas",
            "params": []
        });
        let raw_prio = match self.send_rpc(&prio_payload).await {
            Ok(res) => {
                if let Some(hex_val) = res.get("result").and_then(|r| r.as_str()) {
                    let clean_prio = crate::core::strip_0x_prefix(hex_val);
                    if clean_prio.is_empty() {
                        1_000_000
                    } else {
                        u64::from_str_radix(clean_prio, 16)
                            .map_err(|e| format!("Invalid eth_maxPriorityFeePerGas hex: {}", e))?
                    }
                } else {
                    1_000_000
                }
            }
            Err(_) => 1_000_000,
        };

        // Base L2 can report sub-wei or 0 priority fee on idle blocks; enforce >= 1_000_000 wei (0.001 gwei) floor.
        let max_priority_fee = raw_prio.max(1_000_000);
        let max_fee = base_fee
            .checked_mul(2)
            .and_then(|b| b.checked_add(max_priority_fee))
            .ok_or_else(|| "EIP-1559 maxFeePerGas overflow".to_string())?;

        if max_fee > super::MAX_SAFE_GAS_PRICE_WEI {
            return Err(format!(
                "EIP-1559 maxFeePerGas {} wei exceeds safe cap {} wei",
                max_fee,
                super::MAX_SAFE_GAS_PRICE_WEI
            ));
        }

        Ok(Some((max_priority_fee, max_fee)))
    }

    /// Queries OP-Stack GasPriceOracle for estimated L1 data fee.
    pub async fn get_l1_fee_estimate(&self, gas_limit: u64) -> Result<u64, String> {
        let dummy_len = if gas_limit == 21_000 { 80usize } else { 120usize };
        let mut call_data = Vec::with_capacity(4 + 32 + 32 + dummy_len.div_ceil(32) * 32);
        call_data.extend_from_slice(&[0x49, 0x94, 0x8e, 0x0e]);
        call_data.extend_from_slice(&[0u8; 31]);
        call_data.push(0x20);
        let mut len_bytes = [0u8; 32];
        let len_u128 = dummy_len as u128;
        len_bytes[16..32].copy_from_slice(&len_u128.to_be_bytes());
        call_data.extend_from_slice(&len_bytes);
        call_data.extend(std::iter::repeat_n(0x11, dummy_len));
        while !(call_data.len() - 4).is_multiple_of(32) {
            call_data.push(0);
        }

        let payload = json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "eth_call",
            "params": [
                {
                    "to": "0x420000000000000000000000000000000000000F",
                    "data": format!("0x{}", hex::encode(&call_data))
                },
                "latest"
            ]
        });
        let res = self.send_rpc(&payload).await?;
        let hex_val = res.get("result").and_then(|r| r.as_str()).ok_or_else(|| {
            let msg = res.get("error").and_then(|e| e.get("message")).and_then(|m| m.as_str()).unwrap_or("missing result");
            format!("get_l1_fee_estimate RPC error: {}", msg)
        })?;
        let clean = crate::core::strip_0x_prefix(hex_val);
        u64::from_str_radix(clean, 16).map_err(|e| format!("Failed to parse L1 fee: {}", e))
    }

    /// Dynamically queries eth_estimateGas for an EVM call, adding 20% safety buffer.
    pub async fn estimate_tx_gas(&self, to: &str, value: u128, data: &[u8]) -> Result<u64, String> {
        let clean_to = Self::validate_evm_addr_hex(to, true)?;
        let payload = json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "eth_estimateGas",
            "params": [{
                "from": &self.address,
                "to": format!("0x{}", clean_to),
                "value": format!("0x{:x}", value),
                "data": format!("0x{}", hex::encode(data))
            }]
        });
        match self.send_rpc(&payload).await {
            Ok(res) => {
                if let Some(err) = res.get("error").filter(|e| !e.is_null()) {
                    let msg = err.get("message").and_then(|m| m.as_str()).unwrap_or("simulation failed");
                    return Err(format!("EVM simulation reverted: {}", msg));
                }
                if let Some(hex_str) = res.get("result").and_then(|r| r.as_str()) {
                    let clean = crate::core::strip_0x_prefix(hex_str);
                    if let Ok(gas) = u64::from_str_radix(clean, 16) {
                        return Ok(gas.saturating_mul(120) / 100);
                    }
                }
                Err("Invalid gas estimation response format".to_string())
            }
            Err(e) => Err(e),
        }
    }

    /// Polls RPC until receipt is mined or timeout expires.
    pub async fn wait_for_receipt(&self, tx_hash: &str, timeout_secs: u64) -> Result<serde_json::Value, String> {
        let start = std::time::Instant::now();
        loop {
            if start.elapsed().as_secs() > timeout_secs {
                // Security [H-3] / P2-5: do not blindly clear tx_lock on receipt wait timeout — a broadcast
                // tx still pending in the mempool has claimed this nonce. Only clear if an RPC cleanly
                // confirms `result: null` (never clear on transient RPC errors!).
                let confirmed_unknown = matches!(
                    self.send_rpc_find_non_null(&json!({
                        "jsonrpc": "2.0",
                        "id": 12,
                        "method": "eth_getTransactionByHash",
                        "params": [tx_hash]
                    }))
                    .await,
                    Ok(None)
                );
                if confirmed_unknown {
                    let mut lock = self.tx_lock.lock().await;
                    *lock = None;
                }
                return Err(format!("Timed out waiting for receipt for tx {}", tx_hash));
            }

            let payload = json!({
                "jsonrpc": "2.0",
                "id": 11,
                "method": "eth_getTransactionReceipt",
                "params": [tx_hash]
            });

            if let Ok(res) = self.send_rpc(&payload).await {
                if let Some(receipt) = res.get("result") {
                    if !receipt.is_null() {
                        let is_ok = receipt.get("status").map(|s| s == "0x1" || s == "1" || s == 1).unwrap_or(false);
                        let is_rev = receipt.get("status").map(|s| s == "0x0" || s == "0" || s == 0).unwrap_or(false);
                        if is_ok {
                            return Ok(receipt.clone());
                        } else if is_rev {
                            let mut lock = self.tx_lock.lock().await;
                            *lock = None;
                            return Err(format!("Transaction {} reverted on-chain", tx_hash));
                        }
                    }
                }
            }

            tokio::time::sleep(Duration::from_millis(1500)).await;
        }
    }

    /// Sends JSON-RPC payload with automatic failover across public Base endpoints when using an official Base RPC.
    pub(crate) async fn send_rpc(&self, payload: &serde_json::Value) -> Result<serde_json::Value, String> {
        let fallbacks: &[&str] = if crate::config::networks::is_official_base_rpc_for_network(&self.rpc_url, self.chain_id == 84532) {
            if self.chain_id == 84532 {
                Self::SEPOLIA_FALLBACK_RPCS
            } else {
                Self::MAINNET_FALLBACK_RPCS
            }
        } else {
            &[]
        };
        self.send_rpc_with_fallbacks(payload, fallbacks).await
    }

    /// Queries across primary + official fallback endpoints until one returns a non-null `result`.
    /// Returns `Ok(Some(result))` on first non-null response, `Ok(None)` if at least one endpoint
    /// succeeded cleanly with `result: null` and none returned non-null, or `Err` if all failed.
    pub(crate) async fn send_rpc_find_non_null(
        &self,
        payload: &serde_json::Value,
    ) -> Result<Option<serde_json::Value>, String> {
        let mut endpoints = vec![self.rpc_url.as_str()];
        if crate::config::networks::is_official_base_rpc_for_network(
            &self.rpc_url,
            self.chain_id == 84532,
        ) {
            let fallbacks = if self.chain_id == 84532 {
                Self::SEPOLIA_FALLBACK_RPCS
            } else {
                Self::MAINNET_FALLBACK_RPCS
            };
            for fb in fallbacks {
                if *fb != self.rpc_url {
                    endpoints.push(*fb);
                }
            }
        }

        let mut any_clean_null = false;
        let mut last_err = String::new();
        for ep in endpoints {
            match self.http_client.post(ep).json(payload).send().await {
                Ok(resp) if resp.status().is_success() => match resp.json::<serde_json::Value>().await {
                    Ok(body) => {
                        if let Some(err) = body.get("error").filter(|e| !e.is_null()) {
                            last_err = format!("RPC error on {}: {}", ep, err);
                            continue;
                        }
                        if let Some(res) = body.get("result") {
                            if !res.is_null() {
                                return Ok(Some(res.clone()));
                            }
                            any_clean_null = true;
                        }
                    }
                    Err(e) => last_err = format!("JSON parse error on {}: {}", ep, e),
                },
                Ok(resp) => last_err = format!("HTTP error {} on {}", resp.status(), ep),
                Err(e) => last_err = format!("Connection error on {}: {}", ep, e),
            }
        }
        if any_clean_null {
            Ok(None)
        } else {
            Err(format!("All EVM RPC endpoints failed. Last error: {}", last_err))
        }
    }

    pub(crate) async fn send_rpc_with_fallbacks(
        &self,
        payload: &serde_json::Value,
        fallbacks: &[&str],
    ) -> Result<serde_json::Value, String> {
        let mut endpoints = vec![self.rpc_url.as_str()];
        for fb in fallbacks {
            if *fb != self.rpc_url {
                endpoints.push(*fb);
            }
        }

        let mut last_err = String::new();
        for ep in endpoints {
            match self.http_client.post(ep).json(payload).send().await {
                Ok(resp) => {
                    let status = resp.status();
                    if status.is_success() {
                        match resp.json::<serde_json::Value>().await {
                            Ok(body) => {
                                if let Some(err) = body.get("error").filter(|e| !e.is_null()) {
                                    let code = err.get("code").and_then(|c| c.as_i64()).unwrap_or(0);
                                    let msg = err.get("message").and_then(|m| m.as_str()).unwrap_or("").to_lowercase();
                                    let is_provider_err = matches!(code, -32005 | 429 | 15 | -32011 | -32001 | -32603 | -32601)
                                        || msg.contains("rate")
                                        || msg.contains("limit")
                                        || msg.contains("overloaded")
                                        || msg.contains("throttled")
                                        || msg.contains("timeout")
                                        || msg.contains("timed out")
                                        || msg.contains("too many")
                                        || msg.contains("temporarily")
                                        || msg.contains("block range")
                                        || msg.contains("busy")
                                        || msg.contains("not supported")
                                        || msg.contains("unsupported")
                                        || msg.contains("not available")
                                        || msg.contains("upgrade")
                                        || msg.contains("pruned")
                                        || msg.contains("header not found")
                                        || (msg.contains("block") && msg.contains("not found"));
                                    if is_provider_err {
                                        last_err = format!("RPC provider/limit error on {} (code {}): {}", ep, code, msg);
                                        continue;
                                    }
                                }
                                return Ok(body);
                            }
                            Err(e) => last_err = format!("JSON parse error on {}: {}", ep, e),
                        }
                    } else {
                        last_err = format!("HTTP error {} on {}", status, ep);
                    }
                }
                Err(e) => {
                    last_err = format!("Connection error on {}: {}", ep, e);
                }
            }
        }
        Err(format!("All EVM RPC endpoints failed. Last error: {}", last_err))
    }
}

