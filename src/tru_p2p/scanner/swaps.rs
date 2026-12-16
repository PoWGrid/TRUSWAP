use std::sync::atomic::Ordering;

use super::types::{DiscoveredTruSwap, SwapStatus};
use super::BlockScanner;

impl BlockScanner {
    pub async fn get_all_swaps(&self) -> Vec<DiscoveredTruSwap> {
        let tip = self.verified_height.load(Ordering::Relaxed);
        let lock = self.all_swaps.read().await;
        let mut list: Vec<_> = lock
            .values()
            .cloned()
            .map(|mut s| {
                s.confirmations = if s.block_height > 0 && tip >= s.block_height as u64 {
                    (tip - s.block_height as u64 + 1) as u32
                } else {
                    0
                };
                s.is_safe = s.confirmations >= 6;
                s
            })
            .collect();
        list.sort_by_key(|a| std::cmp::Reverse(a.block_height));
        list
    }

    pub async fn get_active_swaps(&self) -> Vec<DiscoveredTruSwap> {
        let tip = self.verified_height.load(Ordering::Relaxed);
        let lock = self.all_swaps.read().await;
        let mut list: Vec<_> = lock
            .values()
            .filter(|s| (s.status == SwapStatus::Active || s.status == SwapStatus::ExpiringSoon) && !s.is_spent)
            .cloned()
            .map(|mut s| {
                s.confirmations = if s.block_height > 0 && tip >= s.block_height as u64 {
                    (tip - s.block_height as u64 + 1) as u32
                } else {
                    0
                };
                s.is_safe = s.confirmations >= 6;
                s
            })
            .collect();
        list.sort_by_key(|a| std::cmp::Reverse(a.block_height));
        list
    }

    /// Registers a discovered swap directly into the in-memory index
    pub async fn insert_discovered_swap(&self, swap: DiscoveredTruSwap) {
        let key = format!("{}:{}", swap.txid, swap.vout);
        let mut lock = self.all_swaps.write().await;
        lock.insert(key, swap);
    }

    /// Returns (is_safe, confirmations) for a given hash160 across confirmed canonical HTLCs.
    /// Safe means >= 6 confirmed blocks on canonical TRU chain!
    pub async fn get_swap_safety(&self, hash160_hex: &str) -> (bool, u32) {
        let clean = hash160_hex.strip_prefix("0x").unwrap_or(hash160_hex).to_lowercase();
        let tip = self.verified_height.load(Ordering::Relaxed);
        let lock = self.all_swaps.read().await;
        let mut best_unspent: Option<u32> = None;
        let mut best_any: Option<u32> = None;
        for s in lock.values() {
            if s.block_height > 0 && s.hash160_hex.eq_ignore_ascii_case(&clean) {
                let confs = if tip >= s.block_height as u64 {
                    (tip - s.block_height as u64 + 1) as u32
                } else {
                    0
                };
                if !s.is_spent && s.spent_by_txid.is_none() {
                    best_unspent = Some(best_unspent.map_or(confs, |b| b.max(confs)));
                }
                best_any = Some(best_any.map_or(confs, |b| b.max(confs)));
            }
        }
        let confs = best_unspent.or(best_any).unwrap_or(0);
        (confs >= 6, confs)
    }

    pub async fn get_swap_txid(&self, hash160_hex: &str) -> Option<String> {
        let clean = hash160_hex.strip_prefix("0x").unwrap_or(hash160_hex).to_lowercase();
        let lock = self.all_swaps.read().await;
        for s in lock.values() {
            if s.block_height > 0 && s.hash160_hex.eq_ignore_ascii_case(&clean) {
                return Some(s.txid.clone());
            }
        }
        None
    }

    pub async fn get_unspent_swap_txid(&self, hash160_hex: &str) -> Option<String> {
        let clean = hash160_hex.strip_prefix("0x").unwrap_or(hash160_hex).to_lowercase();
        let lock = self.all_swaps.read().await;
        for s in lock.values() {
            if s.block_height > 0 && s.hash160_hex.eq_ignore_ascii_case(&clean) && !s.is_spent && s.spent_by_txid.is_none() {
                return Some(s.txid.clone());
            }
        }
        None
    }

