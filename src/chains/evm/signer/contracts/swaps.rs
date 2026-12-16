use sha3::{Digest, Keccak256};
use tracing::info;

use crate::chains::evm::signer::EvmSigner;

impl EvmSigner {
    /// Calls `BaseHTLC.createSwap(address beneficiary, address token, uint256 amount, bytes20 hash160Digest, uint256 timelock, bytes32 salt)`
    pub async fn create_swap(
        &self,
        beneficiary: &str,
        amount_usdc: f64,
        hash160: [u8; 20],
        timelock: u32,
    ) -> Result<(String, String), String> {
        let amount_atomic = crate::core::units::usdc_to_atomic(amount_usdc)
            .map_err(|e| format!("Invalid USDC amount: {}", e))?;
        if amount_atomic == 0 {
            return Err("Swap USDC amount must be greater than 0".to_string());
        }
        if !crate::core::keys::is_valid_swap_hash160(&hash160) {
            return Err("Base swap hash160 cannot be all zeroes or HASH160(0)".to_string());
        }

        let now_sec = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as u32;
        if timelock < now_sec + 960 {
            return Err(format!(
                "Timelock too close to present ({} < {} + 960s). Must be at least 16 minutes in the future to prevent sequencer drift reverts.",
                timelock, now_sec
            ));
        }

        let trimmed_ben = beneficiary.trim();
        let clean_ben = crate::core::strip_0x_prefix(trimmed_ben).to_lowercase();
        let ben_bytes = hex::decode(&clean_ben).map_err(|e| format!("Invalid beneficiary address: {}", e))?;
        if ben_bytes.len() != 20 {
            return Err("Beneficiary address must be exactly 20 bytes (40 hex characters)".to_string());
        }
        if ben_bytes.iter().all(|&b| b == 0) {
            return Err("Beneficiary address cannot be the zero address (0x0000...0000)".to_string());
        }
        let clean_sender = crate::core::strip_0x_prefix(&self.address).to_lowercase();
        if clean_ben == clean_sender {
            return Err("Self-lock not allowed: beneficiary cannot match sender".to_string());
        }
        let clean_htlc = crate::core::strip_0x_prefix(&self.htlc_contract).to_lowercase();
        if clean_ben == clean_htlc {
            return Err("Beneficiary cannot be the HTLC contract".to_string());
        }
        let clean_token = crate::core::strip_0x_prefix(&self.usdc_contract).to_lowercase();
        if clean_ben == clean_token {
            return Err("Beneficiary cannot be the token contract".to_string());
        }
        let sender_bytes = hex::decode(&clean_sender)
            .map_err(|e| format!("Invalid signer EVM address: {}", e))?;
        let token_bytes = hex::decode(&clean_token).map_err(|e| format!("Invalid token address: {}", e))?;
        if token_bytes.len() != 20 {
            return Err("Token address must be exactly 20 bytes (40 hex characters)".to_string());
        }

        // Security [C-3]: deterministic salt + pre-check prevents duplicate locks on retries/timeouts.
        let mut salt_input = Vec::with_capacity(140);
        salt_input.extend_from_slice(b"truswap_base_salt_v1:");
        salt_input.extend_from_slice(&sender_bytes);
        salt_input.extend_from_slice(&ben_bytes);
        salt_input.extend_from_slice(&token_bytes);
        salt_input.extend_from_slice(&amount_atomic.to_be_bytes());
        salt_input.extend_from_slice(&hash160);
        salt_input.extend_from_slice(&timelock.to_be_bytes());
        salt_input.extend_from_slice(&self.chain_id.to_be_bytes());
        let salt: [u8; 32] = Keccak256::digest(&salt_input).into();
        if salt.iter().all(|&b| b == 0) {
            return Err("Derived swap salt cannot be all zeroes".to_string());
        }

        let mut expected_preimage = Vec::with_capacity(180);
        expected_preimage.extend_from_slice(&sender_bytes);
        expected_preimage.extend_from_slice(&ben_bytes);
        expected_preimage.extend_from_slice(&token_bytes);
        expected_preimage.extend_from_slice(&[0u8; 24]);
        expected_preimage.extend_from_slice(&amount_atomic.to_be_bytes());
        expected_preimage.extend_from_slice(&hash160);
        expected_preimage.extend_from_slice(&[0u8; 24]);
        expected_preimage.extend_from_slice(&(timelock as u64).to_be_bytes());
        expected_preimage.extend_from_slice(&[0u8; 24]);
        expected_preimage.extend_from_slice(&self.chain_id.to_be_bytes());
        expected_preimage.extend_from_slice(&salt);
        let expected_swap_id = format!("0x{}", hex::encode(Keccak256::digest(&expected_preimage)));

        let normalized_ben = format!("0x{}", clean_ben);
        if let Ok(Some((claimed, refunded))) = self.query_swap_status(&expected_swap_id).await {
            if !claimed && !refunded {
                if let Ok(Some((on_ben, on_tok, on_amt, on_h160, _))) =
                    self.query_swap_claim_terms(&expected_swap_id).await
                {
                    if on_ben.eq_ignore_ascii_case(&normalized_ben)
                        && on_tok.eq_ignore_ascii_case(&self.usdc_contract)
                        && on_amt >= amount_atomic as u128
                        && on_h160 == hash160
                    {
                        info!(
                            "[EVM-SIGNER] Recovered existing active BaseHTLC swap {} without re-locking",
                            expected_swap_id
                        );
                        return Ok((expected_swap_id, String::new()));
                    }
                }
            }
            return Err("Deterministic BaseHTLC swapId already exists on-chain".to_string());
        }

        let (_, min_gas_wei) = self.estimate_create_swap_fee().await.unwrap_or((0.0002, 200_000_000_000_000));
        let current_eth_wei = self.get_eth_balance_wei(None).await?;
        if current_eth_wei < min_gas_wei {
            return Err(format!(
                "Insufficient ETH balance for Base createSwap gas fee: have {:.6} ETH, need at least {:.6} ETH",
                crate::core::units::wei_to_eth(current_eth_wei),
                crate::core::units::wei_to_eth(min_gas_wei)
            ));
        }

        let _spend_guard = self.usdc_spend_lock.lock().await;
        self.ensure_usdc_allowance(amount_atomic).await?;

        let mut data = Vec::with_capacity(4 + 32 * 6);
        data.extend_from_slice(&[0xef, 0xaf, 0xa2, 0x3f]);
        data.extend_from_slice(&[0u8; 12]);
        data.extend_from_slice(&ben_bytes);
        data.extend_from_slice(&[0u8; 12]);
        data.extend_from_slice(&token_bytes);

        data.extend_from_slice(&[0u8; 24]);
        data.extend_from_slice(&amount_atomic.to_be_bytes());

        data.extend_from_slice(&hash160);
        data.extend_from_slice(&[0u8; 12]);

        data.extend_from_slice(&[0u8; 28]);
        data.extend_from_slice(&timelock.to_be_bytes());

        data.extend_from_slice(&salt);

        info!("[EVM-SIGNER] Sending createSwap on BaseHTLC: {:.2} USDC to {}, timelock {}", amount_usdc, beneficiary, timelock);
        let tx_hash = self.execute_transaction_strict(
            &self.htlc_contract,
            0,
            &data,
            240_000,
        ).await?;

        info!("[EVM-SIGNER] createSwap tx broadcast: {}", tx_hash);
        let receipt = self.wait_for_receipt(&tx_hash, 45).await?;

        let swap_id = receipt
            .get("logs")
            .and_then(|l| l.as_array())
            .and_then(|arr| {
                for log in arr {
                    let from_htlc = log
                        .get("address")
                        .and_then(|a| a.as_str())
                        .map(|a| a.trim().eq_ignore_ascii_case(self.htlc_contract.trim()))
                        .unwrap_or(false);
                    if !from_htlc {
                        continue;
                    }
                    if let Some(topics) = log.get("topics").and_then(|t| t.as_array()) {
                        if topics.len() >= 2 {
                            if let Some(t0) = topics[0].as_str() {
                                if t0.eq_ignore_ascii_case(crate::chains::evm::TOPIC_SWAP_CREATED) {
                                    return topics[1].as_str().map(|s| s.to_string());
                                }
                            }
                        }
                    }
                }
                None
            })
            .unwrap_or(expected_swap_id);

        info!("[EVM-SIGNER] createSwap confirmed on-chain! SwapId: {}", swap_id);
        Ok((swap_id, tx_hash))
    }

