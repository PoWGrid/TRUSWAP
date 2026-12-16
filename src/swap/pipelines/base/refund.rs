use crate::swap::context::SwapContext;

pub struct BaseRefund;

impl BaseRefund {
    /// Attempts to refund an expired Base USDC HTLC lock back to the local vault.
    pub async fn refund(ctx: &SwapContext, swap_id_hex: &str) -> Result<String, String> {
        let clean_id = crate::api::handlers::htlc_lock_common::normalize_hex_hash(swap_id_hex);
        if clean_id.len() != 64 || clean_id.chars().all(|c| c == '0') {
            return Err("Invalid or zero Base swap ID for refund".to_string());
        }
        let mut target_acc_idx = {
            let v = ctx.vault.lock().await;
            let recs = v.load_records().unwrap_or_default();
            recs.iter()
                .find(|r| {
                    hex::encode(r.swap_id).to_lowercase() == clean_id
                        || hex::encode(r.hash160).to_lowercase() == clean_id
                })
                .map(|r| r.account_index)
                .unwrap_or_else(|| v.get_active_account_index())
        };

        let mut matched_vault_sender = false;
        let signer_active = ctx.get_evm_signer_for_account(target_acc_idx).await?;
        let onchain_sender = signer_active
            .query_swap_sender(swap_id_hex)
            .await
            .map_err(|e| format!("Failed to verify BaseHTLC swap sender before refund: {}", e))?
            .ok_or_else(|| "BaseHTLC swap not found on-chain; refusing refund".to_string())?;
        {
            let mut v = ctx.vault.lock().await;
            if let Ok(accounts) = v.get_accounts() {
                for a in accounts {
                    if a.base_address.eq_ignore_ascii_case(&onchain_sender) {
                        target_acc_idx = a.index;
                        matched_vault_sender = true;
                        break;
                    }
                }
            }
        }
        if !matched_vault_sender {
            return Err(format!(
                "BaseHTLC swap sender {} does not belong to local vault; refusing foreign refund",
                onchain_sender
            ));
        }

        let mut signer = ctx.get_evm_signer_for_account(target_acc_idx).await?;
        let wei = signer.get_eth_balance_wei(None).await.unwrap_or(0);
        if wei < 50_000_000_000_000 {
            // Release vault mutex BEFORE calling get_evm_signer_for_account (prevents non-reentrant self-deadlock).
            let alt_indices: Vec<u32> = {
                let mut v = ctx.vault.lock().await;
                v.get_accounts()
                    .map(|accs| {
                        accs.into_iter()
                            .filter(|a| a.index != target_acc_idx)
                            .map(|a| a.index)
                            .collect()
                    })
                    .unwrap_or_default()
            };
            for idx in alt_indices {
                if let Ok(alt_s) = ctx.get_evm_signer_for_account(idx).await {
                    if alt_s.get_eth_balance_wei(None).await.unwrap_or(0) >= 50_000_000_000_000 {
                        signer = alt_s;
                        break;
                    }
                }
            }
        }

        let tx_hash = signer.refund_swap(swap_id_hex).await?;
        signer.wait_for_receipt(&tx_hash, 60).await?;

        let mut purged_keys: Vec<String> = Vec::new();
        {
            let mut v = ctx.vault.lock().await;
            if let Ok(mut recs) = v.load_records() {
                let mut modified = false;
                for r in recs.iter_mut() {
                    if hex::encode(r.swap_id).to_lowercase() == clean_id
                        || hex::encode(r.hash160).to_lowercase() == clean_id
                    {
                        r.status = 2; // Expired / Refunded
                        r.step = 4;
                        zeroize::Zeroize::zeroize(&mut r.secret);
                        purged_keys.push(hex::encode(r.hash160));
                        purged_keys.push(hex::encode(r.swap_id));
                        modified = true;
                    }
                }
                if modified {
                    let _ = v.save_records(&recs);
                }
            }
        }
        ctx.orderbook.purge_secret(&clean_id).await;
        for k in purged_keys {
            ctx.orderbook.purge_secret(&k).await;
        }

        ctx.tui.log(format!("Autonomous Base USDC Refund complete! TX: {}", tx_hash)).await;
        Ok(tx_hash)
    }
}

#[cfg(test)]
mod tests {
    use super::BaseRefund;
    use crate::chains::evm::EvmSigner;
    use crate::swap::context::SwapContext;
    use crate::swap::Orderbook;
    use crate::tru_p2p::TruP2PNode;
    use crate::tui::TuiManager;
    use crate::wallet::keystore::EncryptedVault;
    use crate::wallet::vault::TruLiteClient;
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::sync::Mutex;

    #[tokio::test]
    async fn test_base_refund_low_eth_multi_account_does_not_self_deadlock_vault() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let mut buf = vec![0u8; 4096];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let body = if req.contains("eth_getBalance") {
                    r#"{"jsonrpc":"2.0","id":1,"result":"0x0"}"#.to_string()
                } else {
                    r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32000,"message":"execution reverted"}}"#.to_string()
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });

        let tmp_dir = std::env::temp_dir().join(format!("truswap_refund_dl_{}", rand::random::<u64>()));
        let mut vault_inst = EncryptedVault::open(&tmp_dir).unwrap();
        vault_inst.get_or_create_wallet().unwrap();
        let _acc1 = vault_inst.create_account(Some("AltGas".to_string())).unwrap();
        let bpk0 = vault_inst.get_base_priv_key().unwrap();
        let vault = Arc::new(Mutex::new(vault_inst));
        let p2p = Arc::new(TruP2PNode::new(vec![]));
        let tru_client = Arc::new(TruLiteClient::new(p2p, vault.clone()));
        let ctx = SwapContext::new(
            vault,
            tru_client,
            Arc::new(Orderbook::new()),
            Arc::new(TuiManager::new(String::new(), String::new(), String::new(), "test".into())),
        );
        let signer = Arc::new(
            EvmSigner::new(
                bpk0,
                84532,
                format!("http://{}", addr),
                "0xdEfC528f26aD607ed65CcF24149CA72FA074b6a4".to_string(),
                "0x036CbD53842c5426634e7929541eC2318f3dCF7e".to_string(),
            )
            .unwrap(),
        );
        ctx.set_evm_signer(signer).await;

        let swap_id = format!("0x{}", "ab".repeat(32));
        let res = tokio::time::timeout(
            std::time::Duration::from_secs(3),
            BaseRefund::refund(&ctx, &swap_id),
        )
        .await;
        let _ = std::fs::remove_dir_all(&tmp_dir);
        assert!(
            res.is_ok(),
            "BaseRefund::refund must NEVER deadlock on ctx.vault when falling back across multiple accounts"
        );
    }
}
