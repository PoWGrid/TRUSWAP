use serde_json::json;
use tracing::{debug, info};
use super::types::SolanaSwapOrder;
use super::watcher::SolanaWatcher;

impl SolanaWatcher {
    fn has_canonical_escrow_ata(&self, swap_id: &[u8; 32], escrow_bytes: &[u8]) -> bool {
        if escrow_bytes.len() != 32 {
            return false;
        }
        let Ok((swap_pda_b58, _)) =
            super::pda::find_program_address(&[b"htlc_swap", swap_id], &self.program_id)
        else {
            return false;
        };
        let Ok(expected_escrow_b58) =
            super::pda::find_associated_token_address(&swap_pda_b58, &self.usdc_mint)
        else {
            return false;
        };
        crate::core::keys::base58_encode(escrow_bytes) == expected_escrow_b58
    }

    /// Fetches recent non-errored transaction signatures for the HTLC program
    pub async fn get_recent_signatures(&self, limit: usize) -> Result<Vec<String>, String> {
        let res = self
            .send_rpc(
                "getSignaturesForAddress",
                json!([
                    self.program_id,
                    {
                        "limit": limit,
                        "commitment": self.commitment()
                    }
                ]),
            )
            .await?;

        let sigs = res
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter(|item| item.get("err").is_none_or(|e| e.is_null()))
                    .filter_map(|item| item.get("signature").and_then(|s| s.as_str()).map(String::from))
                    .collect()
            })
            .unwrap_or_default();

        Ok(sigs)
    }

    /// Extracts ALL valid non-zero 32-byte ClaimSwap secrets from a `getTransaction` JSON result,
    /// parsing both raw instruction data (top-level + CPI `meta.innerInstructions`) and `logMessages`.
    /// Returns `Err` if the transaction is not yet indexed (`null` / missing `meta`).
    pub(crate) fn extract_claim_secrets_from_tx_value(
        res: &serde_json::Value,
        program_id: &str,
        signature: &str,
    ) -> Result<Vec<String>, String> {
        if res.is_null() {
            return Err("Transaction not found or not yet indexed".to_string());
        }
        let Some(meta) = res.get("meta").filter(|m| !m.is_null()) else {
            return Err("Transaction metadata missing or not yet indexed".to_string());
        };

        // SEC-60: Ensure transaction succeeded without errors before extracting claim secret
        if meta.get("err").is_some_and(|err| !err.is_null()) {
            debug!(target: "solana_watcher", signature, "Solana transaction failed with on-chain error, skipping secret extraction");
            return Ok(Vec::new());
        }

        let mut secrets: Vec<String> = Vec::new();
        let mut push_unique = |sec_hex: String| {
            let clean = sec_hex.trim().to_lowercase();
            if clean.len() == 64
                && clean.bytes().all(|b| b.is_ascii_hexdigit())
                && !clean.bytes().all(|b| b == b'0')
                && !secrets.contains(&clean)
            {
                secrets.push(clean);
            }
        };

        // 1. Primary source (immune to Solana 10KB log truncation & multi-ix log spoofing):
        // parse ClaimSwap instruction bytes directly from top-level and inner CPI instructions.
        let mut account_keys: Vec<String> = Vec::new();
        if let Some(keys) = res
            .get("transaction")
            .and_then(|t| t.get("message"))
            .and_then(|m| m.get("accountKeys"))
            .and_then(|k| k.as_array())
        {
            for k in keys {
                if let Some(s) = k.as_str() {
                    account_keys.push(s.to_string());
                } else if let Some(s) = k.get("pubkey").and_then(|p| p.as_str()) {
                    account_keys.push(s.to_string());
                }
            }
        }
        if let Some(loaded) = meta.get("loadedAddresses") {
            for field in ["writable", "readonly"] {
                if let Some(arr) = loaded.get(field).and_then(|v| v.as_array()) {
                    for k in arr {
                        if let Some(s) = k.as_str() {
                            account_keys.push(s.to_string());
                        }
                    }
                }
            }
        }

        let inspect_ix = |ix: &serde_json::Value, push: &mut dyn FnMut(String)| {
            let prog_matches = if program_id.is_empty() {
                true
            } else if let Some(idx) = ix.get("programIdIndex").and_then(|i| i.as_u64()) {
                account_keys.get(idx as usize).map(|p| p == program_id).unwrap_or(false)
            } else if let Some(pid) = ix.get("programId").and_then(|p| p.as_str()) {
                pid == program_id
            } else {
                false
            };
            if !prog_matches {
                return;
            }
            let Some(data_b58) = ix.get("data").and_then(|d| d.as_str()) else {
                return;
            };
            let Some(raw) = crate::core::keys::base58_decode(data_b58) else {
                return;
            };
            // solana_htlc ClaimSwap instruction layout: [tag: 1u8, swap_id: 32B, secret: 32B] = 65 bytes
            if raw.len() == 65 && raw[0] == 1 {
                let sec = &raw[33..65];
                if !sec.iter().all(|&b| b == 0) {
                    push(hex::encode(sec));
                }
            }
        };

        if let Some(top_ixs) = res
            .get("transaction")
            .and_then(|t| t.get("message"))
            .and_then(|m| m.get("instructions"))
            .and_then(|i| i.as_array())
        {
            for ix in top_ixs {
                inspect_ix(ix, &mut push_unique);
            }
        }
        if let Some(inner_groups) = meta.get("innerInstructions").and_then(|i| i.as_array()) {
            for grp in inner_groups {
                if let Some(ixs) = grp.get("instructions").and_then(|i| i.as_array()) {
                    for ix in ixs {
                        inspect_ix(ix, &mut push_unique);
                    }
                }
            }
        }

        // 2. Secondary source: authenticated program logMessages (collect ALL, never stop at first)
        if let Some(log_list) = meta.get("logMessages").and_then(|l| l.as_array()) {
            let (invoke_marker, success_marker, failed_marker) = if !program_id.is_empty() {
                (
                    format!("Program {} invoke", program_id),
                    format!("Program {} success", program_id),
                    format!("Program {} failed", program_id),
                )
            } else {
                (String::new(), String::new(), String::new())
            };

            let mut truswap_depth: usize = usize::from(program_id.is_empty());

            for log_val in log_list {
                if let Some(log_line) = log_val.as_str() {
                    if !invoke_marker.is_empty() && log_line.starts_with(&invoke_marker) {
                        truswap_depth = truswap_depth.saturating_add(1);
                        continue;
                    }
                    if !success_marker.is_empty()
                        && (log_line.starts_with(&success_marker)
                            || log_line.starts_with(&failed_marker))
                    {
                        truswap_depth = truswap_depth.saturating_sub(1);
                        continue;
                    }
                    if truswap_depth > 0 {
                        const PREFIX: &str = "TRUSWAP_CLAIM_SECRET: ";
                        if let Some(pos) = log_line.find(PREFIX) {
                            let secret_hex = log_line[pos + PREFIX.len()..].trim();
                            if secret_hex.len() == 64 && hex::decode(secret_hex).is_ok() {
                                push_unique(secret_hex.to_string());
                            }
                        }
                    }
                }
            }
        }

        if !secrets.is_empty() {
            info!(
                target: "solana_watcher",
                signature,
                count = secrets.len(),
                secret_prefix = &secrets[0][..8],
                "Extracted authenticated TRUSWAP claim secret(s) from Solana transaction!"
            );
        }

        Ok(secrets)
    }

    /// Fetches transaction instruction data + logs and extracts ALL TRUSWAP ClaimSwap secrets.
    pub async fn extract_claim_secrets_from_tx(&self, signature: &str) -> Result<Vec<String>, String> {
        let res = self
            .send_rpc(
                "getTransaction",
                json!([
                    signature,
                    {
                        "encoding": "json",
                        "commitment": self.commitment(),
                        "maxSupportedTransactionVersion": 0
                    }
                ]),
            )
            .await?;

        Self::extract_claim_secrets_from_tx_value(&res, &self.program_id, signature)
    }

    /// Fetches transaction and extracts the first TRUSWAP ClaimSwap secret (compat wrapper).
    pub async fn extract_claim_secret_from_tx(&self, signature: &str) -> Result<Option<String>, String> {
        self.extract_claim_secrets_from_tx(signature)
            .await
            .map(|v| v.into_iter().next())
    }

    /// Polls recent transactions and returns any newly revealed secrets with dedup to avoid rate limits
    pub async fn poll_recent_claim_secrets(&self, limit: usize) -> Result<Vec<(String, String)>, String> {
        let sigs = self.get_recent_signatures(limit).await?;
        let mut results = Vec::new();

        let new_sigs: Vec<String> = {
            let seen = self.seen_signatures.read().await;
            sigs.into_iter().filter(|s| !seen.contains(s)).collect()
        };

        if new_sigs.is_empty() {
            return Ok(results);
        }

        for sig in new_sigs {
            match self.extract_claim_secrets_from_tx(&sig).await {
                Ok(secrets) => {
                    for secret in secrets {
                        results.push((sig.clone(), secret));
                    }
                    let mut seen = self.seen_signatures.write().await;
                    seen.insert(sig);
                }
                Err(e) => {
                    debug!(target: "solana_watcher", signature = sig, error = %e, "Failed to inspect transaction (will retry)");
                }
            }
        }

        Ok(results)
    }

    /// Resolves an on-chain Solana swap_id for a given hash160 by querying active HTLC program accounts.
    pub async fn resolve_onchain_swap_id(&self, hash160_hex: &str) -> Option<String> {
        self.resolve_onchain_swap_id_filtered(hash160_hex, 1, None, None).await
    }

    /// Resolves an on-chain Solana swap_id matching `hash160_hex` plus optional minimum USDC atomic amount
    /// and required sender/receiver Base58 addresses (prevents 1-wei/decoy PDA shadowing).
    pub async fn resolve_onchain_swap_id_filtered(
        &self,
        hash160_hex: &str,
        min_amount_atomic: u64,
        require_sender: Option<&str>,
        require_receiver: Option<&str>,
    ) -> Option<String> {
        use base64::Engine;
        let clean_hash = hash160_hex.strip_prefix("0x").unwrap_or(hash160_hex).to_lowercase();
        let hash_bytes = hex::decode(&clean_hash).ok()?;
        if hash_bytes.len() != 20 || hash_bytes.iter().all(|&b| b == 0) {
            return None;
        }

        let b58_hash = crate::core::keys::base58_encode(&hash_bytes);
        let res = self
            .send_rpc(
                "getProgramAccounts",
                json!([
                    self.program_id,
                    {
                        "encoding": "base64",
                        "commitment": self.commitment(),
                        "filters": [
                            { "dataSize": 231 },
                            { "memcmp": { "offset": 170, "bytes": b58_hash } }
                        ]
                    }
                ]),
            )
            .await
            .ok()?;

        let accounts = res.as_array()?;

        for acc in accounts {
            let data_b64 = acc.get("account").and_then(|a| a.get("data")).and_then(|d| d.as_array()).and_then(|arr| arr.first()).and_then(|v| v.as_str());
            if let Some(b64) = data_b64 {
                if let Ok(data) = base64::engine::general_purpose::STANDARD.decode(b64) {
                    if data.len() >= 231 && data[0] == 1 && (data[1] == 1 || data[1] == 4) {
                        let sender_zero = data[34..66].iter().all(|&b| b == 0);
                        let receiver_zero = data[66..98].iter().all(|&b| b == 0);
                        let sender_b58 = crate::core::keys::base58_encode(&data[34..66]);
                        let receiver_b58 = crate::core::keys::base58_encode(&data[66..98]);
                        let mint_b58 = crate::core::keys::base58_encode(&data[98..130]);
                        let amount_atomic = u64::from_le_bytes(data[162..170].try_into().unwrap_or([0; 8]));
                        let timelock = i64::from_le_bytes(data[190..198].try_into().unwrap_or([0; 8]));
                        let Ok(sid_arr) = <[u8; 32]>::try_from(&data[2..34]) else { continue; };
                        let Ok(h160_arr) = <[u8; 20]>::try_from(&data[170..190]) else { continue; };
                        let sender_ok = require_sender.map(|s| sender_b58 == s.trim()).unwrap_or(true);
                        let receiver_ok = require_receiver.map(|r| receiver_b58 == r.trim()).unwrap_or(true);
                        if mint_b58 == self.usdc_mint
                            && amount_atomic > 0
                            && amount_atomic >= min_amount_atomic
                            && timelock > 0
                            && h160_arr == hash_bytes.as_slice()
                            && crate::core::keys::is_valid_swap_hash160(&h160_arr)
                            && sid_arr != [0u8; 32]
                            && !sender_zero
                            && !receiver_zero
                            && data[34..66] != data[66..98]
                            && sender_ok
                            && receiver_ok
                            && self.has_canonical_escrow_ata(&sid_arr, &data[130..162])
                        {
                            return Some(hex::encode(sid_arr));
                        }
                    }
                }
            }
        }
        None
    }

    /// Polls all active (initialized + status == 1) Solana HTLC program accounts
    pub async fn poll_active_deposits(&self) -> Result<Vec<SolanaSwapOrder>, String> {
        use base64::Engine;
        let res = self.send_rpc("getProgramAccounts", json!([
            self.program_id,
            { "encoding": "base64", "commitment": self.commitment(), "filters": [{ "dataSize": 231 }, { "memcmp": { "offset": 1, "bytes": crate::core::keys::base58_encode(&[1]) } }] }
        ])).await?;
        let accounts = res.as_array().ok_or_else(|| "Invalid getProgramAccounts response: expected array".to_string())?;
        let mut list = Vec::new();
        for acc in accounts {
            let Some(data_b64) = acc.get("account").and_then(|a| a.get("data")).and_then(|d| d.as_array()).and_then(|arr| arr.first()).and_then(|v| v.as_str()) else { continue; };
            let Ok(data) = base64::engine::general_purpose::STANDARD.decode(data_b64) else { continue; };
            if data.len() < 231 || data[0] != 1 || data[1] != 1 { continue; }
            let mut sid_arr = [0u8; 32];
            sid_arr.copy_from_slice(&data[2..34]);
            let swap_id = hex::encode(sid_arr);
            let sender = crate::core::keys::base58_encode(&data[34..66]);
            let receiver = crate::core::keys::base58_encode(&data[66..98]);
            let token = crate::core::keys::base58_encode(&data[98..130]);
            let amount_atomic = u64::from_le_bytes(data[162..170].try_into().unwrap_or([0; 8]));
            let mut hash160 = [0u8; 20];
            hash160.copy_from_slice(&data[170..190]);
            let timelock = i64::from_le_bytes(data[190..198].try_into().unwrap_or([0; 8])).max(0) as u64;
            if amount_atomic == 0
                || timelock == 0
                || !crate::core::keys::is_valid_swap_hash160(&hash160)
                || sid_arr == [0u8; 32]
                || data[34..66] == [0u8; 32]
                || data[66..98] == [0u8; 32]
                || data[34..66] == data[66..98]
                || token != self.usdc_mint
                || !self.has_canonical_escrow_ata(&sid_arr, &data[130..162])
            {
                continue;
            }
            let now_sec = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
            list.push(SolanaSwapOrder {
                swap_id, sender, receiver, token,
                amount_usdc: crate::core::units::atomic_to_usdc(amount_atomic),
                amount_atomic, hash160, timelock,
                claimed: false, refunded: false, created_at: now_sec, tx_signature: None,
            });
        }
        Ok(list)
    }

    async fn fetch_swap_pda_snapshot(
        &self,
        swap_id: [u8; 32],
    ) -> Result<Option<(u8, [u8; 32], [u8; 32], u64, [u8; 20], u64)>, String> {
        if swap_id == [0u8; 32] {
            return Err("Invalid all-zero swap ID".to_string());
        }
        let (swap_pda_b58, _bump) =
            super::pda::find_program_address(&[b"htlc_swap", &swap_id], &self.program_id)?;
        let res = self
            .send_rpc(
                "getAccountInfo",
                json!([swap_pda_b58, { "encoding": "base64", "commitment": self.commitment() }]),
            )
            .await?;
        let Some(val_opt) = res.get("value").filter(|v| !v.is_null()) else {
            return Ok(None);
        };
        let data_b64 = val_opt
            .get("data")
            .and_then(|d| d.as_array())
            .and_then(|a| a.first())
            .and_then(|s| s.as_str())
            .ok_or_else(|| "Failed to fetch swap PDA data".to_string())?;
        use base64::Engine;
        let data = base64::engine::general_purpose::STANDARD
            .decode(data_b64)
            .map_err(|e| format!("Base64 decode failed: {}", e))?;
        if data.len() < 231 || data[0] != 1 {
            return Err("Swap PDA account not active or invalid".to_string());
        }
        if data[2..34] != swap_id {
            return Err("Swap PDA account data swap_id mismatch".to_string());
        }
        if crate::core::keys::base58_encode(&data[98..130]) != self.usdc_mint {
            return Err("Swap PDA token mint does not match expected USDC mint".to_string());
        }
        if !self.has_canonical_escrow_ata(&swap_id, &data[130..162]) {
            return Err("Swap PDA contains non-canonical escrow token account".to_string());
        }
        let (mut sender, mut receiver, mut hash160) = ([0u8; 32], [0u8; 32], [0u8; 20]);
        sender.copy_from_slice(&data[34..66]);
        receiver.copy_from_slice(&data[66..98]);
        hash160.copy_from_slice(&data[170..190]);
        if !crate::core::keys::is_valid_swap_hash160(&hash160) {
            return Err("Swap PDA contains invalid or zero-secret hash160".to_string());
        }
        if sender == [0u8; 32] || receiver == [0u8; 32] || sender == receiver {
            return Err("Swap PDA contains invalid sender or receiver".to_string());
        }
        let amount_atomic = u64::from_le_bytes(data[162..170].try_into().unwrap_or([0; 8]));
        let timelock = i64::from_le_bytes(data[190..198].try_into().unwrap_or([0; 8])).max(0) as u64;
        Ok(Some((data[1], sender, receiver, amount_atomic, hash160, timelock)))
    }

    async fn read_swap_pda_terms(&self, swap_id: [u8; 32], require_active: bool) -> Result<([u8; 32], [u8; 32], u64, [u8; 20], u64), String> {
        let Some((status, sender, receiver, amount_atomic, hash160, timelock)) =
            self.fetch_swap_pda_snapshot(swap_id).await?
        else {
            return Err("Swap PDA account not found".to_string());
        };
        if require_active && status != 1 {
            return Err("Swap PDA account not active or invalid".to_string());
        }
        Ok((sender, receiver, amount_atomic, hash160, timelock))
    }

    /// Returns `Some((status_byte, timelock))` when the swap PDA exists on-chain, or `None` if absent/closed.
    pub async fn get_swap_pda_status_and_timelock(&self, swap_id: [u8; 32]) -> Result<Option<(u8, u64)>, String> {
        Ok(self
            .fetch_swap_pda_snapshot(swap_id)
            .await?
            .map(|(status, _, _, _, _, timelock)| (status, timelock)))
    }

    /// Fetches active on-chain Solana swap claim terms `(receiver, amount_atomic, hash160, timelock)`.
    pub async fn get_swap_claim_terms(&self, swap_id: [u8; 32]) -> Result<([u8; 32], u64, [u8; 20], u64), String> {
        let (_, recv, amt, h160, tl) = self.read_swap_pda_terms(swap_id, true).await?;
        Ok((recv, amt, h160, tl))
    }

    /// Fetches on-chain sender and receiver pubkeys (32 bytes each) from the Solana Swap PDA.
    pub async fn get_swap_parties(&self, swap_id: [u8; 32]) -> Result<([u8; 32], [u8; 32]), String> {
        let (sender, recv, _, _, _) = self.read_swap_pda_terms(swap_id, false).await?;
        Ok((sender, recv))
    }

    /// Fetches the on-chain receiver pubkey (32 bytes) from the Solana Swap PDA.
    pub async fn get_swap_receiver(&self, swap_id: [u8; 32]) -> Result<[u8; 32], String> {
        self.get_swap_parties(swap_id).await.map(|(_, r)| r)
    }

    /// Fetches the on-chain sender pubkey (32 bytes) from the Solana Swap PDA.
    pub async fn get_swap_sender(&self, swap_id: [u8; 32]) -> Result<[u8; 32], String> {
        self.get_swap_parties(swap_id).await.map(|(s, _)| s)
    }
}

