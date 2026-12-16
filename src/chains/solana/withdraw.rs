use serde_json::json;
use tracing::info;

use super::htlc::build_and_sign_withdraw_pending_with_priority;
use super::pda::find_program_address;
use super::types::{estimate_priority_fee_lamports, DEFAULT_SOLANA_HTLC_CU_LIMIT};
use super::watcher::SolanaWatcher;

fn expected_pending_withdrawal_owner(data: &[u8]) -> &[u8] {
    if data[198..230] != [0u8; 32] {
        &data[66..98]
    } else {
        &data[34..66]
    }
}

impl SolanaWatcher {
    /// Withdraws USDC held in PendingWithdrawal status on Solana
    pub async fn withdraw_pending_htlc_swap(
        &self,
        keypair_bytes: &[u8; 64],
        swap_id: [u8; 32],
    ) -> Result<String, String> {
        if swap_id == [0u8; 32] {
            return Err("Swap ID cannot be all zeroes".to_string());
        }
        let prio_fee = self.get_priority_fee_microlamports().await;
        let fee_needed = 5_000 + estimate_priority_fee_lamports(DEFAULT_SOLANA_HTLC_CU_LIMIT, prio_fee);
        self.verify_keypair_funds(keypair_bytes, fee_needed, 0).await?;
        let (swap_pda_b58, _bump) =
            find_program_address(&[b"htlc_swap", &swap_id], &self.program_id)?;
        let res = self
            .send_rpc(
                "getAccountInfo",
                json!([
                    swap_pda_b58,
                    { "encoding": "base64", "commitment": self.commitment() }
                ]),
            )
            .await?;
        let val_opt = res.get("value");
        if val_opt.is_none_or(|v| v.is_null()) {
            return Err("Swap PDA account not found (already settled or closed)".to_string());
        }
        let data_b64 = val_opt
            .and_then(|v| v.get("data"))
            .and_then(|d| d.as_array())
            .and_then(|a| a.first())
            .and_then(|s| s.as_str())
            .ok_or_else(|| "Failed to fetch swap PDA data for withdraw pending".to_string())?;
        use base64::Engine;
        let data = base64::engine::general_purpose::STANDARD
            .decode(data_b64)
            .map_err(|e| format!("Base64 decode failed: {}", e))?;
        if data.len() < 231 {
            return Err("Swap PDA data too short (corrupted or uninitialized)".to_string());
        }
        if data[0] != 1 {
            return Err("Swap PDA account is not initialized".to_string());
        }
        // SwapStatus: 1=Active, 2=Claimed, 3=Refunded, 4=PendingWithdrawal
        if data[1] != 4 {
            return Err(format!("Swap is not in PendingWithdrawal status (current status: {})", data[1]));
        }
        let token_mint_b58 = crate::core::keys::base58_encode(&data[98..130]);
        if token_mint_b58 != self.usdc_mint {
            return Err("Swap mint does not match expected USDC mint".to_string());
        }
        let amount_atomic = u64::from_le_bytes(data[162..170].try_into().unwrap_or([0; 8]));
        if amount_atomic == 0 {
            return Err("Swap pending withdrawal balance is zero".to_string());
        }
        if keypair_bytes[32..64] != *expected_pending_withdrawal_owner(&data) {
            return Err("Caller keypair does not match authorized pending withdrawal owner".to_string());
        }

        let mut sender_pubkey = [0u8; 32];
        sender_pubkey.copy_from_slice(&data[34..66]);
        let caller_pubkey: [u8; 32] = keypair_bytes[32..64].try_into().unwrap_or([0u8; 32]);
        let caller_b58 = crate::core::keys::base58_encode(&caller_pubkey);
        self.verify_htlc_caller_sol_preflight(
            keypair_bytes,
            fee_needed,
            caller_pubkey != sender_pubkey,
        )
        .await?;

        let tx_signature = self
            .send_tx_with_blockhash_retry(|blockhash| {
                build_and_sign_withdraw_pending_with_priority(
                    keypair_bytes,
                    &self.usdc_mint,
                    &self.program_id,
                    &swap_id,
                    &sender_pubkey,
                    blockhash,
                    DEFAULT_SOLANA_HTLC_CU_LIMIT,
                    prio_fee,
                )
            })
            .await?;
        self.confirm_transaction(&tx_signature, 60).await?;
        self.invalidate_balance_cache(Some(&caller_b58)).await;
        info!(
            "[{}] Withdrew pending Solana HTLC swap (swap_id: 0x{}, sig: {})",
            self.chain_id.display_name(),
            &hex::encode(swap_id)[..8],
            tx_signature
        );
        Ok(tx_signature)
    }

