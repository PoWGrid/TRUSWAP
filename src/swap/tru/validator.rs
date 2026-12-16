use std::sync::Arc;
use tokio::sync::{Mutex, RwLock};
use crate::swap::context::SwapContext;
use crate::tru_p2p::scanner::{BlockScanner, DiscoveredTruSwap, SwapStatus};
use crate::wallet::keystore::EncryptedVault;

pub enum SellerLockVerification {
    Valid {
        swap: DiscoveredTruSwap,
        now_sec: u32,
    },
    SpentAndArchived,
    InvalidOrPending(String),
}

pub struct TruValidator;

impl TruValidator {
    /// Collects all compressed TRU pubkeys held by the local vault without keeping the mutex locked.
    pub async fn load_all_vault_tru_pubkeys(vault: &Arc<Mutex<EncryptedVault>>) -> Vec<[u8; 33]> {
        let mut vault_lock = vault.lock().await;
        Self::collect_vault_tru_pubkeys(&mut vault_lock)
    }

    pub(crate) fn collect_vault_tru_pubkeys(vault_lock: &mut EncryptedVault) -> Vec<[u8; 33]> {
        let mut all_pks = Vec::new();
        if let Ok(accs) = vault_lock.get_accounts() {
            for a in accs {
                if let Ok(pk) = vault_lock.get_account_tru_pubkey(a.index) {
                    if !all_pks.contains(&pk) {
                        all_pks.push(pk);
                    }
                }
            }
        }
        if let Ok(pk) = vault_lock.get_pub_key() {
            if !all_pks.contains(&pk) {
                all_pks.push(pk);
            }
        }
        all_pks
    }

    /// Returns `Some(is_claimed)` only when NO valid unspent Buyer-owned TRU HTLC exists and a
    /// spent HTLC matches one of `all_pub_keys` with at least `expected_atoms` for `hash160`.
    pub fn classify_buyer_spent_htlc(
        all_swaps: &[DiscoveredTruSwap],
        hash160: &[u8; 20],
        expected_atoms: u64,
        all_pub_keys: &[[u8; 33]],
    ) -> Option<bool> {
        if all_pub_keys.is_empty() {
            return None;
        }
        let hash_hex = hex::encode(hash160).to_lowercase();
        let min_atoms = expected_atoms.max(1);
        let matches_buyer_htlc = |s: &DiscoveredTruSwap| -> bool {
            let Ok(script_bytes) = hex::decode(&s.raw_script) else {
                return false;
            };
            all_pub_keys.iter().any(|pk| {
                crate::core::script::validate_buyer_tru_htlc(
                    &script_bytes, s.amount_atoms, hash160, pk, min_atoms, 0,
                ).is_ok()
            })
        };

        let mut spent_status: Option<bool> = None;
        for s in all_swaps {
            if !s.hash160_hex.eq_ignore_ascii_case(&hash_hex) || !matches_buyer_htlc(s) {
                continue;
            }
            if !s.is_spent && s.spent_by_txid.is_none() {
                return None;
            }
            let is_claimed = s.status == SwapStatus::Claimed || s.secret_hex.is_some();
            if is_claimed {
                return Some(true);
            }
            spent_status = Some(false);
        }
        spent_status
    }

    /// Returns `(is_safe, confirmations)` computed strictly across confirmed unspent TRU HTLCs
    /// whose script `claim_pubkey` belongs to this vault and `amount_atoms >= expected_atoms`
    /// (defeats 1-atom decoy HTLC ConfirmationGuard bypasses).
    pub async fn validated_seller_swap_safety(
        vault: &Arc<Mutex<EncryptedVault>>,
        block_scanner: &Arc<RwLock<Option<Arc<BlockScanner>>>>,
        hash160: [u8; 20],
        expected_atoms: u64,
    ) -> (bool, u32) {
        if expected_atoms == 0 {
            return (false, 0);
        }
        let Some(scanner) = block_scanner.read().await.clone() else {
            return (false, 0);
        };
        let all_pks = Self::load_all_vault_tru_pubkeys(vault).await;
        if all_pks.is_empty() {
            return (false, 0);
        }
        let hash_hex = hex::encode(hash160).to_lowercase();
        let swaps = scanner.get_all_swaps().await;
        let mut best_confs: u32 = 0;
        for s in swaps {
            if !s.hash160_hex.eq_ignore_ascii_case(&hash_hex) || s.is_spent || s.block_height == 0 {
                continue;
            }
            if s.amount_atoms < expected_atoms {
                continue;
            }
            let Ok(script_bytes) = hex::decode(&s.raw_script) else {
                continue;
            };
            let Some(parsed) = crate::core::script::inspect_canonical_htlc_script(&script_bytes) else {
                continue;
            };
            if parsed.hash160 == hash160 && all_pks.contains(&parsed.claim_pubkey) {
                best_confs = best_confs.max(s.confirmations);
            }
        }
        (best_confs >= 6, best_confs)
    }

