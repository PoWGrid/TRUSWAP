use std::sync::Arc;
use tokio::sync::{Mutex, RwLock};
use crate::tru_p2p::scanner::BlockScanner;
use crate::tui::TuiManager;
use crate::wallet::keystore::EncryptedVault;
use crate::wallet::vault::TruLiteClient;

pub struct TruRefund;

impl TruRefund {
    /// Attempts to refund an expired TRU HTLC lock after timelock MTP maturity.
    pub async fn refund_htlc(
        vault: &Arc<Mutex<EncryptedVault>>,
        block_scanner: &Arc<RwLock<Option<Arc<BlockScanner>>>>,
        tru_client: &Arc<TruLiteClient>,
        tui: &Arc<TuiManager>,
        hash160: [u8; 20],
        timelock: u32,
    ) -> Result<String, String> {
        Self::refund_htlc_with_min_atoms(
            vault,
            block_scanner,
            tru_client,
            tui,
            hash160,
            timelock,
            None,
        )
        .await
    }

    /// Attempts to refund an expired TRU HTLC lock, optionally requiring `amount_atoms >= min_atoms`
    /// so a 1-atom own-pubkey decoy HTLC cannot hijack an active swap's refund sweep.
    pub async fn refund_htlc_with_min_atoms(
        vault: &Arc<Mutex<EncryptedVault>>,
        block_scanner: &Arc<RwLock<Option<Arc<BlockScanner>>>>,
        tru_client: &Arc<TruLiteClient>,
        tui: &Arc<TuiManager>,
        hash160: [u8; 20],
        timelock: u32,
        min_atoms: Option<u64>,
    ) -> Result<String, String> {
        let hash_hex = hex::encode(hash160);
        let scanner = block_scanner.read().await.clone()
            .ok_or_else(|| "Block scanner not ready".to_string())?;

        let keys = super::collect_ordered_tru_keys(vault, &hash_hex).await;
        if keys.is_empty() {
            return Err("Vault private key not unlocked".to_string());
        }
        let pubkeys: Vec<[u8; 33]> = keys.iter().map(|k| k.3).collect();

        let mtp = scanner.get_median_time_past().await;
        let active_swaps = scanner.get_all_swaps().await;
        let (htlc_txid, htlc_vout, htlc_atoms, htlc_script, parsed_timelock, key_pos) =
            select_owned_refund_htlc(&active_swaps, &hash160, &pubkeys, mtp, min_atoms).ok_or_else(|| {
                format!("No active unspent owned TRU HTLC found for 0x{}", hash_hex)
            })?;

        let effective_timelock = if parsed_timelock != timelock && timelock != 0 {
            tracing::warn!(
                "[TRU-REFUND] Parameter timelock ({}) differs from on-chain script timelock ({}); enforcing on-chain timelock",
                timelock, parsed_timelock
            );
            parsed_timelock
        } else {
            parsed_timelock
        };

        if mtp < effective_timelock as u64 {
            return Err(format!(
                "Cannot refund yet: TRU Median Time Past (MTP: {}) has not reached timelock ({}). Waiting for more blocks.",
                mtp, effective_timelock
            ));
        }

        let (_, ref priv_key, ref dest_addr, _) = keys[key_pos];
        let txid = tru_client.refund_htlc(
            &htlc_txid,
            htlc_vout,
            htlc_atoms,
            &htlc_script,
            effective_timelock,
            priv_key,
            dest_addr,
        ).await.map_err(|e| format!("TRU refund broadcast error: {}", e))?;

        scanner.mark_spent_outpoints(&[format!("{}:{}", htlc_txid, htlc_vout)]).await;
        tui.log(format!("Autonomous TRU Refund complete! TXID: {}", txid)).await;
        Ok(txid)
    }
}

type RefundHtlcCandidate = (String, u32, u64, Vec<u8>, u32, usize);