    /// Returns `(owner_pubkey, is_claim_withdrawal)` if a swap PDA is in `PendingWithdrawal` (`data[1] == 4`).
    pub async fn get_pending_withdrawal_info(
        &self,
        swap_id: [u8; 32],
    ) -> Result<Option<([u8; 32], bool)>, String> {
        if swap_id == [0u8; 32] {
            return Ok(None);
        }
        let (swap_pda_b58, _bump) =
            find_program_address(&[b"htlc_swap", &swap_id], &self.program_id)?;
        let res = self
            .send_rpc(
                "getAccountInfo",
                json!([
                    swap_pda_b58,
                    { "encoding": "base64", "commitment": self.commitment() }
                ]),
            )
            .await?;
        let val_opt = res.get("value");
        if val_opt.is_none_or(|v| v.is_null()) {
            return Ok(None);
        }
        let data_b64 = val_opt
            .and_then(|v| v.get("data"))
            .and_then(|d| d.as_array())
            .and_then(|a| a.first())
            .and_then(|s| s.as_str())
            .ok_or_else(|| "Failed to fetch swap PDA data".to_string())?;
        use base64::Engine;
        let data = base64::engine::general_purpose::STANDARD
            .decode(data_b64)
            .map_err(|e| format!("Base64 decode failed: {}", e))?;
        if data.len() >= 231 && data[0] == 1 && data[1] == 4 {
            let owner: [u8; 32] = expected_pending_withdrawal_owner(&data)
                .try_into()
                .map_err(|_| "Invalid pending withdrawal owner length".to_string())?;
            let is_claim = data[198..230] != [0u8; 32];
            Ok(Some((owner, is_claim)))
        } else {
            Ok(None)
        }
    }

    /// Checks whether a swap PDA is currently in PendingWithdrawal status (status == 4)
    pub async fn is_swap_pending_withdrawal(&self, swap_id: [u8; 32]) -> Result<bool, String> {
        Ok(self.get_pending_withdrawal_info(swap_id).await?.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::expected_pending_withdrawal_owner;

    #[test]
    fn test_expected_pending_withdrawal_owner_claim_vs_refund() {
        let mut data = [0u8; 231];
        let sender = [0x11u8; 32];
        let receiver = [0x22u8; 32];
        data[34..66].copy_from_slice(&sender);
        data[66..98].copy_from_slice(&receiver);

        // Refund freeze (secret all zeroes) -> sender owns pending withdrawal
        assert_eq!(expected_pending_withdrawal_owner(&data), &sender);

        // Claim freeze (secret revealed) -> receiver owns pending withdrawal
        data[198..230].copy_from_slice(&[0x99u8; 32]);
        assert_eq!(expected_pending_withdrawal_owner(&data), &receiver);
    }

    #[tokio::test]
    async fn test_get_pending_withdrawal_info_decodes_status4_owner_and_direction() {
        use base64::Engine;
        use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let mut pda_data = vec![0u8; 231];
        let sender = [0x11u8; 32];
        let receiver = [0x22u8; 32];
        pda_data[0] = 1; // initialized
        pda_data[1] = 4; // PendingWithdrawal
        pda_data[34..66].copy_from_slice(&sender);
        pda_data[66..98].copy_from_slice(&receiver);

        let is_claim_mode = Arc::new(AtomicBool::new(false));
        let claim_srv = is_claim_mode.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = vec![0u8; 4096];
                let _ = sock.read(&mut buf).await;
                let mut data = pda_data.clone();
                if claim_srv.load(Ordering::SeqCst) {
                    data[198..230].copy_from_slice(&[0x77u8; 32]);
                }
                let b64 = base64::engine::general_purpose::STANDARD.encode(&data);
                let resp_body = format!(
                    r#"{{"jsonrpc":"2.0","id":1,"result":{{"context":{{"slot":1}},"value":{{"data":["{}","base64"]}}}}}}"#,
                    b64
                );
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
        let mut watcher = crate::chains::solana::SolanaWatcher::new(
            crate::chains::ChainId::SolanaMainnet,
            mock_url.clone(),
            "Ei25k7xHyc21E5XffxvHpiJHNdwaiXF4TEpnVZv6EjKt".to_string(),
            "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v".to_string(),
            tx,
        );
        watcher.endpoints = vec![mock_url];

        let info_refund = watcher
            .get_pending_withdrawal_info([0x55u8; 32])
            .await
            .expect("RPC ok")
            .expect("Status=4 must be detected");
        assert_eq!(info_refund, (sender, false));

        is_claim_mode.store(true, Ordering::SeqCst);
        let info_claim = watcher
            .get_pending_withdrawal_info([0x55u8; 32])
            .await
            .expect("RPC ok")
            .expect("Status=4 must be detected");
        assert_eq!(info_claim, (receiver, true));
        assert!(watcher.is_swap_pending_withdrawal([0x55u8; 32]).await.unwrap());
    }
}