#[cfg(test)]
mod claim_extraction_tests {
    use super::*;

    fn mk_claim_ix_data(swap_id: [u8; 32], secret: [u8; 32]) -> String {
        let mut raw = Vec::with_capacity(65);
        raw.push(1u8); // ClaimSwap tag
        raw.extend_from_slice(&swap_id);
        raw.extend_from_slice(&secret);
        crate::core::keys::base58_encode(&raw)
    }

    #[test]
    fn test_extract_claim_secrets_from_tx_value_handles_log_truncation_cpi_and_multi_ix() {
        let program_id = "Ei25k7xHyc21E5XffxvHpiJHNdwaiXF4TEpnVZv6EjKt";
        let decoy_sec = [0x11u8; 32];
        let real_sec = [0x42u8; 32];
        let cpi_sec = [0x77u8; 32];

        // 1. Unindexed (null) tx MUST return Err so poll_recent_claim_secrets retries later.
        assert!(
            SolanaWatcher::extract_claim_secrets_from_tx_value(&serde_json::Value::Null, program_id, "sig0")
                .is_err()
        );

        // 2. Truncated/empty logs + multi-ix decoy + inner CPI ClaimSwap: ALL secrets extracted!
        let tx = json!({
            "meta": {
                "err": null,
                "logMessages": ["Program log: truncated..."],
                "loadedAddresses": { "writable": [], "readonly": [program_id] },
                "innerInstructions": [{
                    "index": 0,
                    "instructions": [{
                        "programIdIndex": 1,
                        "data": mk_claim_ix_data([0x03u8; 32], cpi_sec)
                    }]
                }]
            },
            "transaction": {
                "message": {
                    "accountKeys": ["11111111111111111111111111111111"],
                    "instructions": [
                        { "programIdIndex": 1, "data": mk_claim_ix_data([0x01u8; 32], decoy_sec) },
                        { "programIdIndex": 1, "data": mk_claim_ix_data([0x02u8; 32], real_sec) }
                    ]
                }
            }
        });
        let extracted = SolanaWatcher::extract_claim_secrets_from_tx_value(&tx, program_id, "sig1")
            .expect("valid tx must succeed");
        assert!(extracted.contains(&hex::encode(decoy_sec)));
        assert!(extracted.contains(&hex::encode(real_sec)));
        assert!(extracted.contains(&hex::encode(cpi_sec)));
        assert_eq!(extracted.len(), 3);
    }
}

