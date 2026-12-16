use serde_json::json;
use tracing::info;

use crate::chains::evm::signer::EvmSigner;

impl EvmSigner {
    /// Queries pending pull-over-push fallback withdrawal balance on BaseHTLC contract.
    pub async fn get_pending_withdrawal(&self, addr: Option<&str>) -> Result<u128, String> {
        let target = addr.unwrap_or(&self.address);
        let clean_target = Self::validate_evm_addr_hex(target, true)?;
        let call_data = format!("0xf3f43703{:0>64}", clean_target);

        let payload = json!({
            "jsonrpc": "2.0",
            "id": 9,
            "method": "eth_call",
            "params": [{
                "to": self.htlc_contract,
                "data": call_data
            }, "latest"]
        });
        let res = self.send_rpc(&payload).await?;
        let clean = crate::chains::evm::signer::rpc::extract_clean_hex(&res, "eth_call BaseHTLC.pendingWithdrawals")?.trim();
        if clean.is_empty() {
            return Err("eth_call BaseHTLC.pendingWithdrawals returned empty hex result".to_string());
        }
        u128::from_str_radix(clean, 16).map_err(|e| format!("Failed to parse pending withdrawal: {}", e))
    }

    /// Calls `BaseHTLC.withdrawPending()` to autonomously pull any fallback USDC balance to local vault.
    pub async fn withdraw_pending(&self) -> Result<String, String> {
        let pending = self.get_pending_withdrawal(None).await?;
        if pending == 0 {
            return Err("No pending withdrawal balance available on BaseHTLC".to_string());
        }

        let (est_gas_eth, _, _, _) = self.estimate_withdraw_fee("USDC").await.unwrap_or((0.0001, 1.0, 75_000, 0.0));
        let min_gas_wei = crate::core::units::eth_to_wei(est_gas_eth).unwrap_or(120_000u128.saturating_mul(1_000_000_000));
        let current_eth_wei = self.get_eth_balance_wei(None).await?;
        if current_eth_wei < min_gas_wei {
            return Err(format!(
                "Insufficient ETH balance for Base withdrawPending gas fee: have {:.6} ETH, need at least {:.6} ETH",
                crate::core::units::wei_to_eth(current_eth_wei),
                crate::core::units::wei_to_eth(min_gas_wei)
            ));
        }

        let data = [0x7e, 0xdb, 0xce, 0xb1];
        info!("[EVM-SIGNER] Calling BaseHTLC.withdrawPending()...");
        self.execute_transaction(
            &self.htlc_contract,
            0,
            &data,
            120_000,
        ).await
    }

    fn validate_withdrawal_recipient(
        &self,
        to: &str,
        htlc_err: &str,
        usdc_err: &str,
    ) -> Result<(String, Vec<u8>), String> {
        let clean_to = Self::validate_evm_addr_hex(to, true)?;
        let to_bytes = hex::decode(&clean_to).map_err(|e| format!("Invalid recipient address hex: {}", e))?;
        let clean_own = self.address.trim().strip_prefix("0x").unwrap_or(self.address.trim());
        if clean_to.eq_ignore_ascii_case(clean_own) {
            return Err("Self-transfer not allowed: recipient cannot match local vault address".to_string());
        }
        let clean_htlc = self.htlc_contract.trim().strip_prefix("0x").unwrap_or(self.htlc_contract.trim());
        if clean_to.eq_ignore_ascii_case(clean_htlc) {
            return Err(htlc_err.to_string());
        }
        let clean_usdc = self.usdc_contract.trim().strip_prefix("0x").unwrap_or(self.usdc_contract.trim());
        if clean_to.eq_ignore_ascii_case(clean_usdc) {
            return Err(usdc_err.to_string());
        }
        Ok((clean_to, to_bytes))
    }

    /// Withdraws native ETH from local vault to user's external destination address.
    pub async fn withdraw_eth(&self, to: &str, amount_eth: f64) -> Result<String, String> {
        let wei = crate::core::units::eth_to_wei(amount_eth)?;
        if wei == 0 {
            return Err("Withdrawal ETH amount must be greater than 0".to_string());
        }
        let (clean_to, _) = self.validate_withdrawal_recipient(
            to,
            "Cannot withdraw to BaseHTLC contract: use createSwap to lock funds",
            "Cannot withdraw ETH to USDC contract: funds will be trapped permanently",
        )?;

        let (est_fee_eth, _, _, _) = self.estimate_withdraw_fee("ETH").await.unwrap_or((0.00005, 1.0, 21_000, 0.0));
        let est_fee_wei = crate::core::units::eth_to_wei(est_fee_eth).unwrap_or(50_000_000_000_000);
        let current_wei = self.get_eth_balance_wei(None).await?;
        if current_wei < wei.saturating_add(est_fee_wei) {
            return Err(format!(
                "Insufficient ETH balance to cover withdrawal and gas fee: have {:.6} ETH, need {:.6} ETH ({:.6} ETH + {:.6} ETH estimated gas)",
                crate::core::units::wei_to_eth(current_wei),
                crate::core::units::wei_to_eth(wei.saturating_add(est_fee_wei)),
                amount_eth,
                est_fee_eth
            ));
        }

        self.execute_transaction(
            &format!("0x{}", clean_to),
            wei,
            &[],
            21_000,
        ).await
    }

    /// Withdraws ERC-20 USDC from local vault to user's external destination address.
    pub async fn withdraw_usdc(&self, to: &str, amount_usdc: f64) -> Result<String, String> {
        let atomic = crate::core::units::usdc_to_atomic(amount_usdc)? as u128;
        if atomic == 0 {
            return Err("Withdrawal USDC amount must be greater than 0".to_string());
        }
        let (_, to_bytes) = self.validate_withdrawal_recipient(
            to,
            "Cannot withdraw USDC directly to BaseHTLC: direct token transfers are trapped permanently",
            "Cannot transfer USDC directly to USDC token contract: tokens will be trapped permanently",
        )?;

        let current_atomic = self.get_usdc_balance_atomic(None).await?;
        if current_atomic < atomic as u64 {
            return Err(format!(
                "Insufficient USDC balance: have {:.2} USDC, requested {:.2} USDC",
                crate::core::units::atomic_to_usdc(current_atomic),
                amount_usdc
            ));
        }

        let (est_gas_eth, _, _, _) = self.estimate_withdraw_fee("USDC").await.unwrap_or((0.0001, 1.0, 75_000, 0.0));
        let min_gas_wei = crate::core::units::eth_to_wei(est_gas_eth).unwrap_or(75_000u128.saturating_mul(1_000_000_000));
        let current_eth_wei = self.get_eth_balance_wei(None).await?;
        if current_eth_wei < min_gas_wei {
            return Err(format!(
                "Insufficient ETH balance to pay for Base USDC transfer gas fee: have {:.6} ETH, need at least {:.6} ETH",
                crate::core::units::wei_to_eth(current_eth_wei),
                crate::core::units::wei_to_eth(min_gas_wei)
            ));
        }

        let mut data = Vec::with_capacity(68);
        data.extend_from_slice(&[0xa9, 0x05, 0x9c, 0xbb]);
        data.extend_from_slice(&[0u8; 12]);
        data.extend_from_slice(&to_bytes);
        data.extend_from_slice(&[0u8; 16]);
        data.extend_from_slice(&atomic.to_be_bytes());

        self.execute_transaction(
            &self.usdc_contract,
            0,
            &data,
            75_000,
        ).await
    }
}