    /// Calls `BaseHTLC.claim(bytes32 swapId, bytes secret)` enforcing `MIN_SIGNER_CLAIM_BUFFER_SECS`.
    pub async fn claim_swap(&self, swap_id_hex: &str, secret: &[u8; 32]) -> Result<String, String> {
        self.claim_swap_with_min_buffer(
            swap_id_hex,
            secret,
            crate::core::script::MIN_SIGNER_CLAIM_BUFFER_SECS,
        )
        .await
    }

    /// Calls `BaseHTLC.claim(bytes32 swapId, bytes secret)` enforcing `min_buffer_secs` before timelock.
    pub async fn claim_swap_with_min_buffer(
        &self,
        swap_id_hex: &str,
        secret: &[u8; 32],
        min_buffer_secs: u64,
    ) -> Result<String, String> {
        let clean_id = crate::core::strip_0x_prefix(swap_id_hex);
        let id_bytes = hex::decode(clean_id).map_err(|e| format!("Invalid swapId: {}", e))?;
        if id_bytes.len() != 32 {
            return Err("swapId must be exactly 32 bytes".to_string());
        }
        if id_bytes.iter().all(|&b| b == 0) {
            return Err("swapId cannot be all zeroes".to_string());
        }
        if secret == &[0u8; 32] {
            return Err("Claim secret cannot be all zeroes".to_string());
        }

        match self.query_swap_claim_preflight(clean_id).await {
            Ok(Some((claimed, refunded, timelock, onchain_h160))) => {
                if claimed {
                    return Err("Cannot claim swap: already claimed on BaseHTLC".to_string());
                }
                if refunded {
                    return Err("Cannot claim swap: already refunded on BaseHTLC".to_string());
                }
                let now_sec = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs();
                if now_sec.saturating_add(min_buffer_secs) >= timelock {
                    return Err(format!(
                        "Cannot claim swap: timelock has expired ({}s remaining/expired, need >= {}s safety buffer). Aborting claim to prevent secret preimage leakage.",
                        timelock.saturating_sub(now_sec),
                        min_buffer_secs
                    ));
                }
                if onchain_h160 == [0u8; 20] || crate::core::keys::hash160(secret) != onchain_h160 {
                    return Err("Cannot claim swap: secret preimage does not match on-chain hash160".to_string());
                }
            }
            Ok(None) => {
                return Err("Cannot claim swap: swap does not exist on BaseHTLC".to_string());
            }
            Err(e) => {
                return Err(format!("BaseHTLC pre-flight query failed: {}", e));
            }
        }

        let (_, min_gas_wei) = self.estimate_claim_swap_fee().await.unwrap_or((0.0002, 200_000_000_000_000));
        let current_eth_wei = self.get_eth_balance_wei(None).await?;
        if current_eth_wei < min_gas_wei {
            return Err(format!(
                "Insufficient ETH balance for Base claim gas fee: have {:.6} ETH, need at least {:.6} ETH",
                crate::core::units::wei_to_eth(current_eth_wei),
                crate::core::units::wei_to_eth(min_gas_wei)
            ));
        }

        let mut data = Vec::with_capacity(4 + 32 * 4);
        data.extend_from_slice(&[0xf0, 0x33, 0x10, 0x24]);
        data.extend_from_slice(&id_bytes);

        data.extend_from_slice(&[0u8; 31]);
        data.push(0x40);

        data.extend_from_slice(&[0u8; 31]);
        data.push(0x20);

        data.extend_from_slice(secret);

        info!("[EVM-SIGNER] Broadcasting autonomous claim for swap 0x{}...", &clean_id[..clean_id.len().min(8)]);
        // Security [H-3]: fail closed if eth_estimateGas errs so we never leak the secret preimage
        // in calldata of a reverting claim transaction.
        let tx_res = self.execute_transaction_strict(
            &self.htlc_contract,
            0,
            &data,
            300_000,
        ).await;
        zeroize::Zeroize::zeroize(&mut data);
        let tx_hash = tx_res?;

        info!("[EVM-SIGNER] Claim transaction submitted: {}", tx_hash);
        Ok(tx_hash)
    }

