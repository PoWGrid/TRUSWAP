use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;
use std::time::{SystemTime, UNIX_EPOCH};
use tracing::info;

use super::super::types::MempoolEntry;
use super::super::BlockScanner;

/// Transitively removes any mempool descendant transactions that spend an output created by
/// an invalidated (RBF-replaced, double-spend conflicted, or TTL-expired) ancestor transaction.
pub(crate) fn evict_mempool_descendants(
    mempool: &mut HashMap<String, MempoolEntry>,
    roots: &[String],
) -> Vec<String> {
    let mut frontier: HashSet<String> = roots.iter().map(|t| t.to_lowercase()).collect();
    let mut cascaded: Vec<String> = Vec::new();
    while !frontier.is_empty() {
        let mut next_frontier = HashSet::new();
        mempool.retain(|txid, entry| {
            let depends_on_evicted = entry.spent_inputs.iter().any(|op| {
                let parent_txid = op.split(':').next().unwrap_or("");
                frontier.contains(&parent_txid.to_lowercase())
            });
            if depends_on_evicted {
                cascaded.push(txid.clone());
                next_frontier.insert(txid.to_lowercase());
                false
            } else {
                true
            }
        });
        frontier = next_frontier;
    }
    cascaded
}

impl BlockScanner {
    /// Reconciles mempool against confirmed blocks and tx_cache,
    /// and purges expired transactions (TTL > 3600s / 1 hour).
    pub async fn prune_mempool(&self) {
        let now_sec = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        let expired_local_spends_changed = {
            let mut v_spends = self.vault_mempool_spends.write().await;
            let before = v_spends.len();
            v_spends.retain(|_, val| {
                if let Some(ts_str) = val.strip_prefix("local:") {
                    if let Ok(ts) = ts_str.parse::<u64>() {
                        return now_sec.saturating_sub(ts) <= 3600;
                    }
                }
                true
            });
            v_spends.len() != before
        };
        if expired_local_spends_changed {
            self.refresh_mature_vault_balance(0).await;
        }

        let mempool_keys_lower: std::collections::HashSet<String> = {
            let lock = self.mempool.read().await;
            if lock.is_empty() {
                self.mempool_count.store(0, Ordering::Relaxed);
                return;
            }
            lock.keys().map(|k| k.to_lowercase()).collect()
        };

        let mut confirmed_txids =
            std::collections::HashSet::with_capacity(mempool_keys_lower.len());
        {
            let tx_cache = self.tx_cache.read().await;
            for tx_lower in &mempool_keys_lower {
                if tx_cache
                    .get(tx_lower)
                    .is_some_and(|tx| tx.block_height.is_some())
                {
                    confirmed_txids.insert(tx_lower.clone());
                }
            }
        }
        if confirmed_txids.len() < mempool_keys_lower.len() {
            let b_cache = self.block_cache.read().await;
            for blk in b_cache.values() {
                for txid in &blk.txids {
                    let lower = txid.to_lowercase();
                    if mempool_keys_lower.contains(&lower) {
                        confirmed_txids.insert(lower);
                    }
                }
            }
        }

        let mut confirmed_evicted = Vec::new();
        let mut expired_evicted = Vec::new();
        let mut confirmed_count = 0;
        let mut expired_count = 0;

        {
            let mut mempool = self.mempool.write().await;
            mempool.retain(|txid, entry| {
                let tx_lower = txid.to_lowercase();
                if confirmed_txids.contains(&tx_lower) {
                    confirmed_evicted.push(txid.clone());
                    confirmed_count += 1;
                    return false;
                }
                if now_sec.saturating_sub(entry.first_seen_sec) > 3600 {
                    expired_evicted.push(txid.clone());
                    expired_count += 1;
                    return false;
                }
                true
            });
            if !expired_evicted.is_empty() {
                let cascaded = evict_mempool_descendants(&mut mempool, &expired_evicted);
                expired_count += cascaded.len();
                expired_evicted.extend(cascaded);
            }
            self.mempool_count
                .store(mempool.len() as u64, Ordering::Relaxed);
        }

        let mut evicted_txids = confirmed_evicted;
        evicted_txids.extend(expired_evicted.iter().cloned());

        if confirmed_count > 0 || expired_count > 0 {
            info!(
                "[TRU-MEMPOOL] Pruned mempool: {} confirmed txs evicted, {} expired txs removed (TTL > 1h)",
                confirmed_count, expired_count
            );
            {
                // Canonical lock order: vault_mempool_spends -> vault_mempool_utxos (prevents AB-BA deadlock)
                let mut v_spends = self.vault_mempool_spends.write().await;
                v_spends.retain(|_, spending_txid| {
                    !evicted_txids.iter().any(|txid| txid.eq_ignore_ascii_case(spending_txid))
                });

                let mut v_mempool = self.vault_mempool_utxos.write().await;
                v_mempool.retain(|op, _| {
                    let op_txid = op.split(':').next().unwrap_or("");
                    !evicted_txids.iter().any(|txid| op_txid.eq_ignore_ascii_case(txid))
                });
            }
            self.refresh_mature_vault_balance(0).await;

            if !expired_evicted.is_empty() {
                let mut tx_cache = self.tx_cache.write().await;
                for txid in &expired_evicted {
                    let k = txid.to_lowercase();
                    if let Some(entry) = tx_cache.get(&k) {
                        if entry.block_height.is_none() {
                            tx_cache.remove(&k);
                        }
                    }
                }
            }
        }
    }

