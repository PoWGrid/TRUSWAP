use super::pda::find_associated_token_address;
use super::tx::{
    build_and_sign_sol_transfer_with_priority, build_and_sign_spl_transfer_with_create_ata_priority,
    build_and_sign_spl_transfer_with_priority,
};
use super::types::{
    estimate_priority_fee_lamports, DEFAULT_SOLANA_TRANSFER_CU_LIMIT, TOKEN_PROGRAM_ID_B58,
};
use super::watcher::SolanaWatcher;

impl SolanaWatcher {
    /// Builds, signs and broadcasts a native SOL transfer transaction
    pub async fn transfer_sol(
        &self,
        keypair_bytes: &[u8; 64],
        recipient_b58: &str,
        mut lamports: u64,
    ) -> Result<String, String> {
        if lamports == 0 {
            return Err("Transfer amount must be greater than 0 lamports".to_string());
        }
        let rec_bytes = match crate::core::keys::base58_decode(recipient_b58) {
            Some(b) if b.len() == 32 => b,
            _ => return Err("Invalid Solana recipient address".to_string()),
        };
        if rec_bytes.iter().all(|&b| b == 0) {
            return Err("Recipient address cannot be the Solana default zero/system address".to_string());
        }
        if recipient_b58 == self.program_id
            || recipient_b58 == TOKEN_PROGRAM_ID_B58
            || recipient_b58 == super::types::ASSOCIATED_TOKEN_PROGRAM_ID_B58
        {
            return Err("Direct transfer to program address is not allowed".to_string());
        }
        if recipient_b58 == self.usdc_mint {
            return Err("Cannot transfer SOL directly to a token mint account".to_string());
        }

        let sender_pubkey: [u8; 32] = keypair_bytes[32..64]
            .try_into()
            .map_err(|_| "Invalid keypair public bytes".to_string())?;
        if rec_bytes.as_slice() == sender_pubkey {
            return Err("Self-transfer not allowed: recipient cannot match sender".to_string());
        }
        let sender_b58 = crate::core::keys::base58_encode(&sender_pubkey);

        let prio_fee = self.get_priority_fee_microlamports().await;
        let fee: u64 = 5_000 + estimate_priority_fee_lamports(DEFAULT_SOLANA_TRANSFER_CU_LIMIT, prio_fee);
        let current_balance = self.get_balance(&sender_b58).await?;

        if current_balance <= fee {
            return Err(format!(
                "Insufficient SOL balance to pay the network transaction fee ({:.6} SOL)",
                fee as f64 / 1e9
            ));
        }

        let max_spendable = current_balance - fee;
        if lamports > current_balance {
            return Err(format!(
                "Insufficient balance: have {:.6} SOL, requested {:.6} SOL",
                current_balance as f64 / 1e9,
                lamports as f64 / 1e9
            ));
        }

        if lamports >= max_spendable {
            lamports = max_spendable;
        } else if current_balance.saturating_sub(lamports.saturating_add(fee)) < 890_880 {
            return Err("Solana account cannot be left with dust below rent exemption (less than 0.00089 SOL). Either withdraw 100% of SOL (leaving 0) or keep at least 0.00089 SOL in the account.".to_string());
        }

        let tx_signature = self
            .send_tx_with_blockhash_retry(|blockhash| {
                build_and_sign_sol_transfer_with_priority(
                    keypair_bytes,
                    recipient_b58,
                    lamports,
                    blockhash,
                    DEFAULT_SOLANA_TRANSFER_CU_LIMIT,
                    prio_fee,
                )
            })
            .await?;
        self.invalidate_balance_cache(Some(&sender_b58)).await;
        Ok(tx_signature)
    }

