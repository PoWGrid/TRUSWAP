use std::collections::HashSet;
use serde_json::json;

use crate::chains::evm::types::{EvmWatcher, TOPIC_SWAP_CLAIMED, TOPIC_SWAP_CREATED};
use super::super::rpc::extract_clean_hex;
use super::super::EvmSigner;

/// Formats a normalized 40-hex lowercase EVM address into a 32-byte `0x`-padded log topic.
pub(crate) fn format_sender_topic(clean_addr_40: &str) -> String {
    format!("0x{:0>64}", clean_addr_40.to_lowercase())
}

/// Filters raw `SwapCreated` JSON logs down to valid, non-removed swap IDs created by `own_senders`.
pub(crate) fn extract_matching_sender_swap_ids(
    logs: &[serde_json::Value],
    expected_contract: &str,
    own_senders_clean_40: &[String],
) -> Vec<String> {
    let expected_contract_clean = crate::core::strip_0x_prefix(expected_contract).to_lowercase();
    let mut seen = HashSet::new();
    let mut out = Vec::new();

    for log in logs {
        if log.get("removed").and_then(|r| r.as_bool()).unwrap_or(false) {
            continue;
        }
        let Some(log_addr) = log.get("address").and_then(|a| a.as_str()) else {
            continue;
        };
        if !crate::core::strip_0x_prefix(log_addr).eq_ignore_ascii_case(&expected_contract_clean) {
            continue;
        }
        let Some(topics) = log.get("topics").and_then(|t| t.as_array()) else {
            continue;
        };
        if topics.len() < 4 {
            continue;
        }
        let Some(t0) = topics.first().and_then(|v| v.as_str()) else {
            continue;
        };
        if !t0.eq_ignore_ascii_case(TOPIC_SWAP_CREATED) {
            continue;
        }
        let Some(t1) = topics.get(1).and_then(|v| v.as_str()) else {
            continue;
        };
        let clean_sid = crate::core::strip_0x_prefix(t1).to_lowercase();
        if clean_sid.len() != 64
            || clean_sid.bytes().all(|b| b == b'0')
            || hex::decode(&clean_sid).is_err()
        {
            continue;
        }
        let Some(t2) = topics.get(2).and_then(|v| v.as_str()) else {
            continue;
        };
        let clean_sender = crate::core::strip_0x_prefix(t2).to_lowercase();
        if clean_sender.len() != 64
            || !clean_sender.is_ascii()
            || !clean_sender.bytes().all(|b| b.is_ascii_hexdigit())
            || !clean_sender[0..24].bytes().all(|b| b == b'0')
        {
            continue;
        }
        let sender_40 = &clean_sender[24..64];
        if !own_senders_clean_40.iter().any(|own| own == sender_40) {
            continue;
        }
        let canonical_sid = format!("0x{}", clean_sid);
        if seen.insert(canonical_sid.clone()) {
            out.push(canonical_sid);
        }
    }
    out
}

