use std::sync::atomic::Ordering;
use std::time::{SystemTime, UNIX_EPOCH};
use tracing::{debug, info};

use super::super::tx_parser::{inspect_htlc_script, parse_any_tx};
use super::super::types::{MempoolEntry, MempoolOutput, UtxoEntry};
use super::super::BlockScanner;

const MAX_MEMPOOL_RAW_BYTES: usize = 1_048_576;
const MAX_MEMPOOL_ENTRIES: usize = 5_000;

impl BlockScanner {
    /// Ingests an unconfirmed transaction from the P2P wire into the live mempool
    pub async fn add_mempool_tx(&self, claimed_txid: &str, raw: &[u8]) {
        if raw.is_empty() || raw.len() > MAX_MEMPOOL_RAW_BYTES {
            return;
        }
        let now_sec = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let target_spk = self.vault_spk.read().await.clone();

        if let Some(parsed) = parse_any_tx(raw) {
            if parsed.is_coinbase || parsed.inputs.is_empty() || parsed.outputs.is_empty() {
                return;
            }
            let clean_claimed = crate::core::strip_0x_prefix(claimed_txid);
            if !clean_claimed.is_empty() && !clean_claimed.eq_ignore_ascii_case(&parsed.txid) {
                debug!("[TRU-MEMPOOL] Rejecting spoofed wire txid {} (computed: {})", clean_claimed, parsed.txid);
                return;
            }
            let txid = parsed.txid.clone();
            let tx_lower = txid.to_lowercase();

            // 1. Do not ingest if already confirmed in tx_cache
            if let Some(h) = self.tx_cache.read().await.get(&tx_lower).and_then(|e| e.block_height) {
                debug!("[TRU-MEMPOOL] Rejecting tx {} - already confirmed in block #{}", txid, h);
                return;
            }

            // 2. Do not ingest if already present in any block in block_cache
            for blk in self.block_cache.read().await.values() {
                if blk.txids.iter().any(|t| t.eq_ignore_ascii_case(&tx_lower)) {
                    debug!("[TRU-MEMPOOL] Rejecting tx {} - already confirmed in block_cache #{}", txid, blk.height);
                    return;
                }
            }

            // 2b. Verify ECDSA signatures on any input spending a known confirmed P2PKH UTXO
            // or a verified unconfirmed mempool parent BEFORE mutating self.mempool
            // (canonical lock order: vault_utxos -> address_utxos -> all_swaps -> tx_cache -> mempool).
            let current_mtp = self.get_median_time_past().await;
            let (fee_atoms, inputs_verified) = {
                let v_utxos = self.vault_utxos.read().await;
                let addr_utxos = self.address_utxos.read().await;
                let swaps = self.all_swaps.read().await;
                let cache = self.tx_cache.read().await;
                let mem_ro = self.mempool.read().await;

                let mut seen_input_ops = std::collections::HashSet::with_capacity(parsed.inputs.len());
                let mut sum_in = 0u64;
                let mut all_found = !parsed.inputs.is_empty();
                let mut all_verified = !parsed.inputs.is_empty();
                for (idx, inp) in parsed.inputs.iter().enumerate() {
                    let prev_lower = inp.prev_txid.to_lowercase();
                    let op_lower = format!("{}:{}", prev_lower, inp.prev_vout);
                    if !seen_input_ops.insert(op_lower.clone()) {
                        debug!(
                            "[TRU-MEMPOOL] Rejecting invalid tx {} with duplicate input {}",
                            txid, op_lower
                        );
                        return;
                    }
                    let op_raw = format!("{}:{}", inp.prev_txid, inp.prev_vout);

                    let p2pkh_from_spk = |spk_hex: &str| -> Option<(Vec<u8>, [u8; 20])> {
                        let raw_spk = hex::decode(spk_hex.trim()).ok()?;
                        if raw_spk.len() == 25
                            && raw_spk[0] == 0x76
                            && raw_spk[1] == 0xa9
                            && raw_spk[2] == 0x14
                            && raw_spk[23] == 0x88
                            && raw_spk[24] == 0xac
                        {
                            let mut pkh = [0u8; 20];
                            pkh.copy_from_slice(&raw_spk[3..23]);
                            Some((raw_spk, pkh))
                        } else {
                            None
                        }
                    };

                    if let Some((owner_addr, amt)) = addr_utxos.get(&op_lower).or_else(|| addr_utxos.get(&op_raw)) {
                        if let Some(pkh) = crate::core::keys::tru_address_to_pkh(owner_addr) {
                            let mut spk = Vec::with_capacity(25);
                            spk.extend_from_slice(&[0x76, 0xa9, 0x14]);
                            spk.extend_from_slice(&pkh);
                            spk.extend_from_slice(&[0x88, 0xac]);
                            if !super::ingest_helpers::verify_vault_p2pkh_input(
                                &parsed,
                                idx,
                                &inp.script_sig,
                                &spk,
                                &pkh,
                            ) {
                                debug!(
                                    "[TRU-MEMPOOL] Rejecting unauthenticated tx {} attempting unsigned spend of confirmed UTXO {}",
                                    txid, op_lower
                                );
                                return;
                            }
                        } else {
                            // Non-P2PKH UTXOs (e.g. WOTS+ quantum descriptors) cannot be treated as P2PKH-verified.
                            all_verified = false;
                        }
                        sum_in = sum_in.saturating_add(*amt);
                        continue;
                    }
                    if let Some(u) = v_utxos.get(&op_lower).or_else(|| v_utxos.get(&op_raw)) {
                        if let Some((spk_bytes, pkh)) = p2pkh_from_spk(&u.script_pubkey) {
                            if !super::ingest_helpers::verify_vault_p2pkh_input(
                                &parsed,
                                idx,
                                &inp.script_sig,
                                &spk_bytes,
                                &pkh,
                            ) {
                                debug!(
                                    "[TRU-MEMPOOL] Rejecting unauthenticated tx {} attempting unsigned spend of vault UTXO {}",
                                    txid, op_lower
                                );
                                return;
                            }
                        } else {
                            all_verified = false;
                        }
                        sum_in = sum_in.saturating_add(u.amount_atoms);
                        continue;
                    }
                    if let Some(sw) = swaps.get(&op_lower).or_else(|| swaps.get(&op_raw)).filter(|s| !s.is_spent) {
                        if inp.script_sig.trim().is_empty() {
                            debug!(
                                "[TRU-MEMPOOL] Rejecting tx {} attempting empty-scriptSig spend of HTLC {}",
                                txid, op_lower
                            );
                            return;
                        }
                        if !super::ingest_helpers::verify_htlc_spend_input(
                            &parsed,
                            idx,
                            &inp.script_sig,
                            &sw.raw_script,
                            current_mtp.min(u32::MAX as u64) as u32,
                        ) {
                            all_verified = false;
                        }
                        sum_in = sum_in.saturating_add(sw.amount_atoms);
                        continue;
                    }
                    // Only trust unconfirmed parents that are themselves verified in mempool
                    // (blocks fabricated parent -> 5,000 child eviction DoS and fake balance injection).
                    let parent_is_verified = mem_ro
                        .get(&prev_lower)
                        .map(|m| m.inputs_verified)
                        .unwrap_or(false);
                    if parent_is_verified {
                        if let Some(prev) = cache.get(&prev_lower).filter(|p| p.block_height.is_none()) {
                            if let Some(out) = prev.outputs.get(inp.prev_vout as usize) {
                                if let Some((spk_bytes, pkh)) = p2pkh_from_spk(&out.script_pubkey) {
                                    if !super::ingest_helpers::verify_vault_p2pkh_input(
                                        &parsed,
                                        idx,
                                        &inp.script_sig,
                                        &spk_bytes,
                                        &pkh,
                                    ) {
                                        debug!(
                                            "[TRU-MEMPOOL] Rejecting unauthenticated tx {} spending verified mempool parent {}",
                                            txid, op_lower
                                        );
                                        return;
                                    }
                                } else {
                                    all_verified = false;
                                }
                                sum_in = sum_in.saturating_add(out.amount_atoms);
                                continue;
                            }
                        }
                    }
                    all_found = false;
                    all_verified = false;
                }
                let mut total_out_check = 0u64;
                for out in &parsed.outputs {
                    let Some(sum) = total_out_check.checked_add(out.amount_atoms) else {
                        debug!("[TRU-MEMPOOL] Rejecting tx {} - output sum u64 overflow", txid);
                        return;
                    };
                    total_out_check = sum;
                }
                let computed_fee = if all_found && all_verified && sum_in >= total_out_check {
                    sum_in - total_out_check
                } else {
                    0
                };
                (computed_fee, all_verified && sum_in >= total_out_check)
            };

            let mut is_vault_related = false;
            let mut is_htlc = false;
            let mut htlc_hash160 = None;
            let mut htlc_timelock = None;
            let mut htlc_lock_candidates = Vec::new();

            let mut mempool_outputs = Vec::new();
            let mut total_out_atoms = 0u64;

            for out in &parsed.outputs {
                total_out_atoms = match total_out_atoms.checked_add(out.amount_atoms) {
                    Some(sum) => sum,
                    None => {
                        debug!("[TRU-MEMPOOL] Rejecting tx {} - output sum u64 overflow", txid);
                        return;
                    }
                };
                let mut out_is_vault = false;
                let mut out_is_htlc = false;

                if let Some(ref my_spk) = target_spk {
                    if out.script_pubkey.eq_ignore_ascii_case(my_spk) {
                        out_is_vault = true;
                        is_vault_related = true;
                    }
                }

                if out.amount_atoms > 0 {
                    if let Some((h160, tl)) = inspect_htlc_script(&out.script_pubkey) {
                        out_is_htlc = true;
                        is_htlc = true;
                        let h160_hex = hex::encode(h160);
                        htlc_hash160 = Some(h160_hex.clone());
                        htlc_timelock = Some(tl);
                        htlc_lock_candidates.push(h160_hex);
                    }
                }

                let address = crate::relay::utxo_guard::script_pubkey_to_tru_address(&out.script_pubkey);
                let is_quantum = address.as_ref().map(|a| a.starts_with("truq1:")).unwrap_or(false);

                mempool_outputs.push(MempoolOutput {
                    vout: out.vout,
                    amount_atoms: out.amount_atoms,
                    amount_tru: crate::core::units::atoms_to_tru(out.amount_atoms),
                    script_pubkey: out.script_pubkey.clone(),
                    address,
                    is_vault: out_is_vault,
                    is_htlc: out_is_htlc,
                    is_quantum,
                });
            }

            // Compute fee & spent inputs BEFORE validating RBF conflicts and mutating vault state
            let is_evolve = parsed.outputs.iter().any(|o| {
                let spk = o.script_pubkey.to_lowercase();
                spk.starts_with("6a")
                    && (spk.contains("5452555f45564f4c5645")
                        || spk.contains("5452555f544f4b454e5f45564f4c5645"))
            });

            let (target_atoms, change_atoms) = if is_evolve {
                (0, total_out_atoms)
            } else if is_htlc {
                let htlc_out = mempool_outputs
                    .iter()
                    .find(|o| o.is_htlc)
                    .map(|o| o.amount_atoms)
                    .unwrap_or(total_out_atoms);
                (htlc_out, total_out_atoms.saturating_sub(htlc_out))
            } else if is_vault_related {
                if let Some(vault_out) = mempool_outputs.iter().find(|o| o.is_vault) {
                    (vault_out.amount_atoms, total_out_atoms.saturating_sub(vault_out.amount_atoms))
                } else if mempool_outputs.len() > 1 {
                    (mempool_outputs[0].amount_atoms, mempool_outputs[1].amount_atoms)
                } else {
                    (total_out_atoms, 0)
                }
            } else if mempool_outputs.len() >= 2 {
                (mempool_outputs[0].amount_atoms, mempool_outputs[1].amount_atoms)
            } else {
                (total_out_atoms, 0)
            };

            let fee_tru = crate::core::units::atoms_to_tru(fee_atoms);

            let spent_inputs: Vec<String> = parsed
                .inputs
                .iter()
                .map(|inp| format!("{}:{}", inp.prev_txid.to_lowercase(), inp.prev_vout))
                .collect();

            let entry = MempoolEntry {
                txid: txid.clone(),
                first_seen_sec: now_sec,
                size_bytes: raw.len(),
                inputs_count: parsed.inputs.len(),
                outputs_count: parsed.outputs.len(),
                total_out_atoms,
                total_out_tru: if is_evolve {
                    0.0
                } else {
                    crate::core::units::atoms_to_tru(total_out_atoms)
                },
                target_amount_atoms: target_atoms,
                target_amount_tru: crate::core::units::atoms_to_tru(target_atoms),
                change_amount_atoms: change_atoms,
                change_amount_tru: crate::core::units::atoms_to_tru(change_atoms),
                is_vault_related,
                is_htlc,
                is_evolve,
                fee_atoms,
                fee_tru,
                htlc_hash160,
                htlc_timelock,
                outputs: mempool_outputs,
                spent_inputs: spent_inputs.clone(),
                inputs_verified,
            };

            // Extract any revealed HTLC preimage secret BEFORE RBF conflict checks so a competing
            // higher-fee conflict tx can never suppress 0-conf HTLC claim preimage observation.
            self.track_htlc_mempool_claims(&parsed).await;

            let spent_set: std::collections::HashSet<&str> =
                spent_inputs.iter().map(String::as_str).collect();
            let mut mempool = self.mempool.write().await;
            if mempool.contains_key(&txid) {
                return;
            }
            let mut replaced_txids = Vec::new();
            for (existing_txid, existing_entry) in mempool.iter() {
                if existing_txid != &txid {
                    let has_conflict = existing_entry
                        .spent_inputs
                        .iter()
                        .any(|inp| spent_set.contains(inp.as_str()));
                    if has_conflict {
                        if existing_entry.is_htlc && (!is_htlc || existing_entry.htlc_hash160 != entry.htlc_hash160) {
                            debug!("[TRU-MEMPOOL] Rejecting tx {} - conflict with active HTLC lock {}", txid, existing_txid);
                            return;
                        }
                        if existing_entry.inputs_verified && !inputs_verified {
                            debug!("[TRU-MEMPOOL] Rejecting unverified tx {} conflicting with verified tx {}", txid, existing_txid);
                            return;
                        }
                        let old_fee_atoms = if existing_entry.fee_atoms > 0 {
                            existing_entry.fee_atoms
                        } else {
                            crate::core::units::tru_to_atoms(existing_entry.fee_tru).unwrap_or(0)
                        };
                        if fee_atoms <= old_fee_atoms {
                            debug!("[TRU-MEMPOOL] RBF rejected tx {} ({} atoms <= {} atoms of {})", txid, fee_atoms, old_fee_atoms, existing_txid);
                            return;
                        }
                        replaced_txids.push(existing_txid.clone());
                    }
                }
            }
            for old_txid in &replaced_txids {
                info!("[TRU-MEMPOOL] RBF: Replacing tx {} with higher fee tx {}", old_txid, txid);
                mempool.remove(old_txid);
            }
            if !replaced_txids.is_empty() {
                let cascaded = super::prune::evict_mempool_descendants(&mut mempool, &replaced_txids);
                replaced_txids.extend(cascaded);
            }
            while mempool.len() >= MAX_MEMPOOL_ENTRIES {
                let Some((victim_id, victim_verified, victim_fee)) = mempool
                    .iter()
                    .min_by_key(|(_, e)| (e.inputs_verified, e.fee_atoms, e.first_seen_sec))
                    .map(|(k, e)| (k.clone(), e.inputs_verified, e.fee_atoms))
                else {
                    break;
                };
                if (!inputs_verified && victim_verified) || (inputs_verified == victim_verified && fee_atoms < victim_fee) {
                    debug!("[TRU-MEMPOOL] Mempool full ({}); rejecting lower-priority tx {}", mempool.len(), txid);
                    return;
                }
                mempool.remove(&victim_id);
                let mut evicted_batch = vec![victim_id];
                let cascaded = super::prune::evict_mempool_descendants(&mut mempool, &evicted_batch);
                evicted_batch.extend(cascaded);
                replaced_txids.extend(evicted_batch);
            }
            mempool.insert(txid.clone(), entry.clone());
            let mempool_len = mempool.len();
            self.mempool_count.store(mempool_len as u64, Ordering::Relaxed);
            drop(mempool);

            for old_txid in &replaced_txids {
                self.tx_cache.write().await.remove(&old_txid.to_lowercase());
                self.vault_mempool_spends
                    .write()
                    .await
                    .retain(|_, sp_txid| !sp_txid.eq_ignore_ascii_case(old_txid));
                self.vault_mempool_utxos.write().await.retain(|op, _| {
                    !op.split(':').next().unwrap_or("").eq_ignore_ascii_case(old_txid)
                });
            }

            let mut final_entry = entry;
            if target_spk.is_some() && self.track_vault_mempool_spends(&parsed).await {
                is_vault_related = true;
                final_entry.is_vault_related = true;
                if let Some(m) = self.mempool.write().await.get_mut(&txid) {
                    m.is_vault_related = true;
                }
            }
            // Only credit vault_mempool_utxos when all transaction inputs were verified against
            // confirmed UTXOs or verified mempool ancestors (prevents remote fake balance injection).
            if inputs_verified {
                for out in &final_entry.outputs {
                    if out.is_vault {
                        let utxo_entry = UtxoEntry {
                            txid: txid.clone(),
                            vout: out.vout,
                            amount_atoms: out.amount_atoms,
                            amount_tru: out.amount_tru,
                            block_height: 0,
                            script_pubkey: out.script_pubkey.clone(),
                        };
                        self.vault_mempool_utxos
                            .write()
                            .await
                            .insert(format!("{}:{}", txid, out.vout), utxo_entry);
                    }
                }
            }
            // Only observe unconfirmed HTLC candidates in logs; never mutate orderbook.tru_lock_txs
            // from unauthenticated 0-conf P2P TxProto payloads (blocks TruLock swap creation DoS).
            let _ = &htlc_lock_candidates;

            // Populate tx_cache with mempool entry
            self.cache_mempool_tx(&txid, &parsed, &final_entry, is_evolve, htlc_timelock, now_sec).await;

            info!(
                "[TRU-MEMPOOL] Added in-flight tx: {} (Net: {:.4} TRU, Total: {:.4} TRU, {} in / {} out, vault: {}, htlc: {}) [Total in Mempool: {}]",
                txid,
                crate::core::units::atoms_to_tru(target_atoms),
                crate::core::units::atoms_to_tru(total_out_atoms),
                parsed.inputs.len(),
                parsed.outputs.len(),
                is_vault_related,
                is_htlc,
                mempool_len
            );
        }
    }
}