    pub async fn get_mempool(&self) -> Vec<MempoolEntry> {
        self.prune_mempool().await;
        let lock = self.mempool.read().await;
        let mut list: Vec<_> = lock.values().cloned().collect();
        list.sort_by(|a, b| {
            b.first_seen_sec
                .cmp(&a.first_seen_sec)
                .then_with(|| a.txid.cmp(&b.txid))
        });
        list
    }

    pub async fn get_verified_mempool(&self) -> Vec<MempoolEntry> {
        self.prune_mempool().await;
        let lock = self.mempool.read().await;
        let mut list: Vec<_> = lock
            .values()
            .filter(|e| e.inputs_verified)
            .cloned()
            .collect();
        list.sort_by(|a, b| {
            b.first_seen_sec
                .cmp(&a.first_seen_sec)
                .then_with(|| a.txid.cmp(&b.txid))
        });
        list
    }

    pub fn mempool_count(&self) -> u64 {
        self.mempool_count.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use super::super::super::tx_parser::{parse_binary_tx, parse_serialized_tx, ParsedTx, ParsedTxIn, ParsedTxOut};
    use super::super::super::types::{MempoolEntry, UtxoEntry};
    use super::super::super::BlockScanner;

    #[test]
    fn test_tx_parser_rejects_oom_and_varint_overflow() {
        // Pipe format claiming huge vin_count without payload fields must fail before Vec::with_capacity
        assert!(parse_serialized_tx("tx123|0|1000000000000|1|in0|0|sig|pk|0|10|spk").is_none());
        assert!(parse_serialized_tx("tx123|0|1|1000000000000|in0|0|sig|pk|0|10|spk").is_none());

        // Binary format with version=1, vin_count=1, prev_txid(32), vout(4), script_len=u64::MAX
        let mut bad = vec![1, 0, 0, 0, 1];
        bad.extend_from_slice(&[0x44; 32]);
        bad.extend_from_slice(&[0; 4]);
        bad.push(0xff);
        bad.extend_from_slice(&u64::MAX.to_le_bytes());
        assert!(parse_binary_tx(&bad).is_none());
    }

    #[tokio::test]
    async fn test_vault_mempool_dos_and_case_insensitive_prune() {
        let p2p = Arc::new(crate::tru_p2p::TruP2PNode::new(vec![]));
        let orderbook = Arc::new(crate::swap::Orderbook::new());
        let scanner = BlockScanner::new(p2p, orderbook);
        let prev = "aa".repeat(32);
        let op = format!("{}:0", prev);
        scanner.vault_utxos.write().await.insert(
            op.clone(),
            UtxoEntry {
                txid: prev.clone(),
                vout: 0,
                amount_atoms: 500_000_000,
                amount_tru: 5.0,
                block_height: 10,
                script_pubkey: "76a9140088ac".to_string(),
            },
        );
        scanner.vault_balance_atoms.store(500_000_000, std::sync::atomic::Ordering::Relaxed);

        let fake_unsigned = ParsedTx {
            txid: "11".repeat(32),
            is_coinbase: false,
            version: 1,
            lock_time: 0,
            inputs: vec![ParsedTxIn { prev_txid: prev.to_uppercase(), prev_vout: 0, script_sig: "deadbeef".to_string(), pub_key: String::new(), sequence: u32::MAX }],
            outputs: vec![ParsedTxOut { vout: 0, amount_atoms: 100, script_pubkey: "51".to_string() }],
            token_metadata: None,
        };
        assert!(!scanner.track_vault_mempool_spends(&fake_unsigned).await);
        assert_eq!(scanner.vault_balance_atoms.load(std::sync::atomic::Ordering::Relaxed), 500_000_000);

        let valid_signed = ParsedTx {
            txid: "22".repeat(32),
            is_coinbase: false,
            version: 1,
            lock_time: 0,
            inputs: vec![ParsedTxIn { prev_txid: prev.to_uppercase(), prev_vout: 0, script_sig: "ab".repeat(35), pub_key: String::new(), sequence: u32::MAX }],
            outputs: vec![ParsedTxOut { vout: 0, amount_atoms: 100, script_pubkey: "51".to_string() }],
            token_metadata: None,
        };
        assert!(scanner.track_vault_mempool_spends(&valid_signed).await);
        assert_eq!(scanner.vault_balance_atoms.load(std::sync::atomic::Ordering::Relaxed), 0);

        // Expired mempool entry with mixed-case txid must evict case-insensitively from vault_mempool_utxos
        let expired_tx = "AbCd".repeat(16);
        scanner.vault_mempool_utxos.write().await.insert(
            format!("{}:0", expired_tx),
            UtxoEntry { txid: expired_tx.clone(), vout: 0, amount_atoms: 100, amount_tru: 0.000001, block_height: 0, script_pubkey: "51".to_string() },
        );
        scanner.mempool.write().await.insert(
            expired_tx.to_lowercase(),
            MempoolEntry {
                txid: expired_tx.to_lowercase(),
                first_seen_sec: 1,
                size_bytes: 100,
                inputs_count: 1,
                outputs_count: 1,
                total_out_atoms: 100,
                total_out_tru: 0.000001,
                target_amount_atoms: 100,
                target_amount_tru: 0.000001,
                change_amount_atoms: 0,
                change_amount_tru: 0.0,
                is_vault_related: true,
                is_htlc: false,
                is_evolve: false,
                fee_atoms: 100,
                fee_tru: 0.000001,
                htlc_hash160: None,
                htlc_timelock: None,
                outputs: vec![],
                spent_inputs: vec![],
                inputs_verified: true,
            },
        );
        scanner.prune_mempool().await;
        assert!(scanner.vault_mempool_utxos.read().await.is_empty());

        // With vault_spk set to real P2PKH, fake un-signed script_sig (even >= 40 hex chars) cannot freeze vault balance
        let kp = crate::core::keys::generate_keypair();
        let spk_hex = crate::core::script::tru_address_to_spk(&kp.address).unwrap();
        let spk_bytes = hex::decode(&spk_hex).unwrap();
        scanner.set_vault_address(&kp.address).await;
        let real_op = format!("{}:0", "cc".repeat(32));
        scanner.vault_utxos.write().await.insert(
            real_op.clone(),
            UtxoEntry {
                txid: "cc".repeat(32),
                vout: 0,
                amount_atoms: 300_000_000,
                amount_tru: 3.0,
                block_height: 12,
                script_pubkey: spk_hex.clone(),
            },
        );
        scanner.vault_balance_atoms.store(300_000_000, std::sync::atomic::Ordering::Relaxed);

        let fake_attack = ParsedTx {
            txid: "33".repeat(32),
            is_coinbase: false,
            version: 1,
            lock_time: 0,
            inputs: vec![ParsedTxIn { prev_txid: "cc".repeat(32), prev_vout: 0, script_sig: "ab".repeat(35), pub_key: String::new(), sequence: u32::MAX }],
            outputs: vec![ParsedTxOut { vout: 0, amount_atoms: 1000, script_pubkey: spk_hex }],
            token_metadata: None,
        };
        assert!(!scanner.track_vault_mempool_spends(&fake_attack).await);
        assert_eq!(scanner.vault_balance_atoms.load(std::sync::atomic::Ordering::Relaxed), 300_000_000);

        let mut real_tx = crate::core::transaction::RawTransaction {
            version: 1,
            inputs: vec![crate::core::transaction::TxInput {
                txid: "cc".repeat(32), vout: 0, script_sig: vec![], sequence: u32::MAX, pub_key: vec![],
            }],
            outputs: vec![crate::core::transaction::TxOutput {
                amount_atoms: 299_000_000, script_pubkey: spk_bytes.clone(),
            }],
            lock_time: 0,
            token_metadata: None,
        };
        real_tx.sign_p2pkh_input(0, &spk_bytes, &kp.priv_key, &kp.pub_key).unwrap();
        let signed_parsed = ParsedTx {
            txid: real_tx.compute_txid(),
            is_coinbase: false,
            version: 1,
            lock_time: 0,
            inputs: vec![ParsedTxIn {
                prev_txid: "cc".repeat(32),
                prev_vout: 0,
                script_sig: hex::encode(&real_tx.inputs[0].script_sig),
                pub_key: String::new(),
                sequence: u32::MAX,
            }],
            outputs: vec![ParsedTxOut {
                vout: 0,
                amount_atoms: 299_000_000,
                script_pubkey: hex::encode(&spk_bytes),
            }],
            token_metadata: None,
        };
        assert!(scanner.track_vault_mempool_spends(&signed_parsed).await);
        assert_eq!(scanner.vault_balance_atoms.load(std::sync::atomic::Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn test_mark_spent_outpoints_preserves_utxo_and_verified_mempool_filters_forged() {
        let p2p = Arc::new(crate::tru_p2p::TruP2PNode::new(vec![]));
        let orderbook = Arc::new(crate::swap::Orderbook::new());
        let scanner = BlockScanner::new(p2p, orderbook);

        let kp = crate::core::keys::generate_keypair();
        let spk_hex = crate::core::script::tru_address_to_spk(&kp.address).unwrap();
        let spk_bytes = hex::decode(&spk_hex).unwrap();
        scanner.set_vault_address(&kp.address).await;

        let prev = "dd".repeat(32);
        let prev_op = format!("{}:0", prev);
        scanner.vault_utxos.write().await.insert(
            prev_op.clone(),
            UtxoEntry {
                txid: prev.clone(),
                vout: 0,
                amount_atoms: 400_000_000,
                amount_tru: 4.0,
                block_height: 15,
                script_pubkey: spk_hex.clone(),
            },
        );
        scanner.vault_balance_atoms.store(400_000_000, std::sync::atomic::Ordering::Relaxed);

        // Local broadcast lock marks the outpoint in vault_mempool_spends without erasing vault_utxos
        scanner.mark_spent_outpoints(std::slice::from_ref(&prev_op)).await;
        assert!(scanner.vault_utxos.read().await.contains_key(&prev_op));
        assert!(scanner.get_vault_spendable_utxos().await.is_empty());
        assert!(scanner.get_spendable_utxos_for_address(&kp.address).await.is_empty());

        // Forged mempool tx spending the locked UTXO with invalid script_sig must NOT be verified
        let forged_tx = crate::core::transaction::RawTransaction {
            version: 1,
            inputs: vec![crate::core::transaction::TxInput {
                txid: prev.clone(),
                vout: 0,
                script_sig: vec![0x00],
                sequence: u32::MAX,
                pub_key: vec![],
            }],
            outputs: vec![crate::core::transaction::TxOutput {
                amount_atoms: 1_000,
                script_pubkey: spk_bytes.clone(),
            }],
            lock_time: 0,
            token_metadata: None,
        };
        let forged_raw = forged_tx.serialize_binary();
        scanner.add_mempool_tx(&forged_tx.compute_txid(), &forged_raw).await;
        assert!(
            scanner.get_verified_mempool().await.is_empty(),
            "forged mempool tx must be excluded from get_verified_mempool"
        );

        // Signed real tx echoed via P2P must verify against the preserved vault_utxo
        let mut real_tx = crate::core::transaction::RawTransaction {
            version: 1,
            inputs: vec![crate::core::transaction::TxInput {
                txid: prev.clone(),
                vout: 0,
                script_sig: vec![],
                sequence: u32::MAX,
                pub_key: vec![],
            }],
            outputs: vec![crate::core::transaction::TxOutput {
                amount_atoms: 399_000_000,
                script_pubkey: spk_bytes,
            }],
            lock_time: 0,
            token_metadata: None,
        };
        real_tx
            .sign_p2pkh_input(0, &hex::decode(&spk_hex).unwrap(), &kp.priv_key, &kp.pub_key)
            .unwrap();
        let real_txid = real_tx.compute_txid();
        scanner.add_mempool_tx(&real_txid, &real_tx.serialize_binary()).await;
        let verified = scanner.get_verified_mempool().await;
        assert!(
            verified.iter().any(|e| e.txid.eq_ignore_ascii_case(&real_txid)),
            "signed echo tx should appear in get_verified_mempool"
        );
    }
}

