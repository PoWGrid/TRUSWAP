pub mod buyer;
pub mod refund;
pub mod seller;

use crate::chains::evm::BaseSwapOrder;
use crate::swap::context::SwapContext;

pub use buyer::BaseBuyer;
pub use refund::BaseRefund;
pub use seller::BaseSeller;

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub struct BasePipeline {
    ctx: SwapContext,
    last_pending_check: AtomicU64,
}

impl BasePipeline {
    pub fn new(ctx: SwapContext) -> Self {
        Self {
            ctx,
            last_pending_check: AtomicU64::new(0),
        }
    }

    /// Dispatches when an order matching Base counterparty is confirmed.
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
                // Maker Buyer holds secret: LOCK USDC ON BASE FIRST!
                self.ctx.tui.log(format!("[Maker Buyer] Deal matched! Locking {:.2} USDC on BaseHTLC first (Zero-Trust Initiator, 0x{}...)...", amount_usdc, h_short)).await;
                BaseBuyer::lock_maker_buyer(&self.ctx, target_beneficiary, amount_usdc, hash160, timelock, secret).await;
            } else {
                // Taker Buyer: wait for Seller's TRU lock first!
                self.ctx.tui.log(format!("[Buyer Safety Guard] Deal matched! Awaiting Seller TRU lock before locking {:.2} USDC on Base (0x{}...)...", amount_usdc, h_short)).await;
                BaseBuyer::wait_tru_safe_and_lock(&self.ctx, target_beneficiary, amount_usdc, hash160, timelock).await;
            }
        }
    }

    /// Handles on-chain Base swap detection from EVM Watcher.
    pub async fn on_swap_detected(&self, order: &BaseSwapOrder) {
        BaseSeller::handle_swap_detected(&self.ctx, order).await;
    }

    /// Handles revealed preimage on Base Sepolia.
    pub async fn on_preimage_revealed(&self, swap_id_hex: &str, preimage: &[u8]) {
        BaseSeller::handle_preimage_revealed(&self.ctx, swap_id_hex, preimage).await;
    }

    /// Refunds expired Base swap.
    pub async fn refund(&self, swap_id_hex: &str) -> Result<String, String> {
        BaseRefund::refund(&self.ctx, swap_id_hex).await
    }

    /// Periodic background tick for Base swap records.
    pub async fn tick(&self) {
        let now_sec = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        // Autonomously claim any pending pull-over-push USDC balance from BaseHTLC every 10s
        if now_sec.saturating_sub(self.last_pending_check.load(Ordering::Relaxed)) >= 10 {
            self.last_pending_check.store(now_sec, Ordering::Relaxed);
            let accounts = {
                let mut vault = self.ctx.vault.lock().await;
                vault.get_accounts().unwrap_or_default()
            };
            for acc in accounts {
                if let Ok(signer) = self.ctx.get_evm_signer_for_account(acc.index).await {
                    if let Ok(pending) = signer.get_pending_withdrawal(None).await {
                        if pending > 0 {
                            let eth_wei = signer.get_eth_balance_wei(None).await.unwrap_or(0);
                            let min_gas_wei = 50_000_000_000_000u128; // 0.00005 ETH
                            let usdc_amt = crate::core::units::atomic_to_usdc(pending as u64);
                            if eth_wei < min_gas_wei {
                                self.ctx.tui.log(format!("[BaseHTLC] Pending pull withdrawal of {:.4} USDC (acc #{}) deferred: ETH balance ({:.6}) below gas fee", usdc_amt, acc.index, crate::core::units::wei_to_eth(eth_wei))).await;
                                continue;
                            }
                            self.ctx.tui.log(format!("[BaseHTLC] Found pending pull withdrawal of {:.4} USDC (acc #{}). Autonomously executing withdrawPending()...", usdc_amt, acc.index)).await;
                            match signer.withdraw_pending().await {
                                Ok(tx) => {
                                    self.ctx.tui.log(format!("[BaseHTLC] Successfully swept {:.4} USDC (acc #{}): tx {}", usdc_amt, acc.index, tx)).await;
                                }
                                Err(e) => {
                                    self.ctx.tui.log(format!("[BaseHTLC] Autonomous withdrawPending() failed (acc #{}): {}", acc.index, e)).await;
                                }
                            }
                        }
                    }
                }
            }
        }

        let all_base_addrs: std::collections::HashSet<String> = {
            let mut v = self.ctx.vault.lock().await;
            v.get_accounts()
                .unwrap_or_default()
                .into_iter()
                .map(|a| a.base_address.to_lowercase())
                .filter(|s| !s.is_empty())
                .collect()
        };

        let all_tru_pubkeys = crate::swap::tru::TruValidator::load_all_vault_tru_pubkeys(&self.ctx.vault).await;
        let all_tru_swaps = if let Some(scanner) = self.ctx.block_scanner.read().await.as_ref() {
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
                    if is_solana_swap {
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

                    let is_hex_evm = |s: &str| {
                        let t = s.trim();
                        t.starts_with("0x") || t.starts_with("0X")
                    };
                    let norm_evm = |s: &str| format!("0x{}", crate::core::strip_0x_prefix(s).to_lowercase());
                    let is_own = all_base_addrs.contains(&r.beneficiary.trim().to_lowercase());
                    if r.beneficiary.trim().is_empty() || is_own || !is_hex_evm(&r.beneficiary) {
                        if let Some(tb) = self.ctx.orderbook.get_taker_base(&hash_hex).await {
                            let tb_norm = norm_evm(&tb);
                            if !tb.trim().is_empty() && !all_base_addrs.contains(&tb_norm) && is_hex_evm(&tb) {
                                r.beneficiary = tb_norm;
                                modified = true;
                            }
                        } else if let Some(order) = self.ctx.orderbook.get_order_by_hash(&hash_hex).await {
                            if let Some(tb) = order.taker_base_address {
                                let tb_norm = norm_evm(&tb);
                                if !tb.trim().is_empty() && !all_base_addrs.contains(&tb_norm) && is_hex_evm(&tb) {
                                    r.beneficiary = tb_norm;
                                    modified = true;
                                }
                            }
                        }
                    }

                    let is_valid_ben = !r.beneficiary.trim().is_empty() && !all_base_addrs.contains(&norm_evm(&r.beneficiary)) && is_hex_evm(&r.beneficiary);
                    if r.secret != [0u8; 32] && r.timelock > 0 {
                        // Maker Buyer: step == 2 with original secret + timelock means matched, ready to lock on Base.
                        if r.step == 2 && is_valid_ben {
                            maker_to_lock.push((
                                r.beneficiary.clone(),
                                crate::core::units::atomic_to_usdc(r.usdc_atomic),
                                r.hash160,
                                r.timelock,
                                r.secret,
                            ));
                        }
                    } else if r.secret == [0u8; 32] {
                        // Taker Buyer: step == 2 means matched, wait for TRU safe before Base lock
                        if r.step == 2 && is_valid_ben {
                            taker_to_watch.push((
                                r.beneficiary.clone(),
                                crate::core::units::atomic_to_usdc(r.usdc_atomic),
                                r.hash160,
                                r.timelock,
                            ));
                        }
                    }
                }
                if modified {
                    let _ = vault.save_records(&records);
                }
            }
        }

        for (ben, amt, h160, tl, sec) in maker_to_lock {
            BaseBuyer::lock_maker_buyer(&self.ctx, ben, amt, h160, tl, sec).await;
        }
        for (ben, amt, h160, tl) in taker_to_watch {
            BaseBuyer::wait_tru_safe_and_lock(&self.ctx, ben, amt, h160, tl).await;
        }
    }
}
