use tracing::{debug, info};

use super::super::tx_parser::ParsedTx;
use super::super::types::{
    CachedTruTx, CachedTruTxIn, CachedTruTxOut, MempoolEntry,
};
use super::super::BlockScanner;

fn build_sighash(
    parsed: &ParsedTx,
    input_idx: usize,
    spk_bytes: &[u8],
) -> Option<[u8; 32]> {
    let raw_in = parsed
        .inputs
        .iter()
        .map(|i| crate::core::transaction::TxInput {
            txid: i.prev_txid.clone(),
            vout: i.prev_vout,
            script_sig: vec![],
            sequence: i.sequence,
            pub_key: vec![],
        })
        .collect();
    let raw_out = parsed
        .outputs
        .iter()
        .map(|o| {
            Some(crate::core::transaction::TxOutput {
                amount_atoms: o.amount_atoms,
                script_pubkey: hex::decode(o.script_pubkey.trim()).ok()?,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    let rtx = crate::core::transaction::RawTransaction {
        version: parsed.version.max(1) as u32,
        inputs: raw_in,
        outputs: raw_out,
        lock_time: parsed.lock_time,
        token_metadata: parsed.token_metadata.clone(),
    };
    Some(rtx.get_sighash(input_idx, spk_bytes))
}

fn verify_ecdsa_sighash_all(
    parsed: &ParsedTx,
    input_idx: usize,
    spk_bytes: &[u8],
    sig_with_hashtype: &[u8],
    pubkey_bytes: &[u8],
) -> bool {
    if sig_with_hashtype.len() < 9 || *sig_with_hashtype.last().unwrap_or(&0) != 0x01 {
        return false;
    }
    let der_sig = &sig_with_hashtype[..sig_with_hashtype.len() - 1];
    let Ok(vk) = k256::ecdsa::VerifyingKey::from_sec1_bytes(pubkey_bytes) else {
        return false;
    };
    let Ok(sig) = k256::ecdsa::Signature::from_der(der_sig) else {
        return false;
    };
    let Some(sighash) = build_sighash(parsed, input_idx, spk_bytes) else {
        return false;
    };
    use k256::ecdsa::signature::hazmat::PrehashVerifier;
    vk.verify_prehash(&sighash, &sig).is_ok()
}

pub(crate) fn verify_vault_p2pkh_input(
    parsed: &ParsedTx,
    input_idx: usize,
    script_sig_hex: &str,
    spk_bytes: &[u8],
    expected_pkh: &[u8; 20],
) -> bool {
    let Ok(sig_script) = hex::decode(script_sig_hex.trim()) else {
        return false;
    };
    if sig_script.len() < 42 {
        return false;
    }
    let sig_len = sig_script[0] as usize;
    if sig_len < 9 || 1 + sig_len + 1 >= sig_script.len() {
        return false;
    }
    let sig_with_hashtype = &sig_script[1..1 + sig_len];
    let pk_push_pos = 1 + sig_len;
    let pk_len = sig_script[pk_push_pos] as usize;
    if (pk_len != 33 && pk_len != 65) || pk_push_pos + 1 + pk_len != sig_script.len() {
        return false;
    }
    let pubkey_bytes = &sig_script[pk_push_pos + 1..pk_push_pos + 1 + pk_len];
    if &crate::core::keys::hash160(pubkey_bytes) != expected_pkh {
        return false;
    }
    verify_ecdsa_sighash_all(parsed, input_idx, spk_bytes, sig_with_hashtype, pubkey_bytes)
}

/// Cryptographically verifies canonical TRU HTLC claim (`<sig> <secret32> OP_1`) or CLTV-matured
/// refund (`<sig> OP_0`) input signatures before marking an unconfirmed HTLC spend as `inputs_verified`.
pub(crate) fn verify_htlc_spend_input(
    parsed: &ParsedTx,
    input_idx: usize,
    script_sig_hex: &str,
    htlc_raw_script_hex: &str,
    current_mtp: u32,
) -> bool {
    let Ok(htlc_spk) = hex::decode(htlc_raw_script_hex.trim()) else {
        return false;
    };
    let Some(htlc) = crate::core::script::inspect_canonical_htlc_script(&htlc_spk) else {
        return false;
    };
    let Ok(sig_script) = hex::decode(script_sig_hex.trim()) else {
        return false;
    };
    if sig_script.len() < 11 {
        return false;
    }
    let sig_len = sig_script[0] as usize;
    let after_sig = 1 + sig_len;
    if sig_len < 9 || after_sig >= sig_script.len() {
        return false;
    }
    let sig_with_hashtype = &sig_script[1..after_sig];

    // Refund branch: <sig_len><sig_with_0x01><OP_0 (0x00)>
    // Enforce TRU-Core OP_CLTV rules: unix-timestamp timelock (>= 500_000_000),
    // non-final sequence, tx lock_time >= htlc.timelock, and parent MTP >= htlc.timelock.
    if sig_script.len() == after_sig + 1 && sig_script[after_sig] == 0x00 {
        let Some(inp) = parsed.inputs.get(input_idx) else {
            return false;
        };
        if htlc.timelock < 500_000_000
            || parsed.lock_time < htlc.timelock
            || inp.sequence == u32::MAX
            || current_mtp < htlc.timelock
        {
            return false;
        }
        return verify_ecdsa_sighash_all(
            parsed,
            input_idx,
            &htlc_spk,
            sig_with_hashtype,
            &htlc.refund_pubkey,
        );
    }

    // Claim branch: <sig_len><sig_with_0x01><0x20><secret32><OP_1 (0x51)>
    if sig_script.len() == after_sig + 34
        && sig_script[after_sig] == 0x20
        && sig_script[after_sig + 33] == 0x51
    {
        let secret = &sig_script[after_sig + 1..after_sig + 33];
        if secret.iter().all(|&b| b == 0) || crate::core::keys::hash160(secret) != htlc.hash160 {
            return false;
        }
        return verify_ecdsa_sighash_all(
            parsed,
            input_idx,
            &htlc_spk,
            sig_with_hashtype,
            &htlc.claim_pubkey,
        );
    }

    false
}

impl BlockScanner {
    pub(crate) async fn track_vault_mempool_spends(&self, parsed: &ParsedTx) -> bool {
        let mut is_vault_related = false;
        let p2pkh_target = {
            let spk_guard = self.vault_spk.read().await;
            spk_guard.as_deref().and_then(|s| {
                let raw = hex::decode(s.trim()).ok()?;
                if raw.len() == 25 && raw[0] == 0x76 && raw[1] == 0xa9 && raw[2] == 0x14 && raw[23] == 0x88 && raw[24] == 0xac {
                    let mut pkh = [0u8; 20];
                    pkh.copy_from_slice(&raw[3..23]);
                    Some((raw, pkh))
                } else {
                    None
                }
            })
        };
        let mut spent_ops = Vec::new();
        for (idx, inp) in parsed.inputs.iter().enumerate() {
            // Require plausible unlocking script length (>= 20 bytes / 40 hex chars)
            if inp.script_sig.trim().len() < 40 {
                continue;
            }
            if let Some((ref spk_bytes, ref pkh)) = p2pkh_target {
                if !verify_vault_p2pkh_input(parsed, idx, &inp.script_sig, spk_bytes, pkh) {
                    continue;
                }
            }
            let lower = format!("{}:{}", inp.prev_txid.to_lowercase(), inp.prev_vout);
            let raw = format!("{}:{}", inp.prev_txid, inp.prev_vout);
            if raw != lower {
                spent_ops.push(raw);
            }
            spent_ops.push(lower);
        }
        if spent_ops.is_empty() {
            return false;
        }
        {
            let vault_utxos = self.vault_utxos.read().await;
            let mut mem_spends = self.vault_mempool_spends.write().await;
            for op in &spent_ops {
                if vault_utxos.contains_key(op) {
                    mem_spends.insert(op.clone(), parsed.txid.clone());
                    is_vault_related = true;
                }
            }
        }
        self.refresh_mature_vault_balance(0).await;
        {
            let mut mempool_utxos = self.vault_mempool_utxos.write().await;
            for op in &spent_ops {
                if mempool_utxos.remove(op).is_some() {
                    is_vault_related = true;
                }
            }
        }
        is_vault_related
    }

    pub(crate) async fn track_htlc_mempool_claims(&self, parsed: &ParsedTx) {
        let mut unspent_by_hash: Option<std::collections::HashMap<String, (String, String)>> = None;
        for in_tx in &parsed.inputs {
            if in_tx.script_sig.trim().is_empty() {
                continue;
            }
            let prev_id = format!("{}:{}", in_tx.prev_txid, in_tx.prev_vout);
            let prev_id_lower =
                format!("{}:{}", in_tx.prev_txid.to_lowercase(), in_tx.prev_vout);

            let direct_swap = {
                let swaps = self.all_swaps.read().await;
                swaps
                    .get(&prev_id)
                    .or_else(|| swaps.get(&prev_id_lower))
                    .map(|s| (s.hash160_hex.clone(), prev_id.clone()))
            };

            let matched: Option<(String, String, String)> = if let Some((h160_hex, target_k)) = direct_swap {
                crate::core::script::extract_htlc_secret_from_scriptsig(&in_tx.script_sig, &h160_hex)
                    .map(|sec_hex| (h160_hex, target_k, sec_hex))
            } else {
                // Evaluate script_sig ONCE per input and probe known unspent swap hashes in O(1)
                // to prevent O(inputs * N_unspent_htlcs * script_len) CPU amplification DoS.
                let map = match unspent_by_hash.as_ref() {
                    Some(m) => m,
                    None => {
                        let swaps = self.all_swaps.read().await;
                        let mut m = std::collections::HashMap::new();
                        for (k, s) in swaps.iter() {
                            if !s.is_spent {
                                m.entry(s.hash160_hex.to_lowercase())
                                    .or_insert_with(|| (s.hash160_hex.clone(), k.clone()));
                            }
                        }
                        unspent_by_hash.insert(m)
                    }
                };
                if map.is_empty() {
                    None
                } else {
                    crate::core::script::extract_htlc_secret_candidates_from_scriptsig(&in_tx.script_sig)
                        .into_iter()
                        .find_map(|(cand_h160, sec_hex)| {
                            map.get(&cand_h160)
                                .map(|(orig_h160, target_k)| (orig_h160.clone(), target_k.clone(), sec_hex))
                        })
                }
            };

            if let Some((h160_hex, target_k, sec_hex)) = matched {
                {
                    let mut swaps = self.all_swaps.write().await;
                    if let Some(existing) = swaps.get_mut(&target_k) {
                        existing.secret_hex = Some(sec_hex.clone());
                    }
                    for s in swaps.values_mut() {
                        if s.hash160_hex.eq_ignore_ascii_case(&h160_hex) {
                            s.secret_hex = Some(sec_hex.clone());
                        }
                    }
                }

                let sec_prefix = &sec_hex[..sec_hex.len().min(8)];
                info!(
                    "[TRU-MEMPOOL] Revealed preimage secret {}... extracted from 0-conf mempool claim of swap {} (hash160: {})",
                    sec_prefix, target_k, h160_hex
                );
                self.orderbook.register_secret(&h160_hex, &sec_hex).await;
            }
        }
    }

    pub(crate) async fn cache_mempool_tx(
        &self,
        txid: &str,
        parsed: &ParsedTx,
        entry: &MempoolEntry,
        is_evolve: bool,
        htlc_timelock: Option<u32>,
        now_sec: u64,
    ) {
        let mempool_inputs: Vec<CachedTruTxIn> = parsed
            .inputs
            .iter()
            .map(|in_tx| {
                let is_quantum = in_tx.script_sig.len() >= 2000;
                CachedTruTxIn {
                    prev_txid: in_tx.prev_txid.clone(),
                    prev_vout: in_tx.prev_vout,
                    script_sig: in_tx.script_sig.clone(),
                    is_coinbase: parsed.is_coinbase || in_tx.prev_txid.chars().all(|c| c == '0'),
                    is_quantum,
                }
            })
            .collect();

        let mut mem_has_quantum_out = false;
        let mempool_cached_outputs: Vec<CachedTruTxOut> = entry
            .outputs
            .iter()
            .map(|out| {
                let display_target = out
                    .address
                    .clone()
                    .unwrap_or_else(|| format!("{}:{}", txid, out.vout));
                if out.is_quantum {
                    mem_has_quantum_out = true;
                }
                CachedTruTxOut {
                    vout: out.vout,
                    amount_atoms: out.amount_atoms,
                    amount_tru: out.amount_tru,
                    script_pubkey: out.script_pubkey.clone(),
                    address: out.address.clone(),
                    display_target,
                    is_htlc: out.is_htlc,
                    is_vault: out.is_vault,
                    is_quantum: out.is_quantum,
                }
            })
            .collect();

        let is_mem_quantum =
            mem_has_quantum_out || mempool_inputs.iter().any(|i| i.is_quantum);
        let cached_mem_tx = CachedTruTx {
            txid: txid.to_string(),
            version: 1,
            lock_time: htlc_timelock.unwrap_or(0),
            is_coinbase: parsed.is_coinbase,
            is_quantum: is_mem_quantum,
            is_evolve,
            block_height: None,
            block_hash: None,
            confirmations: 0,
            timestamp: now_sec,
            inputs: mempool_inputs,
            outputs: mempool_cached_outputs,
        };

        let mut cache = self.tx_cache.write().await;
        let tx_key = txid.to_lowercase();
        if let Some(existing) = cache.get(&tx_key) {
            if existing.block_height.is_some() {
                debug!("[TRU-MEMPOOL] Preserving confirmed tx {} in tx_cache", txid);
            } else {
                cache.insert(tx_key, cached_mem_tx);
            }
        } else {
            let unconfirmed_count = cache.values().filter(|c| c.block_height.is_none()).count();
            if unconfirmed_count < 6_000 {
                cache.insert(tx_key, cached_mem_tx);
            }
        }
    }
}

