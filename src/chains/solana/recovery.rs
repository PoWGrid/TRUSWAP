use std::sync::Arc;
use serde_json::json;
use super::watcher::SolanaWatcher;

/// Validates on-chain SwapState bytes and extracts the revealed 32-byte secret
/// only when status is Claimed (2) or PendingWithdrawal (4) and hash160 matches.
pub(crate) fn extract_verified_secret_from_pda_bytes(
    data: &[u8],
    expected_hash160: &[u8; 20],
) -> Option<[u8; 32]> {
    if data.len() < 231 || data[0] != 1 {
        return None;
    }
    let status = data[1];
    if status != 2 && status != 4 {
        return None;
    }
    if &data[170..190] != expected_hash160 {
        return None;
    }
    let mut secret = [0u8; 32];
    secret.copy_from_slice(&data[198..230]);
    if secret == [0u8; 32] || crate::core::keys::hash160(&secret) != *expected_hash160 {
        zeroize::Zeroize::zeroize(&mut secret);
        return None;
    }
    Some(secret)
}

fn secret_hex_if_matches(secret_hex: &str, expected_hash160: &[u8; 20]) -> Option<String> {
    let mut bytes = hex::decode(secret_hex.trim()).ok()?;
    if bytes.len() != 32 {
        zeroize::Zeroize::zeroize(&mut bytes);
        return None;
    }
    let mut arr = [0u8; 32];
    arr.copy_from_slice(&bytes);
    zeroize::Zeroize::zeroize(&mut bytes);
    let ok = arr != [0u8; 32] && crate::core::keys::hash160(&arr) == *expected_hash160;
    zeroize::Zeroize::zeroize(&mut arr);
    if ok {
        Some(secret_hex.trim().to_lowercase())
    } else {
        None
    }
}

fn parse_nonzero_swap_id_hex(sid_hex: &str) -> Option<[u8; 32]> {
    let clean = crate::core::strip_0x_prefix(sid_hex.trim());
    let raw = hex::decode(clean).ok()?;
    if raw.len() != 32 {
        return None;
    }
    let mut arr = [0u8; 32];
    arr.copy_from_slice(&raw);
    if arr == [0u8; 32] {
        None
    } else {
        Some(arr)
    }
}

impl SolanaWatcher {
    /// Recovers a claim secret for a specific pending Solana HTLC swap directly from its
    /// Swap PDA state (`PendingWithdrawal`/`Claimed`) or scoped `getSignaturesForAddress(swap_pda)`.
    pub async fn recover_secret_for_swap(
        &self,
        orderbook: &Arc<crate::swap::orderbook::Orderbook>,
        swap_id_hint: [u8; 32],
        expected_hash160: &[u8; 20],
    ) -> Option<(String, String)> {
        let h160_hex = hex::encode(expected_hash160);
        let swap_id = if swap_id_hint != [0u8; 32] {
            swap_id_hint
        } else {
            let from_ob = orderbook
                .get_base_swap_id(&h160_hex)
                .await
                .and_then(|s| parse_nonzero_swap_id_hex(&s));
            match from_ob {
                Some(id) => id,
                None => {
                    let resolved = self.resolve_onchain_swap_id(&h160_hex).await?;
                    parse_nonzero_swap_id_hex(&resolved)?
                }
            }
        };

        let (swap_pda_b58, _) =
            super::pda::find_program_address(&[b"htlc_swap", &swap_id], &self.program_id).ok()?;

        // 1. Check PDA account bytes first (handles PendingWithdrawal freeze & live Claimed state)
        if let Ok(res) = self
            .send_rpc(
                "getAccountInfo",
                json!([swap_pda_b58, { "encoding": "base64", "commitment": self.commitment() }]),
            )
            .await
        {
            if let Some(data_b64) = res
                .get("value")
                .filter(|v| !v.is_null())
                .and_then(|v| v.get("data"))
                .and_then(|d| d.as_array())
                .and_then(|a| a.first())
                .and_then(|s| s.as_str())
            {
                use base64::Engine;
                if let Ok(data) = base64::engine::general_purpose::STANDARD.decode(data_b64) {
                    if let Some(mut secret) =
                        extract_verified_secret_from_pda_bytes(&data, expected_hash160)
                    {
                        let secret_hex = hex::encode(secret);
                        zeroize::Zeroize::zeroize(&mut secret);
                        let marker = format!("pda:{}", &swap_pda_b58[..swap_pda_b58.len().min(8)]);
                        return Some((marker, secret_hex));
                    }
                }
            }
        }

        // 2. Fallback to paginated per-PDA signature history (defeats dust-tx signature flooding
        //    and multi-ix decoys by checking up to 250 signatures and all extracted secrets per tx).
        let mut before_sig: Option<String> = None;
        for _page in 0..5usize {
            let mut opts = json!({
                "limit": 50,
                "commitment": self.commitment()
            });
            if let Some(ref before) = before_sig {
                opts["before"] = json!(before);
            }
            let Ok(sig_res) = self
                .send_rpc("getSignaturesForAddress", json!([swap_pda_b58, opts]))
                .await
            else {
                break;
            };
            let Some(items) = sig_res.as_array() else {
                break;
            };
            if items.is_empty() {
                break;
            }
            let mut last_sig: Option<String> = None;
            for item in items {
                let sig_str = item.get("signature").and_then(|s| s.as_str());
                if let Some(s) = sig_str {
                    last_sig = Some(s.to_string());
                }
                if item.get("err").is_some_and(|e| !e.is_null()) {
                    continue;
                }
                if let Some(sig) = sig_str {
                    if let Ok(secrets) = self.extract_claim_secrets_from_tx(sig).await {
                        for secret_hex in secrets {
                            if let Some(valid) = secret_hex_if_matches(&secret_hex, expected_hash160) {
                                return Some((sig.to_string(), valid));
                            }
                        }
                    }
                }
            }
            if items.len() < 50 || last_sig.is_none() {
                break;
            }
            before_sig = last_sig;
        }
        None
    }