    pub async fn get_swap_secret(&self, hash160_hex: &str) -> Option<String> {
        let clean = hash160_hex.strip_prefix("0x").unwrap_or(hash160_hex).to_lowercase();
        {
            let lock = self.all_swaps.read().await;
            for s in lock.values() {
                if s.block_height > 0 && s.hash160_hex.eq_ignore_ascii_case(&clean) {
                    if let Some(ref sec) = s.secret_hex {
                        return Some(sec.clone());
                    }
                }
            }
        }
        // Fallback: check live mempool transaction inputs in tx_cache for revealed preimage secret
        {
            let cache = self.tx_cache.read().await;
            for tx in cache.values() {
                if tx.confirmations == 0 {
                    for inp in &tx.inputs {
                        if let Some(sec_hex) = crate::core::script::extract_htlc_secret_from_scriptsig(
                            &inp.script_sig,
                            &clean,
                        ) {
                            return Some(sec_hex);
                        }
                    }
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{atomic::Ordering, Arc};
    use crate::core::script::build_canonical_htlc_script;
    use crate::swap::engine::worker::is_verified_own_unspent_tru_htlc;
    use crate::tru_p2p::scanner::{BlockScanner, DiscoveredTruSwap, SwapStatus};
    use crate::tru_p2p::TruP2PNode;

    fn mk_swap(txid: &str, h: &str, height: u32, spent: bool, atoms: u64, raw_script: String) -> DiscoveredTruSwap {
        DiscoveredTruSwap {
            txid: txid.into(), vout: 0, block_height: height, confirmations: 0, is_safe: false,
            amount_atoms: atoms, amount_tru: 1.0, hash160_hex: h.into(), timelock: 1_800_000_000,
            hours_remaining: 4.0, is_spent: spent, spent_by_txid: None,
            status: SwapStatus::Active, raw_script, secret_hex: None,
        }
    }

    #[tokio::test]
    async fn test_scanner_swap_queries_ignore_zero_height_and_check_refund_pubkey() {
        let scanner = BlockScanner::new(
            Arc::new(TruP2PNode::new_with_data_dir(vec![], None)),
            Arc::new(crate::swap::Orderbook::new()),
        );
        scanner.verified_height.store(100, Ordering::Relaxed);
        let h160 = [0xabu8; 20];
        let h_hex = hex::encode(h160);
        let other_pk = [0x03u8; 33];
        let decoy_pk = [0x02u8; 33];
        let mut own_pk = [0x02u8; 33];
        own_pk[1] = 0x99;
        let decoy_script = hex::encode(build_canonical_htlc_script(&h160, &other_pk, &decoy_pk, 1_800_000_000));
        let real_script = hex::encode(build_canonical_htlc_script(&h160, &other_pk, &own_pk, 1_800_000_000));

        // 0-height orphan entry must be ignored by safety/txid helpers
        let orphan = mk_swap("tx_orphan", &h_hex, 0, false, 1, decoy_script);
        scanner.insert_discovered_swap(orphan.clone()).await;
        assert_eq!(scanner.get_swap_safety(&h_hex).await, (false, 0));
        assert!(scanner.get_swap_txid(&h_hex).await.is_none());
        assert!(!is_verified_own_unspent_tru_htlc(&orphan, &h160, &own_pk, 100));

        // Mempool unconfirmed HTLC entries must NOT satisfy get_swap_txid or get_unspent_swap_txid ([H-6])
        scanner.mempool.write().await.insert(
            "mem_tx".into(),
            crate::tru_p2p::scanner::types::MempoolEntry {
                txid: "mem_tx".into(),
                first_seen_sec: 1,
                size_bytes: 100,
                inputs_count: 1,
                outputs_count: 1,
                total_out_atoms: 100_000_000,
                total_out_tru: 1.0,
                target_amount_atoms: 100_000_000,
                target_amount_tru: 1.0,
                change_amount_atoms: 0,
                change_amount_tru: 0.0,
                is_vault_related: false,
                is_htlc: true,
                is_evolve: false,
                fee_atoms: 0,
                fee_tru: 0.0,
                htlc_hash160: Some(h_hex.clone()),
                htlc_timelock: Some(1_800_000_000),
                outputs: vec![],
                spent_inputs: vec![],
                inputs_verified: false,
            },
        );
        assert!(scanner.get_swap_txid(&h_hex).await.is_none());
        assert!(scanner.get_unspent_swap_txid(&h_hex).await.is_none());

        // Confirmed unspent HTLC takes precedence deterministically and validates refund_pubkey + amount
        let confirmed = mk_swap("tx_real", &h_hex, 95, false, 100_000_000, real_script);
        scanner.insert_discovered_swap(confirmed.clone()).await;
        assert_eq!(scanner.get_swap_txid(&h_hex).await.as_deref(), Some("tx_real"));
        assert_eq!(scanner.get_unspent_swap_txid(&h_hex).await.as_deref(), Some("tx_real"));
        assert_eq!(scanner.get_swap_safety(&h_hex).await, (true, 6));
        assert!(is_verified_own_unspent_tru_htlc(&confirmed, &h160, &own_pk, 100_000_000));
        assert!(!is_verified_own_unspent_tru_htlc(&confirmed, &h160, &own_pk, 200_000_000));
    }
}
