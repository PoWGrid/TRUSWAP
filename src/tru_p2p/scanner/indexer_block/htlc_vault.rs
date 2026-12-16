use std::sync::atomic::Ordering;
use tracing::{debug, info};

use crate::tru_p2p::scanner::tx_parser::{inspect_htlc_script, ParsedTx};
use crate::tru_p2p::scanner::types::{BlockUndo, DiscoveredTruSwap, SwapStatus, UtxoEntry};
use crate::tru_p2p::scanner::BlockScanner;

pub(crate) async fn process_tx_outputs_for_vault_and_htlc(
    scanner: &BlockScanner,
    parsed: &ParsedTx,
    block_height: u32,
    target_spk: Option<&String>,
    now_sec: u32,
    undo: &mut BlockUndo,
) {
    for out in &parsed.outputs {
        if out.amount_atoms == 0 {
            continue;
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
                let mut utxos = scanner.vault_utxos.write().await;
                utxos.insert(utxo_id.clone(), entry);
                undo.vault_utxos_added.push(utxo_id.clone());
                let mut mempool_utxos = scanner.vault_mempool_utxos.write().await;
                mempool_utxos.remove(&utxo_id);
            }
        }

        if let Some((hash160, timelock)) = inspect_htlc_script(&out.script_pubkey) {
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

            let status = if hours_remaining >= scanner.min_margin_hours {
                SwapStatus::Active
            } else if hours_remaining > 0.0 {
                SwapStatus::ExpiringSoon
            } else {
                SwapStatus::Expired
            };

            let tip = scanner.verified_height.load(Ordering::Relaxed);
            let confs = if block_height > 0 && tip >= block_height as u64 {
                (tip - block_height as u64 + 1) as u32
            } else {
                1
            };
            let is_safe = confs >= 6;

            let swap = DiscoveredTruSwap {
                txid: parsed.txid.clone(),
                vout: out.vout,
                block_height,
                confirmations: confs,
                is_safe,
                amount_atoms: out.amount_atoms,
                amount_tru,
                hash160_hex: hex::encode(hash160),
                timelock,
                hours_remaining,
                is_spent: false,
                spent_by_txid: None,
                status: status.clone(),
                raw_script: out.script_pubkey.clone(),
                secret_hex: None,
            };

            {
                let mut swaps = scanner.all_swaps.write().await;
                swaps.insert(id.clone(), swap.clone());
            }
            undo.swaps_added.push(id.clone());

            if status == SwapStatus::Active {
                let hash_hex = hex::encode(hash160);
                scanner.orderbook.mark_matched(&hash_hex).await;
                scanner
                    .orderbook
                    .record_tru_lock_tx(&hash_hex, &parsed.txid)
                    .await;
            }
        }
    }
}

pub(crate) async fn process_tx_inputs_for_vault_and_htlc(
    scanner: &BlockScanner,
    parsed: &ParsedTx,
    target_spk: Option<&String>,
    _now_sec: u32,
    undo: &mut BlockUndo,
) {
    for in_tx in &parsed.inputs {
        let prev_id = format!("{}:{}", in_tx.prev_txid, in_tx.prev_vout);

        let removed_utxo = {
            let mut u_lock = scanner.address_utxos.write().await;
            u_lock.remove(&prev_id)
        };
        if let Some((spent_addr, spent_atoms)) = removed_utxo {
            undo.address_utxos_spent.push((
                prev_id.clone(),
                spent_addr.clone(),
                spent_atoms,
            ));
            undo.address_sent_deltas.push((spent_addr.clone(), spent_atoms));
            {
                let mut bal_lock = scanner.address_balances.write().await;
                if let Some(b) = bal_lock.get_mut(&spent_addr) {
                    *b = b.saturating_sub(spent_atoms);
                }
            }
            {
                let mut sent_lock = scanner.address_total_sent.write().await;
                let sent = sent_lock.entry(spent_addr.clone()).or_insert(0);
                *sent = sent.saturating_add(spent_atoms);
            }
            {
                let mut tx_map = scanner.address_tx_map.write().await;
                let list = tx_map.entry(spent_addr).or_insert_with(Vec::new);
                super::tx_cache::push_recent_unique_txid(
                    list,
                    &parsed.txid,
                    Some(super::tx_cache::MAX_ADDRESS_TXIDS),
                );
            }
        }

        // Always clear confirmed spent outpoints from vault_mempool_spends (even for non-active accounts)
        // preserving canonical lock order: vault_utxos -> vault_mempool_spends -> vault_mempool_utxos.
        {
            let mut utxos = scanner.vault_utxos.write().await;
            if target_spk.is_some() {
                if let Some(spent_entry) = utxos.remove(&prev_id) {
                    undo.vault_utxos_spent.push(spent_entry);
                }
            }
            let mut mempool_spends = scanner.vault_mempool_spends.write().await;
            mempool_spends.remove(&prev_id);
            let mut mempool_utxos = scanner.vault_mempool_utxos.write().await;
            mempool_utxos.remove(&prev_id);
        }

        let mut swaps = scanner.all_swaps.write().await;
        if let Some(existing) = swaps.get_mut(&prev_id) {
            undo.swaps_modified.push((
                prev_id.clone(),
                existing.status.clone(),
                existing.is_spent,
                existing.spent_by_txid.clone(),
                existing.secret_hex.clone(),
            ));
            existing.is_spent = true;
            existing.spent_by_txid = Some(parsed.txid.clone());

            // Try extracting revealed secret from script_sig using full push tokenizer
            if let Some(sec_hex) = crate::core::script::extract_htlc_secret_from_scriptsig(
                &in_tx.script_sig,
                &existing.hash160_hex,
            ) {
                let sec_prefix = &sec_hex[..sec_hex.len().min(8)];
                info!(
                    "[TRU-SCANNER] Revealed preimage secret {}... extracted from on-chain claim of swap {}",
                    sec_prefix, prev_id
                );
                existing.secret_hex = Some(sec_hex.clone());
                scanner
                    .orderbook
                    .register_secret(&existing.hash160_hex, &sec_hex)
                    .await;
            }

            if existing.secret_hex.is_some() {
                existing.status = SwapStatus::Claimed;
            } else {
                existing.status = SwapStatus::Refunded;
            }
            debug!(
                "[TRU-SCANNER] Swap {} marked as {:?} by spend in tx {}",
                prev_id, existing.status, parsed.txid
            );
        }
    }
}