    /// Finds and cryptographically validates the counterparty's TRU HTLC lock on-chain
    /// requiring at least 6 confirmations (full ConfirmationGuard finality).
    pub async fn validate_seller_lock(
        vault: &Arc<Mutex<EncryptedVault>>,
        block_scanner: &Arc<RwLock<Option<Arc<BlockScanner>>>>,
        hash160: [u8; 20],
        expected_atoms: u64,
        min_timelock: u32,
    ) -> Result<DiscoveredTruSwap, String> {
        Self::validate_seller_lock_with_min_confs(
            vault,
            block_scanner,
            hash160,
            expected_atoms,
            min_timelock,
            6,
        )
        .await
    }

    /// Finds and cryptographically validates the counterparty's TRU HTLC lock on-chain,
    /// requiring `s.block_height > 0 && s.confirmations >= min_confirmations` on the exact validated UTXO.
    pub async fn validate_seller_lock_with_min_confs(
        vault: &Arc<Mutex<EncryptedVault>>,
        block_scanner: &Arc<RwLock<Option<Arc<BlockScanner>>>>,
        hash160: [u8; 20],
        expected_atoms: u64,
        min_timelock: u32,
        min_confirmations: u32,
    ) -> Result<DiscoveredTruSwap, String> {
        if expected_atoms == 0 {
            return Err("Expected TRU lock amount is zero or unknown; refusing fail-open validation".to_string());
        }
        let hash_hex = hex::encode(hash160).to_lowercase();
        let (target_pub_key, all_pub_keys) = {
            let mut vault_lock = vault.lock().await;
            let mut target_pk = None;
            if let Ok(recs) = vault_lock.load_records() {
                if let Some(r) = recs.iter().find(|r| r.hash160 == hash160) {
                    if let Ok(pk) = vault_lock.get_account_tru_pubkey(r.account_index) {
                        target_pk = Some(pk);
                    }
                }
            }
            let all_pks = Self::collect_vault_tru_pubkeys(&mut vault_lock);
            (target_pk, all_pks)
        };

        if all_pub_keys.is_empty() {
            return Err("Vault public key unavailable".to_string());
        }

        let scanner = block_scanner.read().await.clone()
            .ok_or_else(|| "Block scanner not initialized".to_string())?;

        let swaps = scanner.get_all_swaps().await;
        let mut short_timelock_err: Option<String> = None;
        let mut insufficient_confs_err: Option<String> = None;
        // P1-6: Ensure HTLC output is always claimable above DUST_LIMIT_ATOMS (546) after claim fee surplus (250).
        let min_claimable_atoms = expected_atoms.max(
            crate::wallet::vault::TruLiteClient::DUST_LIMIT_ATOMS
                + crate::wallet::vault::TruLiteClient::HTLC_CLAIM_FEE_SURPLUS_ATOMS,
        );
        for s in swaps {
            if s.hash160_hex.to_lowercase() == hash_hex && !s.is_spent {
                let script_bytes = hex::decode(&s.raw_script)
                    .map_err(|e| format!("Invalid script hex: {}", e))?;

                let mut validated_ok = false;
                if let Some(ref tpk) = target_pub_key {
                    match crate::core::script::validate_buyer_tru_htlc(
                        &script_bytes,
                        s.amount_atoms,
                        &hash160,
                        tpk,
                        min_claimable_atoms,
                        min_timelock,
                    ) {
                        Ok(_) => validated_ok = true,
                        Err(e @ crate::core::script::HtlcValidationError::TimelockExpiredOrTooShort { .. }) => {
                            short_timelock_err = Some(e.to_string());
                        }
                        Err(_) => {}
                    }
                }

                if !validated_ok {
                    for pk in &all_pub_keys {
                        match crate::core::script::validate_buyer_tru_htlc(
                            &script_bytes,
                            s.amount_atoms,
                            &hash160,
                            pk,
                            min_claimable_atoms,
                            min_timelock,
                        ) {
                            Ok(_) => {
                                validated_ok = true;
                                break;
                            }
                            Err(e @ crate::core::script::HtlcValidationError::TimelockExpiredOrTooShort { .. }) => {
                                short_timelock_err = Some(e.to_string());
                            }
                            Err(_) => {}
                        }
                    }
                }

                if validated_ok {
                    if s.block_height == 0 || s.confirmations < min_confirmations {
                        insufficient_confs_err = Some(format!(
                            "Validated Seller TRU HTLC {}:{} has {}/{} confirmations",
                            s.txid, s.vout, s.confirmations, min_confirmations
                        ));
                        continue;
                    }
                    return Ok(s);
                } else {
                    tracing::warn!(
                        "[SECURITY DEFENSE] Skipping invalid candidate TRU HTLC {}:{} for 0x{}: claim pubkey did not match vault public keys or parameters invalid",
                        s.txid, s.vout, &hash_hex[..8]
                    );
                }
            }
        }

        if let Some(err) = insufficient_confs_err {
            return Err(err);
        }
        if let Some(err) = short_timelock_err {
            return Err(err);
        }

        Err(format!("No matching unspent TRU HTLC found for 0x{}", &hash_hex[..8]))
    }