    /// Calls `BaseHTLC.refund(bytes32 swapId)` after timelock expiration.
    pub async fn refund_swap(&self, swap_id_hex: &str) -> Result<String, String> {
        let clean_id = crate::core::strip_0x_prefix(swap_id_hex);
        let id_bytes = hex::decode(clean_id).map_err(|e| format!("Invalid swapId: {}", e))?;
        if id_bytes.len() != 32 {
            return Err("swapId must be exactly 32 bytes".to_string());
        }
        if id_bytes.iter().all(|&b| b == 0) {
            return Err("swapId cannot be all zeroes".to_string());
        }

        match self.query_swap_status(clean_id).await {
            Ok(Some((claimed, refunded))) => {
                if claimed {
                    return Err("Cannot refund swap: already claimed on BaseHTLC".to_string());
                }
                if refunded {
                    return Err("Cannot refund swap: already refunded on BaseHTLC".to_string());
                }
            }
            Ok(None) => {
                return Err("Cannot refund swap: swap does not exist on BaseHTLC".to_string());
            }
            Err(e) => {
                return Err(format!("Cannot verify BaseHTLC swap status before refund: {}", e));
            }
        }

        let tl = self
            .query_swap_timelock(clean_id)
            .await
            .map_err(|e| format!("Cannot verify BaseHTLC timelock before refund: {}", e))?
            .ok_or_else(|| "Cannot refund swap: swap timelock unavailable on BaseHTLC".to_string())?;
        let now_sec = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
        if now_sec < tl {
            return Err(format!("Cannot refund swap: timelock has not expired yet ({}s remaining)", tl.saturating_sub(now_sec)));
        }

        let (_, min_gas_wei) = self.estimate_claim_swap_fee().await.unwrap_or((0.0002, 200_000_000_000_000));
        let current_eth_wei = self.get_eth_balance_wei(None).await?;
        if current_eth_wei < min_gas_wei {
            return Err(format!(
                "Insufficient ETH balance for Base refund gas fee: have {:.6} ETH, need at least {:.6} ETH",
                crate::core::units::wei_to_eth(current_eth_wei),
                crate::core::units::wei_to_eth(min_gas_wei)
            ));
        }

        let mut data = Vec::with_capacity(36);
        data.extend_from_slice(&[0x72, 0x49, 0xfb, 0xb6]);
        data.extend_from_slice(&id_bytes);

        info!("[EVM-SIGNER] Broadcasting autonomous refund for swap 0x{}...", &clean_id[..clean_id.len().min(8)]);
        let tx_hash = self.execute_transaction(
            &self.htlc_contract,
            0,
            &data,
            300_000,
        ).await?;

        info!("[EVM-SIGNER] Refund transaction submitted: {}", tx_hash);
        Ok(tx_hash)
    }
}

