use super::super::pipeline::verify::PreparedOutputMeta;
use super::super::tx_parser::{inspect_htlc_script, ParsedTx};
use super::super::types::{BlockUndo, DiscoveredTruSwap, SwapStatus, UtxoEntry};
use super::state::BulkIndexerState;

pub fn process_bulk_outputs(
    state: &mut BulkIndexerState,
    parsed: &ParsedTx,
    target_spk: Option<&String>,
    block_height: u32,
    now_sec: u32,
    min_margin_hours: f64,
    undo: &mut Option<BlockUndo>,
) {
    process_bulk_outputs_with_meta(
        state,
        parsed,
        None,
        target_spk,
        block_height,
        now_sec,
        min_margin_hours,
        undo,
    );
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn process_bulk_outputs_with_meta(
    state: &mut BulkIndexerState,
    parsed: &ParsedTx,
    predecoded: Option<&[PreparedOutputMeta]>,
    target_spk: Option<&String>,
    block_height: u32,
    now_sec: u32,
    min_margin_hours: f64,
    undo: &mut Option<BlockUndo>,
) -> bool {
    let mut vault_changed = false;
    for (idx, out) in parsed.outputs.iter().enumerate() {
        if out.amount_atoms == 0 {
            continue;
        }
        let meta_opt = predecoded.and_then(|m| m.get(idx));
        let computed_addr;
        let addr_opt = match meta_opt {
            Some(m) => m.address.as_ref(),
            None => {
                computed_addr = crate::relay::utxo_guard::script_pubkey_to_tru_address(&out.script_pubkey);
                computed_addr.as_ref()
            }
        };
        if let Some(addr) = addr_opt {
            let utxo_id = format!("{}:{}", parsed.txid, out.vout);
            state
                .local_address_utxos
                .insert(utxo_id.clone(), (addr.clone(), out.amount_atoms));
            if let Some(ref mut u) = undo {
                u.address_utxos_added.push(utxo_id);
                u.address_received_deltas
                    .push((addr.clone(), out.amount_atoms));
            }
            let bal = state.local_address_balances.entry(addr.clone()).or_insert(0);
            *bal = bal.saturating_add(out.amount_atoms);
            let rec = state.local_address_received.entry(addr.clone()).or_insert(0);
            *rec = rec.saturating_add(out.amount_atoms);
            let list = state.local_address_tx_map.entry(addr.clone()).or_default();
            crate::tru_p2p::scanner::indexer_block::tx_cache::push_recent_unique_txid(
                list,
                &parsed.txid,
                Some(100),
            );
        }

        // Vault UTXO tracking
        if let Some(my_spk) = target_spk {
            if &out.script_pubkey == my_spk {
                let utxo_id = format!("{}:{}", parsed.txid, out.vout);
                let entry = UtxoEntry {
                    txid: parsed.txid.clone(),
                    vout: out.vout,
                    amount_atoms: out.amount_atoms,
                    amount_tru: crate::core::units::atoms_to_tru(out.amount_atoms),
                    block_height,
                    script_pubkey: out.script_pubkey.clone(),
                };
                state.local_vault_utxos.insert(utxo_id.clone(), entry);
                vault_changed = true;
                if let Some(ref mut u) = undo {
                    u.vault_utxos_added.push(utxo_id);
                }
            }
        }

        // HTLC swap discovery
        let htlc_opt = match meta_opt {
            Some(m) => m.htlc,
            None => inspect_htlc_script(&out.script_pubkey),
        };
        if let Some((hash160, timelock)) = htlc_opt {
            let id = format!("{}:{}", parsed.txid, out.vout);
            let net_atoms = if out.amount_atoms
                > crate::wallet::vault::TruLiteClient::HTLC_CLAIM_FEE_SURPLUS_ATOMS
            {
                out.amount_atoms - crate::wallet::vault::TruLiteClient::HTLC_CLAIM_FEE_SURPLUS_ATOMS
            } else {
                out.amount_atoms
            };
            let amount_tru = crate::core::units::atoms_to_tru(net_atoms);
            let hours_remaining = if timelock > now_sec {
                (timelock - now_sec) as f64 / 3600.0
            } else {
                0.0
            };
            let status = if hours_remaining >= min_margin_hours {
                SwapStatus::Active
            } else if hours_remaining > 0.0 {
                SwapStatus::ExpiringSoon
            } else {
                SwapStatus::Expired
            };
            let swap = DiscoveredTruSwap {
                txid: parsed.txid.clone(),
                vout: out.vout,
                block_height,
                confirmations: 6,
                is_safe: true,
                amount_atoms: out.amount_atoms,
                amount_tru,
                hash160_hex: hex::encode(hash160),
                timelock,
                hours_remaining,
                is_spent: false,
                spent_by_txid: None,
                status,
                raw_script: out.script_pubkey.clone(),
                secret_hex: None,
            };
            state.local_swaps.insert(id.clone(), swap);
            if let Some(ref mut u) = undo {
                u.swaps_added.push(id);
            }
        }
    }
    vault_changed
}

pub fn process_bulk_inputs(
    state: &mut BulkIndexerState,
    parsed: &ParsedTx,
    target_spk: Option<&String>,
    _now_sec: u32,
    undo: &mut Option<BlockUndo>,
) -> bool {
    let mut vault_changed = false;
    for in_tx in &parsed.inputs {
        let prev_id = format!("{}:{}", in_tx.prev_txid, in_tx.prev_vout);

        if let Some((spent_addr, spent_atoms)) = state.local_address_utxos.remove(&prev_id) {
            if let Some(ref mut u) = undo {
                u.address_utxos_spent.push((
                    prev_id.clone(),
                    spent_addr.clone(),
                    spent_atoms,
                ));
                u.address_sent_deltas.push((spent_addr.clone(), spent_atoms));
            }
            if let Some(b) = state.local_address_balances.get_mut(&spent_addr) {
                *b = b.saturating_sub(spent_atoms);
            }
            let sent = state.local_address_sent.entry(spent_addr.clone()).or_insert(0);
            *sent = sent.saturating_add(spent_atoms);
            let list = state.local_address_tx_map.entry(spent_addr).or_default();
            crate::tru_p2p::scanner::indexer_block::tx_cache::push_recent_unique_txid(
                list,
                &parsed.txid,
                Some(100),
            );
        }

        if target_spk.is_some() {
            if let Some(spent_entry) = state.local_vault_utxos.remove(&prev_id) {
                vault_changed = true;
                if let Some(ref mut u) = undo {
                    u.vault_utxos_spent.push(spent_entry);
                }
            }
        }

        if let Some(existing) = state.local_swaps.get_mut(&prev_id) {
            if let Some(ref mut u) = undo {
                u.swaps_modified.push((
                    prev_id.clone(),
                    existing.status.clone(),
                    existing.is_spent,
                    existing.spent_by_txid.clone(),
                    existing.secret_hex.clone(),
                ));
            }
            existing.is_spent = true;
            existing.spent_by_txid = Some(parsed.txid.clone());
            if let Some(sec_hex) = crate::core::script::extract_htlc_secret_from_scriptsig(
                &in_tx.script_sig,
                &existing.hash160_hex,
            ) {
                existing.secret_hex = Some(sec_hex);
            }
            if existing.secret_hex.is_some() {
                existing.status = SwapStatus::Claimed;
            } else {
                existing.status = SwapStatus::Refunded;
            }
        }
    }
    vault_changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::super::tx_parser::ParsedTxIn;

    #[test]
    fn test_process_bulk_inputs_records_swaps_modified_undo() {
        let mut state = BulkIndexerState::new();
        let secret = [0x42u8; 32];
        let hash160_hex = hex::encode(crate::core::keys::hash160(&secret));
        let utxo_id = "aaaa:0".to_string();
        state.local_swaps.insert(
            utxo_id.clone(),
            DiscoveredTruSwap {
                txid: "aaaa".to_string(),
                vout: 0,
                block_height: 10,
                confirmations: 1,
                is_safe: true,
                amount_atoms: 100_000_000,
                amount_tru: 1.0,
                hash160_hex,
                timelock: 1000,
                hours_remaining: 0.0,
                is_spent: false,
                spent_by_txid: None,
                status: SwapStatus::Active,
                raw_script: String::new(),
                secret_hex: None,
            },
        );

        let mut script_sig = Vec::with_capacity(34);
        script_sig.push(0x20);
        script_sig.extend_from_slice(&secret);
        script_sig.push(0x51);
        let parsed = ParsedTx {
            txid: "bbbb".to_string(),
            is_coinbase: false,
            version: 1,
            lock_time: 0,
            inputs: vec![ParsedTxIn {
                prev_txid: "aaaa".to_string(),
                prev_vout: 0,
                script_sig: hex::encode(script_sig),
                pub_key: String::new(),
                sequence: u32::MAX,
            }],
            outputs: vec![],
            token_metadata: None,
        };

        let mut undo = Some(BlockUndo::default());
        process_bulk_inputs(&mut state, &parsed, None, 2000, &mut undo);

        let updated = &state.local_swaps[&utxo_id];
        assert!(updated.is_spent);
        assert_eq!(updated.status, SwapStatus::Claimed);
        assert_eq!(updated.secret_hex, Some(hex::encode(secret)));
        let rec_undo = undo.unwrap();
        assert_eq!(
            rec_undo.swaps_modified,
            vec![(utxo_id, SwapStatus::Active, false, None, None)]
        );
    }
}

