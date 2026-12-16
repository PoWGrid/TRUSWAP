use std::sync::{Arc, Weak};
use tokio::sync::{Mutex, OwnedMutexGuard};

use crate::relay::protocol::RelayOrderSide;
use super::super::types::HotOrderbookState;

fn norm_base_addr_lower(raw: &str) -> String {
    let trimmed = raw.trim();
    let clean = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .unwrap_or(trimmed);
    format!("0x{}", clean.to_lowercase())
}

/// Builds a canonical per-maker-asset lock key so concurrent submissions spending
/// the same wallet balance cannot race past cumulative balance validation.
pub fn maker_submit_lock_key(
    side: &RelayOrderSide,
    is_solana: bool,
    maker_tru_address: &str,
    maker_base_address: &str,
    maker_solana_address: Option<&str>,
) -> String {
    match side {
        RelayOrderSide::SellTru => {
            let tru = crate::relay::crypto::normalize_to_tru_address(maker_tru_address);
            format!("tru:{}", tru)
        }
        RelayOrderSide::BuyTru if is_solana => {
            let sol = maker_solana_address.map(str::trim).unwrap_or("");
            format!("sol:{}", sol)
        }
        RelayOrderSide::BuyTru => {
            format!("base:{}", norm_base_addr_lower(maker_base_address))
        }
    }
}

/// Builds a canonical per-taker-spending-asset lock key in the same namespace as
/// `maker_submit_lock_key` so concurrent Submit and Take by the same wallet serialize.
pub fn taker_asset_lock_key(
    side: &RelayOrderSide,
    is_solana: bool,
    taker_tru_address: &str,
    taker_base_address: &str,
    taker_solana_address: Option<&str>,
) -> String {
    match side {
        RelayOrderSide::BuyTru => {
            let tru = crate::relay::crypto::normalize_to_tru_address(taker_tru_address);
            format!("tru:{}", tru)
        }
        RelayOrderSide::SellTru if is_solana => {
            let sol = taker_solana_address.map(str::trim).unwrap_or("");
            format!("sol:{}", sol)
        }
        RelayOrderSide::SellTru => {
            format!("base:{}", norm_base_addr_lower(taker_base_address))
        }
    }
}

impl HotOrderbookState {
    /// Acquires a per-maker-asset lock guard while keeping memory bounded via weak references.
    pub async fn acquire_maker_submit_lock(&self, key: &str) -> OwnedMutexGuard<()> {
        let mutex = {
            let mut locks = self.maker_submit_locks.lock().await;
            if locks.len() > 256 {
                locks.retain(|_, w| w.strong_count() > 0);
            }
            if let Some(existing) = locks.get(key).and_then(Weak::upgrade) {
                existing
            } else {
                let fresh = Arc::new(Mutex::new(()));
                locks.insert(key.to_string(), Arc::downgrade(&fresh));
                fresh
            }
        };
        mutex.lock_owned().await
    }
}

