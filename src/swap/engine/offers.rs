use std::collections::HashSet;
use tracing::info;

use crate::core;
use crate::swap::orderbook::{OrderSide, UnifiedOrder};
use crate::wallet::keystore::SwapRecord;
use super::types::SwapEngine;

/// Computes a future UNIX timelock within Relay (`[now+900, now+31536000]`) and HTLC (`>=4h`) bounds.
pub(super) fn compute_order_timelock(timelock_hours: u16, now_sec: u64) -> u32 {
    let clamped_hours = u64::from(timelock_hours.max(4)).min(24 * 365 - 1);
    now_sec
        .saturating_add(clamped_hours.saturating_mul(3600))
        .min(u32::MAX as u64) as u32
}

pub(super) fn resolve_offer_account(
    v: &mut crate::wallet::keystore::EncryptedVault,
    account_index: Option<u32>,
) -> Result<(Option<String>, Option<String>, u32), String> {
    let acc = account_index.unwrap_or_else(|| v.get_active_account_index());
    let accounts = v.get_accounts()?;
    let account = accounts
        .into_iter()
        .find(|a| a.index == acc)
        .ok_or_else(|| format!("Vault account index {} not found", acc))?;
    let pubk = v.get_account_tru_pubkey(acc)?;
    let base_opt = (!account.base_address.is_empty()).then_some(account.base_address);
    Ok((Some(hex::encode(pubk)), base_opt, acc))
}

/// Marks stale unmatched `step == 1` maker reservations (`created_at + 65s <= now`) missing from
/// an authoritative live Relay orderbook snapshot as cancelled (`status = 2`).
pub(crate) fn prune_unlisted_step1_reservations(
    records: &mut [SwapRecord],
    active_ids: &HashSet<String>,
    all_base_addrs: &HashSet<String>,
    all_sol_addrs: &HashSet<String>,
    now: u64,
) -> Vec<String> {
    let mut pruned_ids = Vec::new();
    for r in records.iter_mut() {
        let clean_ben = r.beneficiary.to_lowercase();
        let is_unmatched = r.beneficiary.is_empty()
            || r.beneficiary == "chain:solana"
            || r.beneficiary == "chain:base"
            || all_base_addrs.contains(&clean_ben)
            || all_sol_addrs.contains(&r.beneficiary);
        if r.step == 1 && r.status == 0 && is_unmatched {
            let rec_id = hex::encode(r.swap_id).to_lowercase();
            let rec_hash = hex::encode(r.hash160).to_lowercase();
            let grace_passed = r.created_at > 0 && now >= r.created_at.saturating_add(65);
            if grace_passed && !active_ids.contains(&rec_id) && !active_ids.contains(&rec_hash) {
                r.status = 2; // Cancelled / Pruned
                zeroize::Zeroize::zeroize(&mut r.secret);
                pruned_ids.push(rec_id);
            }
        }
    }
    pruned_ids
}

impl SwapEngine {
    pub async fn abort_stuck_swap(&self, hash160_or_id: &str) -> bool {
        super::offers_abort::execute_abort_stuck_swap(&self.ctx, hash160_or_id).await
    }

    pub async fn cancel_order_in_vault(&self, order_id_or_hash: &str) {
        let clean = crate::core::strip_0x_prefix(order_id_or_hash).to_lowercase();
        let mut vault_lock = self.ctx.vault.lock().await;
        if let Ok(mut records) = vault_lock.load_records() {
            let mut modified = false;
            for r in &mut records {
                let rec_id = hex::encode(r.swap_id).to_lowercase();
                let rec_hash = hex::encode(r.hash160).to_lowercase();
                if (rec_id == clean || rec_hash == clean) && r.status == 0 && r.step == 1 {
                    r.status = 2; // Cancelled
                    zeroize::Zeroize::zeroize(&mut r.secret);
                    modified = true;
                    info!("[ENGINE] Cancelled vault record 0x{} (status=2)", &rec_id[..rec_id.len().min(8)]);
                }
            }
            if modified {
                let _ = vault_lock.save_records(&records);
            }
        }
    }

    pub async fn reconcile_orders_with_relay(&self, active_relay_orders: &[crate::relay::protocol::RelayOrder]) {
        let active_set: HashSet<String> = active_relay_orders.iter().flat_map(|o| {
            [
                crate::core::strip_0x_prefix(&o.order_id).to_lowercase(),
                crate::core::strip_0x_prefix(&o.hash160_hex).to_lowercase(),
            ]
        }).collect();

        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
        let (all_base_addrs, all_sol_addrs) = {
            let mut v = self.ctx.vault.lock().await;
            let mut bases = HashSet::new();
            let mut solanas = HashSet::new();
            for acc in v.get_accounts().unwrap_or_default() {
                if !acc.base_address.is_empty() { bases.insert(acc.base_address.to_lowercase()); }
                if !acc.solana_address.is_empty() { solanas.insert(acc.solana_address); }
            }
            if let Ok(b) = v.get_base_address() { bases.insert(b.to_lowercase()); }
            if let Ok(s) = v.get_solana_address() { solanas.insert(s); }
            (bases, solanas)
        };

        let pruned_ids = {
            let mut vault_lock = self.ctx.vault.lock().await;
            if let Ok(mut records) = vault_lock.load_records() {
                let pruned = prune_unlisted_step1_reservations(
                    &mut records,
                    &active_set,
                    &all_base_addrs,
                    &all_sol_addrs,
                    now,
                );
                if !pruned.is_empty() {
                    let _ = vault_lock.save_records(&records);
                }
                pruned
            } else {
                Vec::new()
            }
        };
        for rec_id in pruned_ids {
            info!("[RECONCILE] Automatically releasing unlisted maker reservation 0x{} (missing from relay)", &rec_id[..rec_id.len().min(8)]);
            self.ctx.tui.log(format!("Released unlisted maker reservation: 0x{}... (missing from relay)", &rec_id[..rec_id.len().min(8)])).await;
        }
    }