impl EvmSigner {
    async fn fetch_latest_block_number(&self) -> Result<u64, String> {
        let bn_payload = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "eth_blockNumber",
            "params": []
        });
        let bn_res = self.send_rpc(&bn_payload).await?;
        let bn_hex = extract_clean_hex(&bn_res, "eth_blockNumber")?;
        u64::from_str_radix(bn_hex, 16)
            .map_err(|e| format!("Invalid eth_blockNumber hex: {}", e))
    }

    /// Scans Base HTLC `eth_getLogs` descending across `lookback_blocks` in <= 500 block chunks,
    /// automatically halving down to 25 blocks on range limits and stopping early if `on_logs` returns `Some`.
    async fn scan_htlc_logs_desc<T, F>(
        &self,
        topics: &serde_json::Value,
        latest_block: u64,
        lookback_blocks: u64,
        req_id: u64,
        mut on_logs: F,
    ) -> Result<Option<T>, String>
    where
        F: FnMut(&[serde_json::Value]) -> Option<T>,
    {
        const MIN_CHUNK_BLOCKS: u64 = 25;
        let min_block = latest_block.saturating_sub(lookback_blocks);
        let mut chunk_size: u64 = 500;
        let mut to_block = latest_block;

        loop {
            let from_block = to_block.saturating_sub(chunk_size - 1).max(min_block);
            let payload = json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "method": "eth_getLogs",
                "params": [{
                    "address": &self.htlc_contract,
                    "fromBlock": format!("0x{:x}", from_block),
                    "toBlock": format!("0x{:x}", to_block),
                    "topics": topics
                }]
            });

            match self.send_rpc(&payload).await {
                Ok(res) => {
                    let Some(logs) = res.get("result").and_then(|r| r.as_array()) else {
                        if let Some(smaller) =
                            EvmWatcher::next_halved_log_chunk(chunk_size, MIN_CHUNK_BLOCKS)
                        {
                            chunk_size = smaller;
                            continue;
                        }
                        return Err(format!(
                            "eth_getLogs [0x{:x}..0x{:x}] missing result array",
                            from_block, to_block
                        ));
                    };
                    if let Some(found) = on_logs(logs) {
                        return Ok(Some(found));
                    }
                }
                Err(e) => {
                    if let Some(smaller) =
                        EvmWatcher::next_halved_log_chunk(chunk_size, MIN_CHUNK_BLOCKS)
                    {
                        tracing::warn!(
                            "[EVM-SIGNER] eth_getLogs [0x{:x}..0x{:x}] failed ({}), halving chunk {} -> {}",
                            from_block, to_block, e, chunk_size, smaller
                        );
                        chunk_size = smaller;
                        continue;
                    }
                    return Err(format!(
                        "eth_getLogs [0x{:x}..0x{:x}] failed: {}",
                        from_block, to_block, e
                    ));
                }
            }

            if from_block <= min_block {
                break;
            }
            to_block = from_block.saturating_sub(1);
        }

        Ok(None)
    }

    /// Scans recent Base HTLC `SwapCreated` logs for swaps whose indexed `sender` matches any local address.
    pub async fn scan_sender_created_swap_ids(
        &self,
        sender_addrs: &[String],
        lookback_blocks: u64,
    ) -> Result<Vec<String>, String> {
        let mut clean_senders: Vec<String> = Vec::new();
        for addr in sender_addrs {
            if let Ok(clean) = Self::validate_evm_addr_hex(addr, true) {
                if !clean_senders.contains(&clean) {
                    clean_senders.push(clean);
                }
            }
        }
        if clean_senders.is_empty() {
            return Ok(Vec::new());
        }

        let latest_block = self.fetch_latest_block_number().await?;
        let mut seen = HashSet::new();
        let mut discovered = Vec::new();

        for sender_clean in &clean_senders {
            let sender_topic = format_sender_topic(sender_clean);
            let single_sender = std::slice::from_ref(sender_clean);
            let topics = json!([TOPIC_SWAP_CREATED, serde_json::Value::Null, sender_topic]);
            self.scan_htlc_logs_desc::<(), _>(&topics, latest_block, lookback_blocks, 2, |logs| {
                for sid in extract_matching_sender_swap_ids(logs, &self.htlc_contract, single_sender) {
                    if seen.insert(sid.clone()) {
                        discovered.push(sid);
                    }
                }
                None
            })
            .await?;
        }

        Ok(discovered)
    }

    /// Recovers the 32-byte claimed preimage for `swap_id_hex`.
    /// First performs an O(1) `eth_call` to `BaseHTLC.swaps(swapId)` storage (works across arbitrary age
    /// without scanning log chunks); falls back to scanning `SwapClaimed` logs only if `eth_call` fails.
    pub async fn resolve_claimed_preimage(
        &self,
        swap_id_hex: &str,
        expected_hash160: &[u8; 20],
        lookback_blocks: u64,
    ) -> Result<Option<[u8; 32]>, String> {
        let clean_sid = crate::core::strip_0x_prefix(swap_id_hex).to_lowercase();
        if clean_sid.len() != 64 || clean_sid.bytes().all(|b| b == b'0') || hex::decode(&clean_sid).is_err() {
            return Ok(None);
        }
        if let Ok(Some(res_hex)) = self.fetch_swap_words(&clean_sid).await {
            if let Ok(claimed) = crate::chains::evm::parser::parse_abi_bool_word(&res_hex[384..448]) {
                if claimed {
                    if let Some(secret) = extract_secret_from_swaps_abi(&res_hex, expected_hash160) {
                        return Ok(Some(secret));
                    }
                } else {
                    return Ok(None);
                }
            }
        }
        let sid_topic = format!("0x{}", clean_sid);
        let latest_block = self.fetch_latest_block_number().await?;
        let topics = json!([TOPIC_SWAP_CLAIMED, sid_topic]);

        self.scan_htlc_logs_desc(&topics, latest_block, lookback_blocks, 3, |logs| {
            extract_claimed_preimage(logs, &self.htlc_contract, &clean_sid, expected_hash160)
        })
        .await
    }
}