    /// Validates Seller's confirmed TRU HTLC or archives the local Buyer record if the HTLC was already spent.
    pub async fn verify_seller_lock_step(
        ctx: &SwapContext,
        hash160: [u8; 20],
        hash_hex: &str,
        tag: &str,
    ) -> SellerLockVerification {
        let vault_expected = {
            let v = ctx.vault.lock().await;
            v.load_records()
                .ok()
                .and_then(|recs| {
                    recs.iter()
                        .find(|r| r.hash160 == hash160 && r.status == 0)
                        .or_else(|| recs.iter().find(|r| r.hash160 == hash160))
                        .map(|r| r.tru_atoms)
                })
                .unwrap_or(0)
        };
        let expected_atoms = if vault_expected > 0 {
            vault_expected
        } else if let Some(order) = ctx.orderbook.get_order_by_hash(hash_hex).await {
            crate::core::units::tru_to_atoms(order.amount_tru).unwrap_or(0)
        } else {
            0
        };

        let now_sec = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as u32;
        let scanner_opt = ctx.block_scanner.read().await.clone();
        let mtp_sec = if let Some(scanner) = scanner_opt.as_ref() {
            scanner.get_median_time_past().await.min(u32::MAX as u64) as u32
        } else {
            0
        };
        let eff_now = now_sec.max(mtp_sec);
        let min_tl = eff_now.saturating_add(crate::core::script::MIN_FIRST_LOCK_REMAINING_SECS);

        match Self::validate_seller_lock(
            &ctx.vault,
            &ctx.block_scanner,
            hash160,
            expected_atoms,
            min_tl,
        )
        .await
        {
            Ok(swap) => SellerLockVerification::Valid { swap, now_sec: eff_now },
            Err(e) => {
                tracing::warn!(
                    "[SECURITY DEFENSE] Seller TRU lock invalid for 0x{}: {}",
                    &hash_hex[..8],
                    e
                );
                if let Some(scanner) = scanner_opt.as_ref() {
                    let all = scanner.get_all_swaps().await;
                    let all_pks = Self::load_all_vault_tru_pubkeys(&ctx.vault).await;
                    if let Some(is_claimed) =
                        Self::classify_buyer_spent_htlc(&all, &hash160, expected_atoms, &all_pks)
                    {
                        tracing::info!(
                            "[{}] Verified Buyer TRU HTLC 0x{} already spent on-chain. Terminating buyer guard.",
                            tag,
                            &hash_hex[..8]
                        );
                        let mut v = ctx.vault.lock().await;
                        if let Ok(mut recs) = v.load_records() {
                            for r in &mut recs {
                                if r.hash160 == hash160 && r.status == 0 && (is_claimed || r.step < 3) {
                                    r.status = if is_claimed { 1 } else { 2 };
                                }
                            }
                            let _ = v.save_records(&recs);
                        }
                        return SellerLockVerification::SpentAndArchived;
                    }
                }
                SellerLockVerification::InvalidOrPending(e)
            }
        }
    }
}
