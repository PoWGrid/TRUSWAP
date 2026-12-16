use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tokio::sync::RwLock;

use super::types::Orderbook;

impl Default for Orderbook {
    fn default() -> Self {
        Self::new()
    }
}

impl Orderbook {
    pub fn new() -> Self {
        Self {
            orders: Arc::new(RwLock::new(HashMap::new())),
            base_swap_ids: Arc::new(RwLock::new(HashMap::new())),
            confirmed_base_swap_ids: Arc::new(RwLock::new(HashMap::new())),
            base_lock_txs: Arc::new(RwLock::new(HashMap::new())),
            tru_lock_txs: Arc::new(RwLock::new(HashMap::new())),
            base_claimed: Arc::new(RwLock::new(HashSet::new())),
            taker_pubkeys: Arc::new(RwLock::new(HashMap::new())),
            maker_pubkeys: Arc::new(RwLock::new(HashMap::new())),
            taker_base_addresses: Arc::new(RwLock::new(HashMap::new())),
            taker_solana_addresses: Arc::new(RwLock::new(HashMap::new())),
            maker_solana_addresses: Arc::new(RwLock::new(HashMap::new())),
            address_to_pubkey: Arc::new(RwLock::new(HashMap::new())),
            secrets: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub async fn mark_base_swap_claimed(&self, id_or_hash: &str) {
        let clean = id_or_hash.strip_prefix("0x").unwrap_or(id_or_hash).to_lowercase();
        let mut lock = self.base_claimed.write().await;
        if lock.len() >= 50_000 {
            let to_remove: Vec<_> = lock.iter().take(5_000).cloned().collect();
            for k in to_remove {
                lock.remove(&k);
            }
        }
        lock.insert(clean.clone());
        lock.insert(format!("0x{}", clean));
    }

    pub async fn is_base_swap_claimed(&self, id_or_hash: &str) -> bool {
        let clean = id_or_hash.strip_prefix("0x").unwrap_or(id_or_hash).to_lowercase();
        let lock = self.base_claimed.read().await;
        lock.contains(&clean) || lock.contains(&format!("0x{}", clean))
    }

    pub async fn get_all_base_claimed(&self) -> HashSet<String> {
        self.base_claimed.read().await.clone()
    }

    pub async fn register_secret(&self, hash160_hex: &str, secret_hex: &str) {
        let clean = hash160_hex.strip_prefix("0x").unwrap_or(hash160_hex).to_lowercase();
        let sec = secret_hex.strip_prefix("0x").unwrap_or(secret_hex).to_lowercase();
        // Validate exact 32-byte non-zero preimage matching `hash160_hex` before caching.
        let Ok(sec_bytes) = hex::decode(&sec) else {
            return;
        };
        let sec_bytes = zeroize::Zeroizing::new(sec_bytes);
        if sec_bytes.len() != 32 || sec_bytes.iter().all(|&b| b == 0) {
            return;
        }
        if hex::encode(crate::core::keys::hash160(&sec_bytes)) != clean {
            return;
        }
        let mut lock = self.secrets.write().await;
        if lock.len() >= 50_000 {
            let to_remove: Vec<_> = lock.keys().take(5_000).cloned().collect();
            for k in to_remove {
                lock.remove(&k);
            }
        }
        lock.insert(clean, zeroize::Zeroizing::new(sec));
    }

    pub async fn purge_secret(&self, hash160_hex: &str) {
        let clean = hash160_hex.strip_prefix("0x").unwrap_or(hash160_hex).to_lowercase();
        let mut lock = self.secrets.write().await;
        lock.remove(&clean);
    }

    pub async fn get_secret(&self, hash160_hex: &str) -> Option<String> {
        let clean = hash160_hex.strip_prefix("0x").unwrap_or(hash160_hex).to_lowercase();
        self.secrets.read().await.get(&clean).map(|z| z.as_str().to_string())
    }

    pub async fn get_all_secrets(&self) -> HashMap<String, String> {
        self.secrets
            .read()
            .await
            .iter()
            .map(|(k, v)| (k.clone(), v.as_str().to_string()))
            .collect()
    }

    pub async fn get_all_base_swap_ids(&self) -> HashMap<String, String> {
        self.base_swap_ids.read().await.clone()
    }

    pub async fn get_base_swap_id(&self, hash160_hex: &str) -> Option<String> {
        let clean = hash160_hex.strip_prefix("0x").unwrap_or(hash160_hex).to_lowercase();
        self.base_swap_ids.read().await.get(&clean).cloned()
    }

    pub async fn has_confirmed_base_swap_id(&self, hash160_hex: &str) -> bool {
        let clean = hash160_hex.strip_prefix("0x").unwrap_or(hash160_hex).to_lowercase();
        self.confirmed_base_swap_ids.read().await.contains_key(&clean)
    }

    pub async fn get_all_taker_base_addresses(&self) -> HashMap<String, String> {
        self.taker_base_addresses.read().await.clone()
    }

    pub async fn record_base_swap_id(&self, hash160_hex: &str, swap_id: &str) {
        let clean = hash160_hex.strip_prefix("0x").unwrap_or(hash160_hex).to_lowercase();
        // Hold confirmed_base_swap_ids read lock while updating base_swap_ids (canonical lock order)
        // to eliminate TOCTOU where an unverified swap ID overwrites a concurrent confirmed ID.
        let confirmed_lock = self.confirmed_base_swap_ids.read().await;
        if let Some(confirmed) = confirmed_lock.get(&clean) {
            if !confirmed.eq_ignore_ascii_case(swap_id) {
                return;
            }
        }
        let mut lock = self.base_swap_ids.write().await;
        if lock.len() >= 50_000 {
            let to_remove: Vec<_> = lock.keys().take(5_000).cloned().collect();
            for k in to_remove {
                lock.remove(&k);
            }
        }
        lock.insert(clean, swap_id.to_string());
    }

    pub async fn record_confirmed_base_swap_id(&self, hash160_hex: &str, swap_id: &str) {
        let clean = hash160_hex.strip_prefix("0x").unwrap_or(hash160_hex).to_lowercase();
        let mut confirmed_lock = self.confirmed_base_swap_ids.write().await;
        // Write-once per hash160: never let a second decoy counter-chain lock shadow the first verified swap_id.
        if let Some(existing) = confirmed_lock.get(&clean) {
            if !existing.eq_ignore_ascii_case(swap_id) {
                return;
            }
        }
        if confirmed_lock.len() >= 50_000 {
            let to_remove: Vec<_> = confirmed_lock.keys().take(5_000).cloned().collect();
            for k in to_remove {
                confirmed_lock.remove(&k);
            }
        }
        confirmed_lock.insert(clean.clone(), swap_id.to_string());
        let mut lock = self.base_swap_ids.write().await;
        if lock.len() >= 50_000 {
            let to_remove: Vec<_> = lock.keys().take(5_000).cloned().collect();
            for k in to_remove {
                lock.remove(&k);
            }
        }
        lock.insert(clean, swap_id.to_string());
    }

    pub async fn get_confirmed_base_swap_id(&self, hash160_hex: &str) -> Option<String> {
        let clean = hash160_hex.strip_prefix("0x").unwrap_or(hash160_hex).to_lowercase();
        self.confirmed_base_swap_ids.read().await.get(&clean).cloned()
    }

    pub async fn record_base_lock_tx(&self, hash_or_swap_id: &str, tx_hash: &str) {
        let clean = hash_or_swap_id.strip_prefix("0x").unwrap_or(hash_or_swap_id).to_lowercase();
        let mut lock = self.base_lock_txs.write().await;
        if lock.len() >= 50_000 {
            let to_remove: Vec<_> = lock.keys().take(5_000).cloned().collect();
            for k in to_remove {
                lock.remove(&k);
            }
        }
        lock.insert(clean.clone(), tx_hash.to_string());
        lock.insert(format!("0x{}", clean), tx_hash.to_string());
    }

    pub async fn get_base_lock_tx(&self, hash_or_swap_id: &str) -> Option<String> {
        let clean = hash_or_swap_id.strip_prefix("0x").unwrap_or(hash_or_swap_id).to_lowercase();
        self.base_lock_txs.read().await.get(&clean).cloned()
    }

    pub async fn get_all_base_lock_txs(&self) -> HashMap<String, String> {
        self.base_lock_txs.read().await.clone()
    }

    pub async fn record_tru_lock_tx(&self, hash160_hex: &str, txid: &str) {
        let clean = hash160_hex.strip_prefix("0x").unwrap_or(hash160_hex).to_lowercase();
        let mut lock = self.tru_lock_txs.write().await;
        if lock.len() >= 50_000 {
            let to_remove: Vec<_> = lock.keys().take(5_000).cloned().collect();
            for k in to_remove {
                lock.remove(&k);
            }
        }
        lock.insert(clean.clone(), txid.to_string());
        lock.insert(format!("0x{}", clean), txid.to_string());
    }

    pub async fn get_tru_lock_tx(&self, hash160_hex: &str) -> Option<String> {
        let clean = hash160_hex.strip_prefix("0x").unwrap_or(hash160_hex).to_lowercase();
        self.tru_lock_txs.read().await.get(&clean).cloned()
    }

    pub async fn get_all_tru_lock_txs(&self) -> HashMap<String, String> {
        self.tru_lock_txs.read().await.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::Orderbook;

    #[tokio::test]
    async fn test_confirmed_base_swap_id_cannot_be_overwritten_by_unverified_upsert() {
        let ob = Orderbook::new();
        let hash = "bcda658cfeb577c0406adef1406469f4e87c276d";
        let verified_sid = format!("0x{}", "11".repeat(32));
        let conflicting_sid = format!("0x{}", "22".repeat(32));

        assert!(ob.get_confirmed_base_swap_id(hash).await.is_none());

        // Unverified upsert before verification is still stored in base_swap_ids, not confirmed map.
        ob.record_base_swap_id(hash, &verified_sid).await;
        assert!(ob.get_confirmed_base_swap_id(hash).await.is_none());
        assert_eq!(ob.get_base_swap_id(hash).await.as_deref(), Some(verified_sid.as_str()));

        // Once verified, confirmed_base_swap_ids & base_swap_ids both store verified_sid and ignore conflicts.
        ob.record_confirmed_base_swap_id(hash, &verified_sid).await;
        ob.record_base_swap_id(hash, &conflicting_sid).await;
        assert_eq!(ob.get_confirmed_base_swap_id(hash).await.as_deref(), Some(verified_sid.as_str()));
        assert_eq!(ob.get_base_swap_id(hash).await.as_deref(), Some(verified_sid.as_str()));
    }
}

