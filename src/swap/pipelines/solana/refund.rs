use crate::swap::context::SwapContext;

pub struct SolanaRefund;

impl SolanaRefund {
    /// Attempts to refund an expired Solana USDC HTLC lock back to the local vault.
    pub async fn refund(ctx: &SwapContext, swap_id: [u8; 32]) -> Result<String, String> {
        if swap_id == [0u8; 32] {
            return Err("Cannot refund swap with all-zero swap ID".to_string());
        }
        let watcher = ctx.solana_watcher.read().await.clone()
            .ok_or_else(|| "Solana watcher not ready".to_string())?;

        let clean_sid = hex::encode(swap_id).to_lowercase();
        let onchain_sender = watcher.get_swap_sender(swap_id).await?;
        let onchain_sender_b58 = crate::core::keys::base58_encode(&onchain_sender);

        let (target_acc_idx, _priv_bytes, keypair_bytes) = {
            let mut v = ctx.vault.lock().await;
            let accounts = v.get_accounts().map_err(|e| format!("Failed to read vault accounts: {}", e))?;
            let acc = accounts
                .into_iter()
                .find(|a| a.solana_address == onchain_sender_b58)
                .ok_or_else(|| format!("Local vault does not own private key for on-chain sender {}", onchain_sender_b58))?;

            let mut priv_raw = v.get_account_solana_priv_key(acc.index).map_err(|e| format!("Vault key error: {}", e))?;
            let priv_bytes = zeroize::Zeroizing::new(priv_raw);
            zeroize::Zeroize::zeroize(&mut priv_raw);
            let signing_key = ed25519_dalek::SigningKey::from_bytes(&priv_bytes);
            let keypair_bytes = zeroize::Zeroizing::new(signing_key.to_keypair_bytes());
            (acc.index, priv_bytes, keypair_bytes)
        };

        let tx_sig = watcher.refund_htlc_swap(&keypair_bytes, swap_id).await?;
        watcher.confirm_transaction(&tx_sig, 60).await?;
        let is_pending = matches!(
            watcher.get_pending_withdrawal_info(swap_id).await.ok().flatten(),
            Some((_, false))
        );

        let mut purged_hashes: Vec<String> = Vec::new();
        {
            let mut v = ctx.vault.lock().await;
            if let Ok(mut recs) = v.load_records() {
                let mut modified = false;
                for r in recs.iter_mut() {
                    if r.swap_id == swap_id || hex::encode(r.swap_id).to_lowercase() == clean_sid {
                        r.status = if is_pending { 4 } else { 2 }; // PendingWithdrawal (frozen) vs Refunded
                        r.step = 4;
                        r.account_index = target_acc_idx;
                        if !is_pending {
                            zeroize::Zeroize::zeroize(&mut r.secret);
                            purged_hashes.push(hex::encode(r.hash160));
                        }
                        modified = true;
                    }
                }
                if modified {
                    let _ = v.save_records(&recs);
                }
            }
        }
        if is_pending {
            ctx.tui.log(format!("Solana USDC Refund (0x{}...): Sender ATA frozen! Moved to PendingWithdrawal. Sig: {}", &clean_sid[..8], tx_sig)).await;
        } else {
            ctx.orderbook.purge_secret(&clean_sid).await;
            for h in purged_hashes {
                ctx.orderbook.purge_secret(&h).await;
            }
            ctx.tui.log(format!("Autonomous Solana USDC Refund complete! Sig: {}", tx_sig)).await;
        }
        Ok(tx_sig)
    }
}