    pub async fn initiate_tru_offer(
        &self,
        tru_atoms: u64,
        usdc_atomic: u64,
        timelock_val: u16,
        beneficiary_evm: Option<String>,
        account_index: Option<u32>,
    ) -> Result<SwapRecord, String> {
        if tru_atoms < crate::wallet::vault::client::TruLiteClient::DUST_LIMIT_ATOMS {
            return Err(format!("TRU offer amount must be at least {} atoms", crate::wallet::vault::client::TruLiteClient::DUST_LIMIT_ATOMS));
        }
        if usdc_atomic < crate::config::constants::MIN_ORDER_USDC_ATOMIC {
            return Err(format!(
                "USDC order amount must be at least {:.2} USDC",
                crate::config::constants::MIN_ORDER_USDC
            ));
        }

        let secret = core::generate_secret();
        let hash160 = core::hash160(&secret);
        let swap_id = core::sha256(&secret);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();

        let timelock = compute_order_timelock(timelock_val, now);

        let (maker_tru_pubkey, local_base_addr, target_acc_idx) = {
            let mut v = self.ctx.vault.lock().await;
            resolve_offer_account(&mut v, account_index)?
        };

        let beneficiary_str = beneficiary_evm.clone().or(local_base_addr.clone()).unwrap_or_default();
        let record = SwapRecord {
            swap_id,
            secret,
            hash160,
            direction: 1,
            step: 1,
            status: 0,
            tru_atoms,
            usdc_atomic,
            timelock,
            created_at: now,
            beneficiary: beneficiary_str,
            account_index: target_acc_idx,
        };

        {
            let mut vault_lock = self.ctx.vault.lock().await;
            let mut records = vault_lock.load_records().unwrap_or_default();
            records.push(record.clone());
            vault_lock.save_records(&records)?;
        }

        let hash_hex = hex::encode(hash160);
        let amount_tru = crate::core::units::atoms_to_tru(tru_atoms);
        let amount_usdc = crate::core::units::atomic_to_usdc(usdc_atomic);
        self.ctx.orderbook.upsert_unified_order(UnifiedOrder {
            id: hex::encode(swap_id),
            side: OrderSide::SellTruForBaseUsdc,
            amount_tru, amount_usdc,
            hash160_hex: hash_hex,
            timelock,
            source_chain: "TRU Network".to_string(),
            is_active: true, is_matched: false,
            maker_base_address: beneficiary_evm.or(local_base_addr),
            maker_solana_address: None, maker_tru_pubkey,
            taker_tru_pubkey: None, taker_base_address: None, taker_solana_address: None,
            counter_chain: Some("base".to_string()),
            chain: Some("base".to_string()),
        }).await;

        self.ctx.tui.log(format!("HTLC Offer Broadcast: {:.2} TRU -> {:.2} USDC (Hash160: 0x{}...)", amount_tru, amount_usdc, &hex::encode(hash160)[..8])).await;
        Ok(record)
    }