    /// Selects the earliest non-errored signature from a descending `getSignaturesForAddress` RPC array.
    pub(crate) fn pick_init_signature_from_rpc_items(items: &[serde_json::Value]) -> Option<String> {
        items.iter().rev().find_map(|item| {
            let err_ok = item.get("err").map(|e| e.is_null()).unwrap_or(true);
            if !err_ok {
                return None;
            }
            item.get("signature")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
        })
    }

    /// Resolves the initializing transaction signature for a Solana HTLC swap PDA.
    pub async fn resolve_swap_init_signature(&self, swap_id: [u8; 32]) -> Option<String> {
        let (swap_pda_b58, _) =
            super::pda::find_program_address(&[b"htlc_swap", &swap_id], &self.program_id).ok()?;
        let sigs_val = self
            .send_rpc(
                "getSignaturesForAddress",
                serde_json::json!([swap_pda_b58, { "limit": 20, "commitment": self.commitment() }]),
            )
            .await
            .ok()?;
        let items = sigs_val.as_array()?;
        Self::pick_init_signature_from_rpc_items(items)
    }
}

#[cfg(test)]
mod init_sig_tests {
    use super::*;

    #[test]
    fn test_pick_init_signature_skips_errored_and_picks_earliest_tx() {
        let items = vec![
            serde_json::json!({ "signature": "claim_sig_newest", "err": null }),
            serde_json::json!({ "signature": "failed_retry_sig", "err": { "InstructionError": [0, "Custom"] } }),
            serde_json::json!({ "signature": "init_sig_earliest", "err": null }),
            serde_json::json!({ "signature": "init_failed_earlier", "err": "SomeError" }),
        ];
        assert_eq!(
            SolanaWatcher::pick_init_signature_from_rpc_items(&items).as_deref(),
            Some("init_sig_earliest")
        );
        assert_eq!(SolanaWatcher::pick_init_signature_from_rpc_items(&[]), None);
    }
}

#[cfg(test)]
mod tests {
    use super::extract_verified_secret_from_pda_bytes;

    #[test]
    fn test_extract_verified_secret_from_pda_bytes_status_and_hash_checks() {
        let secret = [0x42u8; 32];
        let hash160 = crate::core::keys::hash160(&secret);
        let mut buf = [0u8; 231];
        buf[0] = 1;
        buf[1] = 4; // PendingWithdrawal
        buf[170..190].copy_from_slice(&hash160);
        buf[198..230].copy_from_slice(&secret);

        assert_eq!(extract_verified_secret_from_pda_bytes(&buf, &hash160), Some(secret));

        buf[1] = 2; // Claimed
        assert_eq!(extract_verified_secret_from_pda_bytes(&buf, &hash160), Some(secret));

        buf[1] = 1; // Active (must reject even if bytes non-zero)
        assert_eq!(extract_verified_secret_from_pda_bytes(&buf, &hash160), None);

        buf[1] = 4;
        buf[198] ^= 0xff; // Corrupted preimage
        assert_eq!(extract_verified_secret_from_pda_bytes(&buf, &hash160), None);

        buf[198] = 0x42;
        buf[170] ^= 0xff; // Mismatched hash160
        assert_eq!(extract_verified_secret_from_pda_bytes(&buf, &hash160), None);

        assert_eq!(extract_verified_secret_from_pda_bytes(&buf[..200], &hash160), None);
    }
}

