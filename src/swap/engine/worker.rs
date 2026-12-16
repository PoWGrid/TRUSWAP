use std::sync::Arc;
use tracing::info;

use crate::swap::tru::{TruClaim, TruValidator};
use super::types::SwapEngine;

pub(crate) fn is_verified_own_unspent_tru_htlc(
    s: &crate::tru_p2p::scanner::DiscoveredTruSwap,
    hash160: &[u8; 20],
    own_refund_pubkey: &[u8; 33],
    min_atoms: u64,
) -> bool {
    if s.block_height == 0 || s.is_spent || s.spent_by_txid.is_some() || s.amount_atoms < min_atoms {
        return false;
    }
    let Ok(raw) = hex::decode(s.raw_script.trim()) else {
        return false;
    };
    crate::core::script::inspect_canonical_htlc_script(&raw)
        .map(|p| &p.hash160 == hash160 && &p.refund_pubkey == own_refund_pubkey)
        .unwrap_or(false)
}

impl SwapEngine {
    pub async fn start_background_safety_loop(self: Arc<Self>) {
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(tokio::time::Duration::from_millis(2000));
            let mut recovery_cooldowns = std::collections::HashMap::<String, u64>::new();
            let orphan_cooldowns = std::sync::Arc::new(tokio::sync::Mutex::new(
                std::collections::HashMap::<String, u64>::new(),
            ));
            let orphan_sweep_running = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let last_external_scan_sec = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
            let mut tick_count: u64 = 0;
            loop {
                interval.tick().await;
                tick_count = tick_count.wrapping_add(1);

                // Auto-heal any prematurely cancelled records that have confirmed on-chain TRU locks
                // without holding vault mutex across scanner/await calls or touching private keys.
                let heal_candidates: Vec<([u8; 20], [u8; 33], u64)> = {
                    let mut vault_lock = self.ctx.vault.lock().await;
                    vault_lock
                        .load_records()
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|r| r.direction == 1 && (r.status == 2 || r.status == 3) && r.step == 3)
                        .filter_map(|r| {
                            vault_lock
                                .get_account_tru_pubkey(r.account_index)
                                .ok()
                                .map(|pk| (r.hash160, pk, r.tru_atoms))
                        })
                        .collect()
                };
                if !heal_candidates.is_empty() {
                    if let Some(scanner) = self.ctx.block_scanner.read().await.clone() {
                        let swaps = scanner.get_all_swaps().await;
                        let to_heal: Vec<[u8; 20]> = heal_candidates
                            .into_iter()
                            .filter(|(h160, own_pk, tru_atoms)| {
                                swaps.iter().any(|s| is_verified_own_unspent_tru_htlc(s, h160, own_pk, *tru_atoms))
                            })
                            .map(|(h160, _, _)| h160)
                            .collect();
                        if !to_heal.is_empty() {
                            let mut vault_lock = self.ctx.vault.lock().await;
                            if let Ok(mut records) = vault_lock.load_records() {
                                let mut modified = false;
                                for r in &mut records {
                                    if r.direction == 1
                                        && (r.status == 2 || r.status == 3)
                                        && r.step == 3
                                        && to_heal.contains(&r.hash160)
                                    {
                                        r.status = 0;
                                        modified = true;
                                        let hash_hex = hex::encode(r.hash160);
                                        info!("[ENGINE] Auto-healed swap 0x{} back to status 0, step 3 (verified active lock)", &hash_hex[..8]);
                                    }
                                }
                                if modified {
                                    let _ = vault_lock.save_records(&records);
                                }
                            }
                        }
                    }
                }

                // 1. Process Base pipeline ticker
                self.base_pipeline.tick().await;

                // 2. Process Solana pipeline ticker
                self.solana_pipeline.tick().await;

                // 3. Autonomous Expired Swap Refund Sweeper
                self.sweep_expired_refunds().await;

                // 3b. Deep Base lock/preimage recovery + orphaned HTLC auto-refunds across all 3 chains
                if tick_count == 1 || tick_count.is_multiple_of(5) {
                    self.recover_missed_base_locks(&mut recovery_cooldowns).await;
                }
                if tick_count == 1 || tick_count.is_multiple_of(5) {
                    let now_sec = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs();
                    let last_ext = last_external_scan_sec.load(std::sync::atomic::Ordering::Relaxed);
                    let scan_external = last_ext == 0 || now_sec.saturating_sub(last_ext) >= 60;
                    if !orphan_sweep_running.swap(true, std::sync::atomic::Ordering::AcqRel) {
                        if scan_external {
                            last_external_scan_sec.store(now_sec, std::sync::atomic::Ordering::Relaxed);
                        }
                        let eng = self.clone();
                        let flag = orphan_sweep_running.clone();
                        let cd_arc = orphan_cooldowns.clone();
                        tokio::spawn(async move {
                            struct ResetAtomicGuard(std::sync::Arc<std::sync::atomic::AtomicBool>);
                            impl Drop for ResetAtomicGuard {
                                fn drop(&mut self) {
                                    self.0.store(false, std::sync::atomic::Ordering::Release);
                                }
                            }
                            let _reset_guard = ResetAtomicGuard(flag);
                            let mut cd = cd_arc.lock().await;
                            eng.sweep_orphan_htlcs(&mut cd, scan_external).await;
                        });
                    }
                }

                // 4. Autonomous Buyer Claim (direction 2, step >= 3, secret revealed or safe TRU)
                type PendingBuyerClaim = ([u8; 20], [u8; 32], [u8; 32], u64);
                let pending_buyer_claims: Vec<PendingBuyerClaim> = {
                    let vault = self.ctx.vault.lock().await;
                    vault.load_records().unwrap_or_default()
                        .into_iter()
                        .filter(|r| r.direction == 2 && r.status == 0 && r.step >= 3 && r.step < 4)
                        .map(|r| (r.hash160, r.secret, r.swap_id, r.tru_atoms))
                        .collect()
                };

                for (hash160, mut secret_bytes, swap_id_bytes, record_tru_atoms) in pending_buyer_claims {
                    let hash_hex = hex::encode(hash160);
                    let scanner_opt = self.ctx.block_scanner.read().await.clone();
                    let mut secret_is_public = self.ctx.orderbook.get_secret(&hash_hex).await.is_some();
                    if !secret_is_public && swap_id_bytes != [0u8; 32] {
                        let sid_hex = hex::encode(swap_id_bytes);
                        if self.ctx.orderbook.is_base_swap_claimed(&sid_hex).await {
                            secret_is_public = true;
                        }
                    }

                    let secret_opt = if secret_bytes != [0u8; 32] {
                        if secret_is_public && self.ctx.orderbook.get_secret(&hash_hex).await.is_none() {
                            let sec_hex = zeroize::Zeroizing::new(hex::encode(secret_bytes));
                            self.ctx.orderbook.register_secret(&hash_hex, &sec_hex).await;
                        }
                        Some(zeroize::Zeroizing::new(secret_bytes))
                    } else {
                        let mut s = None;
                        if let Some(ref scanner) = scanner_opt {
                            if let Some(s_hex) = scanner.get_swap_secret(&hash_hex).await {
                                if let Ok(raw) = hex::decode(&s_hex) {
                                    let bytes = zeroize::Zeroizing::new(raw);
                                    if bytes.len() == 32 {
                                        let mut arr = [0u8; 32];
                                        arr.copy_from_slice(&bytes);
                                        s = Some(zeroize::Zeroizing::new(arr));
                                        secret_is_public = true;
                                    }
                                }
                            }
                        }
                        if s.is_none() {
                            if let Some(s_hex) = self.ctx.orderbook.get_secret(&hash_hex).await {
                                if let Ok(raw) = hex::decode(&s_hex) {
                                    let bytes = zeroize::Zeroizing::new(raw);
                                    if bytes.len() == 32 {
                                        let mut arr = [0u8; 32];
                                        arr.copy_from_slice(&bytes);
                                        s = Some(zeroize::Zeroizing::new(arr));
                                        secret_is_public = true;
                                    }
                                }
                            }
                        }
                        s
                    };

                    if let Some(secret) = secret_opt {
                        let expected_atoms = if record_tru_atoms > 0 {
                            record_tru_atoms
                        } else if let Some(order) = self.ctx.orderbook.get_order_by_hash(&hash_hex).await {
                            crate::core::units::tru_to_atoms(order.amount_tru).unwrap_or(0)
                        } else {
                            0
                        };

                        // P0-2 defense: compute confirmation safety strictly against our own validated
                        // Buyer TRU HTLC with `amount_atoms >= expected_atoms` (never a 1-atom decoy!).
                        // When the secret is already public on the counter-chain, accept `>= 1` conf
                        // and `min_tl = 0` so Buyer can urgently sweep TRU before Seller's refund.
                        let (is_safe, best_confs) = TruValidator::validated_seller_swap_safety(
                            &self.ctx.vault,
                            &self.ctx.block_scanner,
                            hash160,
                            expected_atoms,
                        )
                        .await;
                        let min_confs = if secret_is_public { 1 } else { 6 };
                        let ready_to_claim = if secret_is_public {
                            best_confs >= 1
                        } else {
                            is_safe
                        };

                        if ready_to_claim {
                            let min_tl = if secret_is_public {
                                0
                            } else {
                                crate::swap::tru::claim::safe_claim_min_timelock(&self.ctx.orderbook, &hash_hex).await
                            };
                            if TruValidator::validate_seller_lock_with_min_confs(
                                &self.ctx.vault,
                                &self.ctx.block_scanner,
                                hash160,
                                expected_atoms,
                                min_tl,
                                min_confs,
                            )
                            .await
                            .is_ok()
                            {
                                let acquired = {
                                    let mut guards = self.active_sweep_guards.lock().await;
                                    guards.insert(hash_hex.clone())
                                };
                                if acquired {
                                    struct SweepGuard {
                                        guards: Arc<tokio::sync::Mutex<std::collections::HashSet<String>>>,
                                        key: String,
                                    }
                                    impl Drop for SweepGuard {
                                        fn drop(&mut self) {
                                            let g = self.guards.clone();
                                            let k = self.key.clone();
                                            tokio::spawn(async move {
                                                g.lock().await.remove(&k);
                                            });
                                        }
                                    }
                                    let _sweep_guard = SweepGuard {
                                        guards: self.active_sweep_guards.clone(),
                                        key: hash_hex.clone(),
                                    };
                                    let _ = TruClaim::sweep_claim(
                                        &self.ctx.vault,
                                        &self.ctx.block_scanner,
                                        &self.ctx.tru_client,
                                        &self.ctx.orderbook,
                                        &self.ctx.tui,
                                        &hash_hex,
                                        &secret[..],
                                    ).await;
                                }
                            }
                        }
                    }
                    zeroize::Zeroize::zeroize(&mut secret_bytes);
                }

                // 4. Autonomous Seller Claim:
                // - Maker Seller (`secret != [0; 32]`) MUST be at `step == 3` (TRU HTLC locked on-chain) before claiming USDC.
                // - Responder Seller (`secret == [0; 32]`) may recover at `step == 2` or `step == 3` once secret is revealed on TRU chain.
                struct PendingSellerClaim {
                    hash160: [u8; 20],
                    swap_id: [u8; 32],
                    secret: [u8; 32],
                    expected_usdc_atomic: u64,
                    is_solana: bool,
                    is_base: bool,
                    account_index: u32,
                }
                let pending_seller_claims: Vec<PendingSellerClaim> = {
                    let vault = self.ctx.vault.lock().await;
                    vault.load_records().unwrap_or_default()
                        .into_iter()
                        .filter(|r| {
                            r.direction == 1
                                && r.status == 0
                                && (r.step == 3 || (r.step == 2 && r.secret == [0u8; 32]))
                        })
                        .map(|r| PendingSellerClaim {
                            hash160: r.hash160,
                            swap_id: r.swap_id,
                            secret: r.secret,
                            expected_usdc_atomic: r.usdc_atomic,
                            is_solana: r.is_solana(),
                            is_base: r.is_base(),
                            account_index: r.account_index,
                        })
                        .collect()
                };

                for claim in pending_seller_claims {
                    let PendingSellerClaim {
                        hash160,
                        swap_id: swap_id_bytes,
                        secret: mut secret_bytes,
                        expected_usdc_atomic,
                        mut is_solana,
                        is_base,
                        account_index,
                    } = claim;
                    let hash_hex = hex::encode(hash160).to_lowercase();

                    if !is_solana && !is_base {
                        if let Some(order) = self.ctx.orderbook.get_order_by_hash(&hash_hex).await {
                            let chain = order.chain.as_deref().unwrap_or("").to_lowercase();
                            let c_chain = order.counter_chain.as_deref().unwrap_or("").to_lowercase();
                            let s_chain = order.source_chain.to_lowercase();
                            if chain.contains("solana") || c_chain.contains("solana") || s_chain.contains("solana") {
                                is_solana = true;
                            }
                        }
                    }

                    let secret_opt = if secret_bytes != [0u8; 32] {
                        Some(zeroize::Zeroizing::new(secret_bytes))
                    } else {
                        let mut s = None;
                        let scanner_opt = self.ctx.block_scanner.read().await.clone();
                        if let Some(scanner) = scanner_opt.as_ref() {
                            if let Some(s_hex) = scanner.get_swap_secret(&hash_hex).await {
                                if let Ok(bytes) = hex::decode(&s_hex) {
                                    if bytes.len() == 32 {
                                        let mut arr = [0u8; 32];
                                        arr.copy_from_slice(&bytes);
                                        s = Some(zeroize::Zeroizing::new(arr));
                                    }
                                }
                            }
                        }
                        if s.is_none() {
                            if let Some(s_hex) = self.ctx.orderbook.get_secret(&hash_hex).await {
                                if let Ok(bytes) = hex::decode(&s_hex) {
                                    if bytes.len() == 32 {
                                        let mut arr = [0u8; 32];
                                        arr.copy_from_slice(&bytes);
                                        s = Some(zeroize::Zeroizing::new(arr));
                                    }
                                }
                            }
                        }
                        s
                    };

                    if let Some(secret) = secret_opt {
                        let derived_h160 = crate::core::keys::hash160(&*secret);
                        if derived_h160 != hash160 {
                            zeroize::Zeroize::zeroize(&mut secret_bytes);
                            continue;
                        }

                        let placeholder_id = crate::core::keys::sha256(&*secret);
                        let has_real_swap_id = swap_id_bytes != [0u8; 32] && swap_id_bytes != placeholder_id;

                        let Some(swap_id_str) = crate::swap::pipelines::resolve_and_verify_seller_swap_id(
                            &self.ctx,
                            account_index,
                            is_solana,
                            &hash160,
                            swap_id_bytes,
                            has_real_swap_id,
                            expected_usdc_atomic,
                        ).await else {
                            zeroize::Zeroize::zeroize(&mut secret_bytes);
                            continue;
                        };

                        self.ctx
                            .orderbook
                            .record_confirmed_base_swap_id(&hash_hex, &swap_id_str)
                            .await;

                        if !has_real_swap_id {
                            if let Ok(b) = hex::decode(crate::core::strip_0x_prefix(&swap_id_str)) {
                                if b.len() == 32 {
                                    let mut v = self.ctx.vault.lock().await;
                                    if let Ok(mut recs) = v.load_records() {
                                        for r in &mut recs {
                                            if r.hash160 == hash160 {
                                                r.swap_id.copy_from_slice(&b);
                                            }
                                        }
                                        let _ = v.save_records(&recs);
                                    }
                                }
                            }
                        }

                        // Security [C-1]: check claim status strictly by the verified counter-chain
                        // swap_id, never by raw hash160 (prevents fake-swap claim poisoning).
                        if self.ctx.orderbook.is_base_swap_claimed(&swap_id_str).await {
                            let mut v = self.ctx.vault.lock().await;
                            if let Ok(mut recs) = v.load_records() {
                                for r in &mut recs {
                                    if r.hash160 == hash160 {
                                        r.step = 4;
                                        r.status = 1;
                                        if r.secret == [0u8; 32] {
                                            r.secret = *secret;
                                        }
                                    }
                                }
                                let _ = v.save_records(&recs);
                            }
                            self.ctx.orderbook.purge_secret(&hash_hex).await;
                            zeroize::Zeroize::zeroize(&mut secret_bytes);
                            continue;
                        }

                        if is_solana {
                            let mut sol_id = [0u8; 32];
                            if let Ok(b) = hex::decode(crate::core::strip_0x_prefix(&swap_id_str)) {
                                if b.len() == 32 {
                                    sol_id.copy_from_slice(&b);
                                    crate::swap::pipelines::solana::SolanaSeller::claim_usdc_on_solana(
                                        &self.ctx,
                                        hash160,
                                        sol_id,
                                        *secret,
                                    ).await;
                                }
                            }
                        } else {
                            crate::swap::pipelines::base::BaseSeller::claim_usdc_on_base(
                                &self.ctx,
                                hash160,
                                swap_id_str,
                                *secret,
                            ).await;
                        }
                    }
                    zeroize::Zeroize::zeroize(&mut secret_bytes);
                }
            }
        });
    }
}