/// Decodes the dynamic `bytes secret` return field (word 8 offset) from `BaseHTLC.swaps(bytes32)`.
pub(crate) fn extract_secret_from_swaps_abi(
    res_hex: &str,
    expected_hash160: &[u8; 20],
) -> Option<[u8; 32]> {
    if res_hex.len() < 576 || !res_hex.is_ascii() || !res_hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let byte_offset = usize::from_str_radix(&res_hex[512..576], 16).ok()?;
    let hex_offset = byte_offset.checked_mul(2)?;
    let data_start = hex_offset.checked_add(64)?;
    let data_end = data_start.checked_add(64)?;
    if res_hex.len() < data_end {
        return None;
    }
    let secret_len = usize::from_str_radix(&res_hex[hex_offset..data_start], 16).ok()?;
    if secret_len != 32 {
        return None;
    }
    let bytes = hex::decode(&res_hex[data_start..data_end]).ok()?;
    let arr: [u8; 32] = bytes.as_slice().try_into().ok()?;
    if arr != [0u8; 32] && crate::core::keys::hash160(&arr) == *expected_hash160 {
        Some(arr)
    } else {
        None
    }
}

/// Extracts and verifies a 32-byte preimage from `SwapClaimed` event logs matching `clean_sid` and `expected_hash160`.
pub(crate) fn extract_claimed_preimage(
    logs: &[serde_json::Value],
    expected_contract: &str,
    clean_sid: &str,
    expected_hash160: &[u8; 20],
) -> Option<[u8; 32]> {
    let expected_contract_clean = crate::core::strip_0x_prefix(expected_contract).to_lowercase();
    for log in logs {
        if log.get("removed").and_then(|r| r.as_bool()).unwrap_or(false) {
            continue;
        }
        let Some(log_addr) = log.get("address").and_then(|a| a.as_str()) else {
            continue;
        };
        if !crate::core::strip_0x_prefix(log_addr).eq_ignore_ascii_case(&expected_contract_clean) {
            continue;
        }
        let Some(topics) = log.get("topics").and_then(|t| t.as_array()) else {
            continue;
        };
        if topics.len() < 2 {
            continue;
        }
        let Some(t0) = topics.first().and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(t1) = topics.get(1).and_then(|v| v.as_str()) else {
            continue;
        };
        if !t0.eq_ignore_ascii_case(TOPIC_SWAP_CLAIMED)
            || !crate::core::strip_0x_prefix(t1).eq_ignore_ascii_case(clean_sid)
        {
            continue;
        }
        let Some(data) = log.get("data").and_then(|d| d.as_str()) else {
            continue;
        };
        let data = crate::core::strip_0x_prefix(data);
        if data.len() < 192 || !data.is_ascii() || !data[0..192].bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let Ok(offset) = usize::from_str_radix(&data[0..64], 16) else {
            continue;
        };
        let Ok(preimage_len) = usize::from_str_radix(&data[64..128], 16) else {
            continue;
        };
        if offset == 32 && preimage_len == 32 {
            if let Ok(bytes) = hex::decode(&data[128..192]) {
                if let Ok(arr) = <[u8; 32]>::try_from(bytes.as_slice()) {
                    if arr != [0u8; 32] && crate::core::keys::hash160(&arr) == *expected_hash160 {
                        return Some(arr);
                    }
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{extract_claimed_preimage, extract_matching_sender_swap_ids, format_sender_topic};
    use crate::chains::evm::types::{TOPIC_SWAP_CLAIMED, TOPIC_SWAP_CREATED};

    #[test]
    fn extract_matching_sender_swap_ids_filters_ownership_contract_and_removed() {
        let contract = "0x1111111111111111111111111111111111111111";
        let own_sender = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let other_sender = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let beneficiary = format_sender_topic("cccccccccccccccccccccccccccccccccccccccc");
        let sid_valid = "0x1234567890abcdef1234567890abcdef1234567890abcdef1234567890abcdef";
        let sid_other_sender = "0x2222222222222222222222222222222222222222222222222222222222222222";
        let sid_wrong_contract = "0x3333333333333333333333333333333333333333333333333333333333333333";
        let sid_removed = "0x4444444444444444444444444444444444444444444444444444444444444444";

        let logs = vec![
            json!({
                "address": contract,
                "removed": false,
                "topics": [TOPIC_SWAP_CREATED, sid_valid, format_sender_topic(own_sender), beneficiary]
            }),
            json!({
                "address": contract,
                "removed": false,
                "topics": [TOPIC_SWAP_CREATED, sid_other_sender, format_sender_topic(other_sender), beneficiary]
            }),
            json!({
                "address": "0x9999999999999999999999999999999999999999",
                "removed": false,
                "topics": [TOPIC_SWAP_CREATED, sid_wrong_contract, format_sender_topic(own_sender), beneficiary]
            }),
            json!({
                "address": contract,
                "removed": true,
                "topics": [TOPIC_SWAP_CREATED, sid_removed, format_sender_topic(own_sender), beneficiary]
            }),
            json!({
                "address": contract,
                "removed": false,
                "topics": [TOPIC_SWAP_CREATED, "0x0000000000000000000000000000000000000000000000000000000000000000", format_sender_topic(own_sender), beneficiary]
            }),
        ];

        let out = extract_matching_sender_swap_ids(&logs, contract, &[own_sender.to_string()]);
        assert_eq!(out, vec![sid_valid.to_string()]);
    }

    #[test]
    fn extract_claimed_preimage_verifies_hash160_and_contract() {
        let contract = "0x1111111111111111111111111111111111111111";
        let sid = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let secret = [0x42u8; 32];
        let wrong_secret = [0x13u8; 32];
        let expected_h160 = crate::core::keys::hash160(&secret);
        let mk_data = |sec: &[u8; 32]| format!("0x{:0>64}{:0>64}{}", "20", "20", hex::encode(sec));

        let logs = vec![
            json!({
                "address": contract,
                "removed": false,
                "topics": [TOPIC_SWAP_CLAIMED, format!("0x{}", sid)],
                "data": mk_data(&wrong_secret)
            }),
            json!({
                "address": "0x2222222222222222222222222222222222222222",
                "removed": false,
                "topics": [TOPIC_SWAP_CLAIMED, format!("0x{}", sid)],
                "data": mk_data(&secret)
            }),
            json!({
                "address": contract,
                "removed": false,
                "topics": [TOPIC_SWAP_CLAIMED, format!("0x{}", sid)],
                "data": mk_data(&secret)
            }),
        ];

        assert_eq!(
            extract_claimed_preimage(&logs, contract, sid, &expected_h160),
            Some(secret)
        );
    }

    #[test]
    fn extract_secret_from_swaps_abi_decodes_dynamic_bytes_word() {
        let secret = [0x7bu8; 32];
        let expected_h160 = crate::core::keys::hash160(&secret);
        // 8 static words + word 8 offset (0x120 = 288 bytes) + length (0x20 = 32) + secret
        let abi = format!(
            "{}{:0>64}{:0>64}{:0>64}{:0>64}{}",
            "0".repeat(384),
            "1",
            "0",
            "120",
            "20",
            hex::encode(secret)
        );
        assert_eq!(
            super::extract_secret_from_swaps_abi(&abi, &expected_h160),
            Some(secret)
        );
        let wrong_h160 = [0x99u8; 20];
        assert_eq!(super::extract_secret_from_swaps_abi(&abi, &wrong_h160), None);
    }
}
