pub mod buyer;
pub mod refund;
pub mod seller;

use crate::chains::solana::SolanaSwapOrder;
use crate::swap::context::SwapContext;

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub use buyer::SolanaBuyer;
pub use refund::SolanaRefund;
pub use seller::SolanaSeller;

pub struct SolanaPipeline {
    ctx: SwapContext,
    last_pending_check: AtomicU64,
}

impl SolanaPipeline {
    pub fn new(ctx: SwapContext) -> Self {
        Self {
            ctx,
            last_pending_check: AtomicU64::new(0),
        }
    }

    /// Dispatches when an order matching Solana counterparty is confirmed.
    #[allow(clippy::too_many_arguments)]
    pub async fn on_order_matched(
        &self,
        hash160: [u8; 20],
        direction: u8,
        secret: [u8; 32],
        timelock: u32,
        amount_tru: f64,
        amount_usdc: f64,
        target_beneficiary: String,
    ) {
        let h_short = &hex::encode(hash160)[..8];
        if direction == 1 && secret != [0u8; 32] {
            // Maker Seller: Lock TRU on TRU chain
            let now_sec = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs() as u32;
            let first_tl = crate::core::script::normalize_first_lock_timelock(timelock, now_sec);
            self.ctx.tui.log(format!("[Seller] Deal matched! Locking {:.4} TRU on TRU chain (0x{}...)...", amount_tru, h_short)).await;
            crate::swap::tru::lock::TruLock::lock_htlc(
                &self.ctx.vault,
                &self.ctx.block_scanner,
                &self.ctx.tru_client,
                &self.ctx.orderbook,
                &self.ctx.tui,
                &self.ctx.tru_lock_mutex,
                amount_tru,
                hash160,
                first_tl,
            ).await;
        } else if direction == 2 {
            if secret != [0u8; 32] {
                // Maker Buyer holds secret: LOCK USDC ON SOLANA FIRST!
                self.ctx.tui.log(format!("[Maker Buyer] Deal matched! Locking {:.2} USDC on SolanaHTLC first (Zero-Trust Initiator, 0x{}...)...", amount_usdc, h_short)).await;
                SolanaBuyer::lock_maker_buyer(&self.ctx, target_beneficiary, amount_usdc, hash160, timelock, secret).await;
            } else {
                // Taker Buyer: wait for Seller's TRU lock first!
                self.ctx.tui.log(format!("[Solana Swap] Matched with Solana counterparty (0x{}...). Starting 6-block guard.", h_short)).await;
                SolanaBuyer::wait_tru_safe_and_lock(&self.ctx, target_beneficiary, amount_usdc, hash160, timelock).await;
            }
        }
    }

    /// Handles on-chain Solana swap detection from Solana Watcher.
    pub async fn on_swap_detected(&self, order: &SolanaSwapOrder) {
        SolanaSeller::handle_swap_detected(&self.ctx, order).await;
    }

    /// Refunds expired Solana swap.
    pub async fn refund(&self, swap_id: [u8; 32]) -> Result<String, String> {
        SolanaRefund::refund(&self.ctx, swap_id).await
    }