    pub async fn initiate_buy_offer(
        &self,
        tru_atoms: u64,
        usdc_atomic: u64,
        timelock_val: u16,
        maker_base_address: Option<String>,
        account_index: Option<u32>,
    ) -> Result<SwapRecord, String> {
        if tru_atoms < crate::wallet::vault::client::TruLiteClient::DUST_LIMIT_ATOMS {
            return Err(format!("TRU buy amount must be at least {} atoms", crate::wallet::vault::client::TruLiteClient::DUST_LIMIT_ATOMS));
        }
        if usdc_atomic < crate::config::constants::MIN_ORDER_USDC_ATOMIC {
            return Err(format!(
                "USDC amount must be at least {:.2} USDC ({} atomic units)",
                crate::config::constants::MIN_ORDER_USDC,
                crate::config::constants::MIN_ORDER_USDC_ATOMIC
            ));
        }

        let secret = core::generate_secret();
        let hash160 = core::hash160(&secret);
        let swap_id = core::sha256(&secret);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();

        let timelock = compute_order_timelock(timelock_val, now);

        let (maker_tru_pubkey, local_base_addr, target_acc_idx) = {
            let mut v = self.ctx.vault.lock().await;
            resolve_offer_account(&mut v, account_index)?
        };

        let record = SwapRecord {
            swap_id,
            secret,
            hash160,
            direction: 2,
            step: 1,
            status: 0,
            tru_atoms,
            usdc_atomic,
            timelock,
            created_at: now,
            beneficiary: "chain:base".to_string(),
            account_index: target_acc_idx,
        };

        {
            let mut vault_lock = self.ctx.vault.lock().await;
            let mut records = vault_lock.load_records().unwrap_or_default();
            records.push(record.clone());
            vault_lock.save_records(&records)?;
        }

        let hash_hex = hex::encode(hash160);
        let amount_tru = crate::core::units::atoms_to_tru(tru_atoms);
        let amount_usdc = crate::core::units::atomic_to_usdc(usdc_atomic);
        self.ctx.orderbook.upsert_unified_order(UnifiedOrder {
            id: hex::encode(swap_id),
            side: OrderSide::BuyTruWithBaseUsdc,
            amount_tru, amount_usdc,
            hash160_hex: hash_hex.clone(),
            timelock,
            source_chain: "TRUSwap-Relay".to_string(),
            is_active: true, is_matched: false,
            maker_base_address: maker_base_address.or(local_base_addr),
            maker_solana_address: None, maker_tru_pubkey,
            taker_tru_pubkey: None, taker_base_address: None, taker_solana_address: None,
            counter_chain: Some("base".to_string()), chain: Some("base".to_string()),
        }).await;

        self.ctx.tui.log(format!("Bid Offer Broadcast: {:.2} USDC -> {:.2} TRU (Hash160: 0x{}...)", amount_usdc, amount_tru, &hash_hex[..8])).await;
        Ok(record)
    }
}

#[cfg(test)]
mod tests {
    use super::compute_order_timelock;

    #[test]
    fn test_compute_order_timelock_clamps_bounds() {
        let now = 1_800_000_000u64;
        // Zero / sub-minimum hours clamp to at least 4 hours (14400s) for HTLC & Relay validity.
        assert_eq!(compute_order_timelock(0, now), (now + 4 * 3600) as u32);
        // Standard 24h orderbook timelock.
        assert_eq!(compute_order_timelock(24, now), (now + 24 * 3600) as u32);
        // Oversized values clamp safely below the Relay 1-year upper bound.
        assert_eq!(
            compute_order_timelock(u16::MAX, now),
            (now + (24 * 365 - 1) * 3600) as u32
        );
    }

    #[test]
    fn test_prune_unlisted_step1_reservations_empty_and_partial_snapshots() {
        use std::collections::HashSet;
        use crate::wallet::keystore::SwapRecord;

        let now = 1_800_000_100u64;
        let mk = |id_byte: u8, step: u8, created_at: u64, ben: &str| SwapRecord {
            swap_id: [id_byte; 32],
            secret: [0u8; 32],
            hash160: [id_byte; 20],
            direction: 1,
            step,
            status: 0,
            tru_atoms: 1_000_000_000,
            usdc_atomic: 4_000_000,
            timelock: 1_800_010_000,
            created_at,
            beneficiary: ben.to_string(),
            account_index: 0,
        };
        let own_base = "0x1111111111111111111111111111111111111111";
        let own_sol = "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU";
        let peer_base = "0x2222222222222222222222222222222222222222";

        let mut base_addrs = HashSet::new();
        base_addrs.insert(own_base.to_string());
        let mut sol_addrs = HashSet::new();
        sol_addrs.insert(own_sol.to_string());

        let mut records = vec![
            mk(1, 1, now - 100, own_base),  // unlisted + past 65s grace -> MUST prune
            mk(2, 1, now - 100, own_sol),   // unlisted + past 65s grace -> MUST prune
            mk(3, 1, now - 30, own_base),   // within 65s grace -> preserve
            mk(4, 2, now - 100, own_base),  // already step 2 -> preserve
            mk(5, 1, now - 100, peer_base), // matched counterparty -> preserve
            mk(6, 1, now - 100, own_base),  // active in partial snapshot -> preserve below
        ];

        // Even an EMPTY relay snapshot (0 active orders) must prune unlisted expired reservations #1 and #2.
        let mut partial_active = HashSet::new();
        partial_active.insert(hex::encode([6u8; 32]));
        let pruned_partial = super::prune_unlisted_step1_reservations(
            &mut records,
            &partial_active,
            &base_addrs,
            &sol_addrs,
            now,
        );
        assert_eq!(pruned_partial.len(), 2);
        assert_eq!(records[0].status, 2);
        assert_eq!(records[1].status, 2);
        assert_eq!(records[2].status, 0);
        assert_eq!(records[3].status, 0);
        assert_eq!(records[4].status, 0);
        assert_eq!(records[5].status, 0);

        // Now empty snapshot prunes record #6 too while still keeping #3/#4/#5.
        let pruned_empty = super::prune_unlisted_step1_reservations(
            &mut records,
            &HashSet::new(),
            &base_addrs,
            &sol_addrs,
            now,
        );
        assert_eq!(pruned_empty, vec![hex::encode([6u8; 32])]);
        assert_eq!(records[5].status, 2);
        assert_eq!(records[2].status, 0);
    }
}