    /// Builds, signs and broadcasts an SPL token transfer (e.g. USDC)
    pub async fn transfer_spl_token(
        &self,
        keypair_bytes: &[u8; 64],
        recipient_b58: &str,
        mint_b58: &str,
        amount_raw: u64,
    ) -> Result<String, String> {
        if amount_raw == 0 {
            return Err("Transfer amount must be greater than 0 atomic units".to_string());
        }
        let rec_bytes = match crate::core::keys::base58_decode(recipient_b58) {
            Some(b) if b.len() == 32 => b,
            _ => return Err("Invalid Solana recipient address".to_string()),
        };
        if rec_bytes.iter().all(|&b| b == 0) {
            return Err("Recipient address cannot be the Solana default zero/system address".to_string());
        }
        if recipient_b58 == self.program_id
            || recipient_b58 == TOKEN_PROGRAM_ID_B58
            || recipient_b58 == super::types::ASSOCIATED_TOKEN_PROGRAM_ID_B58
        {
            return Err("Direct transfer to program address is not allowed".to_string());
        }
        if recipient_b58 == mint_b58 {
            return Err("Cannot transfer tokens directly to the token mint address".to_string());
        }
        let mint_bytes = match crate::core::keys::base58_decode(mint_b58) {
            Some(b) if b.len() == 32 && !b.iter().all(|&x| x == 0) => b,
            _ => return Err("Invalid or zero Solana token mint address".to_string()),
        };
        let _ = mint_bytes;

        let sender_pubkey_bytes: [u8; 32] = keypair_bytes[32..64]
            .try_into()
            .map_err(|_| "Invalid keypair public bytes".to_string())?;
        if rec_bytes.as_slice() == sender_pubkey_bytes {
            return Err("Self-transfer not allowed: recipient cannot match sender".to_string());
        }
        let sender_wallet_b58 = crate::core::keys::base58_encode(&sender_pubkey_bytes);

        // 1. Derive sender's source Associated Token Account (ATA)
        let source_ata = find_associated_token_address(&sender_wallet_b58, mint_b58)?;

        // 2. Check if recipient is already a matching SPL token account or a System wallet
        let (recipient_owner, recipient_token_mint) =
            self.get_account_owner_and_token_mint(recipient_b58).await?;
        let (dest_ata, need_create_ata) = if let Some(ref owner) = recipient_owner {
            if owner == TOKEN_PROGRAM_ID_B58 {
                if recipient_token_mint.as_deref() != Some(mint_b58) {
                    return Err(format!(
                        "Recipient SPL token account {} has mismatched or uninitialized mint (expected {})",
                        recipient_b58, mint_b58
                    ));
                }
                (recipient_b58.to_string(), false)
            } else if owner == super::types::SYSTEM_PROGRAM_ID_B58 {
                let ata = find_associated_token_address(recipient_b58, mint_b58)?;
                let ata_owner = self.get_account_owner(&ata).await?;
                if let Some(ref ao) = ata_owner {
                    if ao != TOKEN_PROGRAM_ID_B58 && ao != super::types::SYSTEM_PROGRAM_ID_B58 {
                        return Err(format!(
                            "Recipient ATA {} is owned by unexpected program {}",
                            ata, ao
                        ));
                    }
                }
                (ata, ata_owner.as_deref() != Some(TOKEN_PROGRAM_ID_B58))
            } else {
                return Err(format!(
                    "Recipient address {} is owned by non-wallet program {} (expected System wallet or matching SPL token account)",
                    recipient_b58, owner
                ));
            }
        } else {
            let ata = find_associated_token_address(recipient_b58, mint_b58)?;
            let ata_owner = self.get_account_owner(&ata).await?;
            if let Some(ref ao) = ata_owner {
                if ao != TOKEN_PROGRAM_ID_B58 && ao != super::types::SYSTEM_PROGRAM_ID_B58 {
                    return Err(format!(
                        "Recipient ATA {} is owned by unexpected program {}",
                        ata, ao
                    ));
                }
            }
            (ata, ata_owner.as_deref() != Some(TOKEN_PROGRAM_ID_B58))
        };
        if source_ata == dest_ata {
            return Err("Self-transfer not allowed: source ATA matches destination ATA".to_string());
        }

        // 3. Pre-flight check: ensure sender has sufficient SOL to pay fee + priority fee and optional ATA creation rent
        let prio_fee = self.get_priority_fee_microlamports().await;
        let base_plus_prio =
            5_000 + estimate_priority_fee_lamports(DEFAULT_SOLANA_TRANSFER_CU_LIMIT, prio_fee);
        let required_sol = if need_create_ata {
            2_039_280 + base_plus_prio
        } else {
            base_plus_prio
        };
        let current_sol = self.get_balance(&sender_wallet_b58).await?;
        if current_sol < required_sol {
            return Err(format!(
                "Insufficient SOL balance in wallet to pay for transaction {} (have {:.6} SOL, need at least {:.6} SOL)",
                if need_create_ata { "fee and recipient ATA rent" } else { "fee" },
                current_sol as f64 / 1e9,
                required_sol as f64 / 1e9
            ));
        }
        let remaining_sol = current_sol.saturating_sub(required_sol);
        if remaining_sol > 0 && remaining_sol < 890_880 {
            return Err("Solana wallet cannot be left with dust below rent exemption (less than 0.00089 SOL). Please leave at least 0.00089 SOL in your wallet.".to_string());
        }

        // 4. Pre-flight check: ensure sender has sufficient SPL token balance (live RPC, no stale cache)
        let current_atomic = self.get_spl_token_balance_atomic_live(&sender_wallet_b58, mint_b58).await?;
        if current_atomic < amount_raw {
            return Err(format!(
                "Insufficient SPL token balance: have {:.6}, requested {:.6}",
                crate::core::units::atomic_to_usdc(current_atomic),
                crate::core::units::atomic_to_usdc(amount_raw)
            ));
        }

        let tx_signature = self
            .send_tx_with_blockhash_retry(|blockhash| {
                if need_create_ata {
                    build_and_sign_spl_transfer_with_create_ata_priority(
                        keypair_bytes,
                        &source_ata,
                        &dest_ata,
                        recipient_b58,
                        mint_b58,
                        amount_raw,
                        blockhash,
                        DEFAULT_SOLANA_TRANSFER_CU_LIMIT,
                        prio_fee,
                    )
                } else {
                    build_and_sign_spl_transfer_with_priority(
                        keypair_bytes,
                        &source_ata,
                        &dest_ata,
                        amount_raw,
                        blockhash,
                        DEFAULT_SOLANA_TRANSFER_CU_LIMIT,
                        prio_fee,
                    )
                }
            })
            .await?;
        self.invalidate_balance_cache(Some(&sender_wallet_b58)).await;
        self.invalidate_balance_cache(Some(recipient_b58)).await;
        Ok(tx_signature)
    }
}

