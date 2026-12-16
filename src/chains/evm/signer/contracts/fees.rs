use serde_json::json;
use tracing::info;

use crate::chains::evm::signer::EvmSigner;

impl EvmSigner {
    async fn effective_preflight_gas_price_wei(&self) -> Result<u64, String> {
        if let Ok(Some((_, max_fee))) = self.get_eip1559_fees().await {
            return Ok(max_fee);
        }
        self.get_gas_price().await
    }

    /// Returns current dynamic network gas fee estimate for withdraw (ETH or USDC).
    pub async fn estimate_withdraw_fee(&self, asset: &str) -> Result<(f64, f64, u64, f64), String> {
        let gas_price_wei = self.effective_preflight_gas_price_wei().await?;
        let gas_limit = if asset.eq_ignore_ascii_case("ETH") {
            21_000u64
        } else {
            75_000u64
        };

        let l2_fee_wei = (gas_price_wei as u128) * (gas_limit as u128);
        let l2_fee_eth = crate::core::units::wei_to_eth(l2_fee_wei);

        let l1_fee_wei = self.get_l1_fee_estimate(gas_limit).await.unwrap_or(6_000_000_000u64);
        let l1_fee_eth = crate::core::units::wei_to_eth(l1_fee_wei as u128);

        let total_fee_eth = l2_fee_eth + l1_fee_eth;
        let gas_price_gwei = (gas_price_wei as f64) / 1e9;

        Ok((total_fee_eth, gas_price_gwei, gas_limit, l1_fee_eth))
    }

    /// Returns dynamic network gas fee estimate for BaseHTLC.createSwap (Maker Buy TRU).
    pub async fn estimate_create_swap_fee(&self) -> Result<(f64, u128), String> {
        let gas_price_wei = self.effective_preflight_gas_price_wei().await? as u128;
        let gas_limit = 240_000u128;

        let l2_fee_wei = gas_price_wei * gas_limit;
        let l1_fee_wei = self.get_l1_fee_estimate(240_000).await.unwrap_or(10_000_000_000u64) as u128;

        let total_wei = (l2_fee_wei + l1_fee_wei) * 125 / 100;
        let total_eth = crate::core::units::wei_to_eth(total_wei);

        Ok((total_eth, total_wei))
    }

    /// Returns dynamic network gas fee estimate for BaseHTLC.claim.
    pub async fn estimate_claim_swap_fee(&self) -> Result<(f64, u128), String> {
        let gas_price_wei = self.effective_preflight_gas_price_wei().await? as u128;
        let gas_limit = 250_000u128;

        let l2_fee_wei = gas_price_wei * gas_limit;
        let l1_fee_wei = self.get_l1_fee_estimate(250_000).await.unwrap_or(10_000_000_000u64) as u128;

        let total_wei = (l2_fee_wei + l1_fee_wei) * 125 / 100;
        let total_eth = crate::core::units::wei_to_eth(total_wei);

        Ok((total_eth, total_wei))
    }

    /// Checks USDC allowance of BaseHTLC contract and calls approve() if insufficient.
    pub async fn ensure_usdc_allowance(&self, required_atomic: u64) -> Result<Option<String>, String> {
        let clean_owner = crate::core::strip_0x_prefix(&self.address).to_lowercase();
        let clean_spender = crate::core::strip_0x_prefix(&self.htlc_contract).to_lowercase();
        let call_data = format!("0xdd62ed3e{:0>64}{:0>64}", clean_owner, clean_spender);

        let payload = json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "eth_call",
            "params": [{
                "to": self.usdc_contract,
                "data": call_data
            }, "latest"]
        });
        let res = self.send_rpc(&payload).await?;
        if let Some(err) = res.get("error").filter(|e| !e.is_null()) {
            return Err(format!("USDC allowance eth_call RPC error: {}", err));
        }
        let hex_val = res
            .get("result")
            .and_then(|r| r.as_str())
            .ok_or_else(|| format!("Missing result in USDC allowance eth_call response: {:?}", res))?;
        let clean = crate::core::strip_0x_prefix(hex_val);
        if !clean.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!("Malformed hex allowance from RPC: '{}'", hex_val));
        }
        let trimmed = clean.trim_start_matches('0');
        let current_allowance = if trimmed.len() > 32 {
            u128::MAX
        } else if trimmed.is_empty() {
            0
        } else {
            u128::from_str_radix(trimmed, 16)
                .map_err(|_| format!("Malformed hex allowance from RPC: '{}'", hex_val))?
        };

        if current_allowance < required_atomic as u128 {
            info!(
                "[EVM-SIGNER] Allowance ({} atomic) < required ({} atomic). Approving exact swap amount...",
                current_allowance, required_atomic
            );
            let tx_hash = self.approve_usdc(&self.htlc_contract, required_atomic as u128).await?;
            info!("[EVM-SIGNER] USDC Approve broadcast: {}", tx_hash);
            self.wait_for_receipt(&tx_hash, 45).await?;
            return Ok(Some(tx_hash));
        }

        Ok(None)
    }

    /// Encodes `IERC20.approve(address spender, uint256 amount)` calldata.
    pub(crate) fn encode_erc20_approve_calldata(spender: &str, amount: u128) -> Result<Vec<u8>, String> {
        let mut amount_bytes = [0u8; 32];
        amount_bytes[16..32].copy_from_slice(&amount.to_be_bytes());
        let clean_spender = crate::core::strip_0x_prefix(spender).to_lowercase();
        let spender_bytes = hex::decode(&clean_spender).map_err(|e| e.to_string())?;
        if spender_bytes.len() != 20 {
            return Err("Spender address must be exactly 20 bytes".to_string());
        }
        if spender_bytes.iter().all(|&b| b == 0) {
            return Err("Spender address cannot be the zero address (0x0000...0000)".to_string());
        }
        let mut data = Vec::with_capacity(68);
        data.extend_from_slice(&[0x09, 0x5e, 0xa7, 0xb3]);
        data.extend_from_slice(&[0u8; 12]);
        data.extend_from_slice(&spender_bytes);
        data.extend_from_slice(&amount_bytes);
        Ok(data)
    }

    /// Calls `IERC20.approve(address spender, uint256 amount)`
    pub async fn approve_usdc(&self, spender: &str, amount: u128) -> Result<String, String> {
        let data = Self::encode_erc20_approve_calldata(spender, amount)?;
        let gas_price = self.effective_preflight_gas_price_wei().await.unwrap_or(100_000_000) as u128;
        let l1_fee = self.get_l1_fee_estimate(65_000).await.unwrap_or(5_000_000_000) as u128;
        let min_eth_wei = gas_price.saturating_mul(65_000).saturating_add(l1_fee);
        let current_eth_wei = self.get_eth_balance_wei(None).await?;
        if current_eth_wei < min_eth_wei {
            return Err(format!(
                "Insufficient ETH balance for USDC approve gas fee: have {:.6} ETH, need at least {:.6} ETH",
                crate::core::units::wei_to_eth(current_eth_wei),
                crate::core::units::wei_to_eth(min_eth_wei)
            ));
        }
        self.execute_transaction(&self.usdc_contract, 0, &data, 65_000).await
    }
}