pub(crate) fn select_owned_refund_htlc(
    active_swaps: &[crate::tru_p2p::scanner::DiscoveredTruSwap],
    hash160: &[u8; 20],
    vault_pubkeys: &[[u8; 33]],
    mtp: u64,
    min_atoms: Option<u64>,
) -> Option<RefundHtlcCandidate> {
    let hash_hex = hex::encode(hash160);
    let required_min = min_atoms.unwrap_or(0);
    let mut best: Option<(bool, u64, u32, RefundHtlcCandidate)> = None;
    for s in active_swaps {
        if !s.hash160_hex.eq_ignore_ascii_case(&hash_hex) || s.is_spent {
            continue;
        }
        if required_min > 0 && s.amount_atoms < required_min {
            continue;
        }
        let Ok(script_bytes) = hex::decode(&s.raw_script) else {
            continue;
        };
        let Some(parsed) = crate::core::script::inspect_canonical_htlc_script(&script_bytes) else {
            tracing::warn!(
                "[SECURITY DEFENSE] Skipping non-canonical TRU HTLC {}:{} during refund",
                s.txid, s.vout
            );
            continue;
        };
        if parsed.hash160 != *hash160 {
            continue;
        }
        if let Some(pos) = vault_pubkeys.iter().position(|pk| *pk == parsed.refund_pubkey) {
            let matured = (parsed.timelock as u64) <= mtp;
            let cand_rank = (matured, s.amount_atoms, std::cmp::Reverse(parsed.timelock));
            let replace = match &best {
                None => true,
                Some((b_mat, b_amt, b_tl, _)) => cand_rank > (*b_mat, *b_amt, std::cmp::Reverse(*b_tl)),
            };
            if replace {
                best = Some((
                    matured,
                    s.amount_atoms,
                    parsed.timelock,
                    (s.txid.clone(), s.vout, s.amount_atoms, script_bytes, parsed.timelock, pos),
                ));
            }
        } else {
            tracing::warn!(
                "[SECURITY DEFENSE] Skipping TRU HTLC {}:{} for 0x{} during refund: script refund_pubkey does not match any local vault account",
                s.txid, s.vout, &hash_hex[..8.min(hash_hex.len())]
            );
        }
    }
    best.map(|(_, _, _, item)| item)
}

#[cfg(test)]
mod tests {
    use super::select_owned_refund_htlc;
    use crate::tru_p2p::scanner::{DiscoveredTruSwap, SwapStatus};

    #[test]
    fn test_select_owned_refund_htlc_skips_decoy_and_own_pubkey_dust_u32max_htlc() {
        let h160 = [0x42u8; 20];
        let mut claim_pk = [0x02u8; 33];
        claim_pk[1] = 0x11;
        let mut decoy_refund_pk = [0x03u8; 33];
        decoy_refund_pk[1] = 0x99;
        let mut owner_refund_pk = [0x02u8; 33];
        owner_refund_pk[1] = 0x77;

        let decoy_script = crate::core::script::build_canonical_htlc_script(&h160, &claim_pk, &decoy_refund_pk, 1_750_000_000);
        let owner_dust_decoy = crate::core::script::build_canonical_htlc_script(&h160, &claim_pk, &owner_refund_pk, u32::MAX);
        let owner_script = crate::core::script::build_canonical_htlc_script(&h160, &claim_pk, &owner_refund_pk, 1_750_000_100);
        let mk = |txid: &str, atoms: u64, tl: u32, script: &[u8]| DiscoveredTruSwap {
            txid: txid.into(), vout: 0, block_height: 100, confirmations: 10, is_safe: true,
            amount_atoms: atoms, amount_tru: atoms as f64 / 1e8, hash160_hex: hex::encode(h160),
            timelock: tl, hours_remaining: 0.0, is_spent: false, spent_by_txid: None,
            status: SwapStatus::Expired, raw_script: hex::encode(script), secret_hex: None,
        };

        // Even when a newer 1-atom u32::MAX decoy uses the Seller's own public refund_pubkey,
        // select_owned_refund_htlc must select the matured/funded real Seller HTLC.
        let swaps = vec![
            mk("own_pk_dust_u32max_decoy", 1, u32::MAX, &owner_dust_decoy),
            mk("decoy_txid", 1, 1_750_000_000, &decoy_script),
            mk("owner_txid", 500_000_000, 1_750_000_100, &owner_script),
        ];
        let picked = select_owned_refund_htlc(&swaps, &h160, &[owner_refund_pk], 1_750_000_200, None)
            .expect("owner HTLC must be found");
        assert_eq!(picked.0, "owner_txid");
        assert_eq!(picked.2, 500_000_000);
        assert_eq!(picked.4, 1_750_000_100);
        assert_eq!(picked.5, 0);

        // When min_atoms is specified (active swap record), a matured 1-atom own-pubkey decoy
        // must NOT satisfy the refund and prematurely mark the real swap refunded.
        let matured_dust = crate::core::script::build_canonical_htlc_script(&h160, &claim_pk, &owner_refund_pk, 1_750_000_050);
        let only_dust_and_future = vec![
            mk("matured_dust", 1, 1_750_000_050, &matured_dust),
            mk("real_not_yet_matured", 500_000_000, 1_750_000_500, &owner_script),
        ];
        let picked_min = select_owned_refund_htlc(
            &only_dust_and_future,
            &h160,
            &[owner_refund_pk],
            1_750_000_200,
            Some(500_000_000),
        )
        .expect("real swap must be selected over matured 1-atom decoy");
        assert_eq!(picked_min.0, "real_not_yet_matured");
        assert_eq!(picked_min.2, 500_000_000);
    }
}