    /// Periodic background tick for Solana swap records.
    pub async fn tick(&self) {
        let now_sec = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        // Autonomously check and sweep any PendingWithdrawal swaps on Solana every 10s
        if now_sec.saturating_sub(self.last_pending_check.load(Ordering::Relaxed)) >= 10 {
            self.last_pending_check.store(now_sec, Ordering::Relaxed);
            let pending_swaps: Vec<([u8; 32], u8)> = {
                let vault = self.ctx.vault.lock().await;
                vault.load_records().unwrap_or_default()
                    .into_iter()
                    .filter(|r| {
                        r.is_solana()
                            && (r.status == 4 || (r.status == 0 && r.step >= 3))
                            && r.swap_id != [0u8; 32]
                    })
                    .map(|r| (r.swap_id, r.direction))
                    .collect()
            };

            let watcher_opt = self.ctx.solana_watcher.read().await.clone();
            if let Some(watcher) = watcher_opt.as_ref() {
                for (sid, direction) in pending_swaps {
                    let pending_info = watcher.get_pending_withdrawal_info(sid).await.ok().flatten();
                    let Some((owner_bytes, is_claim_withdrawal)) = pending_info else {
                        continue;
                    };
                    // Enforce role parity: Seller (direction != 2) withdraws Claim freezes;
                    // Buyer (direction == 2) withdraws Refund freezes.
                    let role_matches = (is_claim_withdrawal && direction != 2)
                        || (!is_claim_withdrawal && direction == 2);
                    if !role_matches {
                        continue;
                    }
                    let owner_b58 = crate::core::keys::base58_encode(&owner_bytes);

                    let kp_and_acc = {
                        let mut v = self.ctx.vault.lock().await;
                        let matched_idx = v
                            .get_accounts()
                            .unwrap_or_default()
                            .into_iter()
                            .find(|a| a.solana_address == owner_b58)
                            .map(|a| a.index);
                        if let Some(target_idx) = matched_idx {
                            match v.get_account_solana_priv_key(target_idx) {
                                Ok(mut priv_raw) => {
                                    let priv_b = zeroize::Zeroizing::new(priv_raw);
                                    zeroize::Zeroize::zeroize(&mut priv_raw);
                                    let signing_key = ed25519_dalek::SigningKey::from_bytes(&priv_b);
                                    Some((zeroize::Zeroizing::new(signing_key.to_keypair_bytes()), target_idx))
                                }
                                Err(_) => None,
                            }
                        } else {
                            None
                        }
                    };

                    if let Some((kp_bytes, chosen_acc)) = kp_and_acc {
                        if let Ok(sig) = watcher.withdraw_pending_htlc_swap(&kp_bytes, sid).await {
                            let settled_status = if is_claim_withdrawal && direction != 2 { 1 } else { 2 };
                            self.ctx.tui.log(format!("[SolanaHTLC] Successfully withdrew pending USDC (0x{}...): sig {}", &hex::encode(sid)[..8], sig)).await;
                            let mut purged_hashes = Vec::new();
                            let mut v = self.ctx.vault.lock().await;
                            if let Ok(mut recs) = v.load_records() {
                                for r in &mut recs {
                                    if r.swap_id == sid {
                                        r.status = settled_status;
                                        r.step = 4;
                                        r.account_index = chosen_acc;
                                        if settled_status == 2 {
                                            zeroize::Zeroize::zeroize(&mut r.secret);
                                            purged_hashes.push(hex::encode(r.hash160));
                                        }
                                    }
                                }
                                let _ = v.save_records(&recs);
                            }
                            drop(v);
                            if settled_status == 2 {
                                let clean_sid = hex::encode(sid).to_lowercase();
                                self.ctx.orderbook.purge_secret(&clean_sid).await;
                                for h in purged_hashes {
                                    self.ctx.orderbook.purge_secret(&h).await;
                                }
                            }
                        }
                    }
                }
            }
        }

        let all_sol_addrs: std::collections::HashSet<String> = {
            let mut v = self.ctx.vault.lock().await;
            v.get_accounts()
                .unwrap_or_default()
                .into_iter()
                .map(|a| a.solana_address)
                .filter(|s| !s.is_empty())
                .collect()
        };

        let all_tru_pubkeys = crate::swap::tru::TruValidator::load_all_vault_tru_pubkeys(&self.ctx.vault).await;
        let scanner_opt = self.ctx.block_scanner.read().await.clone();
        let all_tru_swaps = if let Some(scanner) = scanner_opt.as_ref() {
            Some(scanner.get_all_swaps().await)
        } else {
            None
        };

        let mut maker_to_lock = Vec::new();
        let mut taker_to_watch = Vec::new();

        {
            let mut vault = self.ctx.vault.lock().await;
            if let Ok(mut records) = vault.load_records() {
                let mut modified = false;
                for r in &mut records {
                    if r.direction != 2 || r.status != 0 {
                        continue;
                    }
                    let hash_hex = hex::encode(r.hash160).to_lowercase();
                    let is_solana_swap = r.is_solana()
                        || (!r.is_base() && self.ctx.orderbook.get_order_by_hash(&hash_hex).await.map(|o| {
                            o.source_chain.to_lowercase().contains("solana")
                                || o.chain.as_deref().unwrap_or("").to_lowercase().contains("solana")
                                || o.counter_chain.as_deref().unwrap_or("").to_lowercase().contains("solana")
                        }).unwrap_or(false));

                    if !is_solana_swap {
                        continue;
                    }

                    if let Some(ref all) = all_tru_swaps {
                        if let Some(is_claimed) = crate::swap::tru::TruValidator::classify_buyer_spent_htlc(
                            all, &r.hash160, r.tru_atoms, &all_tru_pubkeys,
                        ) {
                            // Keep step == 3 Buyer USDC swaps active when Seller refunds TRU so refund sweeper recovers USDC.
                            if is_claimed || r.step < 3 {
                                r.status = if is_claimed { 1 } else { 2 };
                                r.step = 4;
                                modified = true;
                            }
                            continue;
                        }
                    }

                    // STRICT AGENT-NATIVE SAFETY: step == 1 is resting limit order in orderbook.
                    // DO NOT lock on-chain until matched by counterparty (step == 2).
                    if r.step == 2 {
                        let amount_usdc = crate::core::units::atomic_to_usdc(r.usdc_atomic);
                        let is_valid_counterparty_sol = |s: &str| {
                            !all_sol_addrs.contains(s)
                                && crate::core::keys::base58_decode(s)
                                    .map(|b| b.len() == 32 && !b.iter().all(|&x| x == 0))
                                    .unwrap_or(false)
                        };
                        let trimmed_ben = r.beneficiary.trim();
                        let sol_beneficiary = if !trimmed_ben.is_empty()
                            && !trimmed_ben.starts_with("0x")
                            && !trimmed_ben.starts_with("0X")
                            && !trimmed_ben.starts_with("chain:")
                            && is_valid_counterparty_sol(trimmed_ben)
                        {
                            r.beneficiary.clone()
                        } else if let Some(sol) = self.ctx.orderbook.get_taker_solana(&hash_hex).await.filter(|s| is_valid_counterparty_sol(s)) {
                            sol
                        } else {
                            self.ctx.orderbook.get_order_by_hash(&hash_hex).await
                                .and_then(|o| o.taker_solana_address)
                                .filter(|s| is_valid_counterparty_sol(s))
                                .unwrap_or_default()
                        };

                        if !sol_beneficiary.is_empty() && !all_sol_addrs.contains(&sol_beneficiary) {
                            if r.beneficiary != sol_beneficiary {
                                r.beneficiary = sol_beneficiary.clone();
                                modified = true;
                            }
                            if r.secret != [0u8; 32] && r.timelock > 0 {
                                maker_to_lock.push((sol_beneficiary, amount_usdc, r.hash160, r.timelock, r.secret));
                            } else if r.secret == [0u8; 32] {
                                taker_to_watch.push((sol_beneficiary, amount_usdc, r.hash160, r.timelock));
                            }
                        }
                    }
                }
                if modified {
                    let _ = vault.save_records(&records);
                }
            }
        }

        for (ben, amt, h160, tl, sec) in maker_to_lock {
            SolanaBuyer::lock_maker_buyer(&self.ctx, ben, amt, h160, tl, sec).await;
        }
        for (ben, amt, h160, tl) in taker_to_watch {
            SolanaBuyer::wait_tru_safe_and_lock(&self.ctx, ben, amt, h160, tl).await;
        }
    }
}

