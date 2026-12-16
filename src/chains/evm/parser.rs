use super::types::{BaseSwapOrder, EvmWatcher, TOPIC_SWAP_CLAIMED, TOPIC_SWAP_CREATED};

/// Strictly decodes an ABI-encoded 32-byte boolean hex word (`0{63}[01]`).
pub fn parse_abi_bool_word(word_hex: &str) -> Result<bool, String> {
    let bytes = word_hex.as_bytes();
    if bytes.len() != 64 || !bytes[..63].iter().all(|&b| b == b'0') {
        return Err("Malformed ABI boolean word".to_string());
    }
    match bytes[63] {
        b'0' => Ok(false),
        b'1' => Ok(true),
        _ => Err("Invalid ABI boolean value".to_string()),
    }
}

impl EvmWatcher {
    fn has_valid_contract_log_addr(&self, log: &serde_json::Value) -> bool {
        log.get("address")
            .and_then(|a| a.as_str())
            .map(|a| a.trim().eq_ignore_ascii_case(self.contract_addr.trim()))
            .unwrap_or(false)
    }

    #[cfg(test)]
    pub(crate) fn parse_claimed_log(&self, log: &serde_json::Value) -> Option<(String, Vec<u8>)> {
        let (swap_id, secret, _block_num) = self.parse_claimed_log_with_block(log)?;
        Some((swap_id, secret))
    }

    pub(crate) fn parse_claimed_log_with_block(
        &self,
        log: &serde_json::Value,
    ) -> Option<(String, Vec<u8>, Option<u64>)> {
        if log.get("removed").and_then(|r| r.as_bool()).unwrap_or(false) {
            return None;
        }
        if !self.has_valid_contract_log_addr(log) {
            return None;
        }
        let topics = log.get("topics")?.as_array()?;
        if topics.len() < 2 {
            return None;
        }
        if !topics.first()?.as_str()?.eq_ignore_ascii_case(TOPIC_SWAP_CLAIMED) {
            return None;
        }

        let swap_id = topics.get(1)?.as_str()?.to_string();
        let clean_sid = swap_id.strip_prefix("0x").unwrap_or(&swap_id);
        if clean_sid.len() != 64 || clean_sid.chars().all(|c| c == '0') || hex::decode(clean_sid).is_err() {
            return None;
        }
        let data = log.get("data")?.as_str()?.strip_prefix("0x")?;
        // ABI encoding for bytes secret:
        // data[0..64]: offset (0x20 = 32)
        // data[64..128]: length (0x20 = 32 bytes)
        // data[128..192]: 32-byte secret
        if data.len() < 192 || !data.is_ascii() || !data[0..192].bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let offset = usize::from_str_radix(&data[0..64], 16).ok()?;
        let preimage_len = usize::from_str_radix(&data[64..128], 16).ok()?;
        if offset == 32 && preimage_len == 32 {
            let preimage_hex = &data[128..192];
            if let Ok(bytes) = hex::decode(preimage_hex) {
                if bytes.len() == 32 && !bytes.iter().all(|&b| b == 0) {
                    let block_num = log
                        .get("blockNumber")
                        .and_then(|v| v.as_str())
                        .and_then(|s| u64::from_str_radix(crate::core::strip_0x_prefix(s), 16).ok());
                    return Some((swap_id, bytes, block_num));
                }
            }
        }
        None
    }

    fn parse_created_log_static(&self, log: &serde_json::Value) -> Option<BaseSwapOrder> {
        if log.get("removed").and_then(|r| r.as_bool()).unwrap_or(false) {
            return None;
        }
        if !self.has_valid_contract_log_addr(log) {
            return None;
        }
        let topics = log.get("topics")?.as_array()?;
        if topics.len() < 4 {
            return None;
        }
        if !topics.first()?.as_str()?.eq_ignore_ascii_case(TOPIC_SWAP_CREATED) {
            return None;
        }

        let swap_id = topics.get(1)?.as_str()?.to_string();
        let clean_sid = swap_id.strip_prefix("0x").unwrap_or(&swap_id);
        if clean_sid.len() != 64 || clean_sid.chars().all(|c| c == '0') || hex::decode(clean_sid).is_err() {
            return None;
        }
        let sender_topic = topics.get(2)?.as_str()?;
        let clean_sender_topic = sender_topic.strip_prefix("0x").unwrap_or(sender_topic);
        if clean_sender_topic.len() != 64
            || !clean_sender_topic.bytes().all(|b| b.is_ascii_hexdigit())
            || !clean_sender_topic[0..24].bytes().all(|b| b == b'0')
        {
            return None;
        }
        let sender = format!("0x{}", &clean_sender_topic[24..64]);

        let beneficiary_topic = topics.get(3)?.as_str()?;
        let clean_ben_topic = beneficiary_topic.strip_prefix("0x").unwrap_or(beneficiary_topic);
        if clean_ben_topic.len() != 64
            || !clean_ben_topic.bytes().all(|b| b.is_ascii_hexdigit())
            || !clean_ben_topic[0..24].bytes().all(|b| b == b'0')
        {
            return None;
        }
        let beneficiary = format!("0x{}", &clean_ben_topic[24..64]);

        let data = log.get("data")?.as_str()?.strip_prefix("0x")?;
        if data.len() < 256
            || !data[0..256].bytes().all(|b| b.is_ascii_hexdigit())
            || !data[0..24].bytes().all(|b| b == b'0')
            || !data[168..192].bytes().all(|b| b == b'0')
        {
            return None;
        }

        let token = format!("0x{}", &data[24..64]);
        let amount_hex = &data[64..128];
        let amount_atoms = u64::from_str_radix(amount_hex, 16).unwrap_or(0);
        let amount_usdc = crate::core::units::atomic_to_usdc(amount_atoms);

        let hash160_hex = &data[128..168];
        let mut hash160 = [0u8; 20];
        if let Ok(bytes) = hex::decode(hash160_hex) {
            if bytes.len() == 20 {
                hash160.copy_from_slice(&bytes);
            }
        }

        let timelock_hex = &data[192..256];
        let timelock = u32::from_str_radix(timelock_hex, 16).unwrap_or(0);

        if amount_atoms == 0
            || timelock == 0
            || !crate::core::keys::is_valid_swap_hash160(&hash160)
            || token == "0x0000000000000000000000000000000000000000"
            || sender == "0x0000000000000000000000000000000000000000"
            || beneficiary == "0x0000000000000000000000000000000000000000"
            || sender.eq_ignore_ascii_case(&beneficiary)
            || sender.eq_ignore_ascii_case(&self.contract_addr)
            || beneficiary.eq_ignore_ascii_case(&self.contract_addr)
            || beneficiary.eq_ignore_ascii_case(&token)
        {
            return None;
        }

        let tx_hash = log
            .get("transactionHash")
            .and_then(|h| h.as_str())
            .map(|s| s.to_string());

        Some(BaseSwapOrder {
            swap_id,
            sender,
            beneficiary,
            token,
            amount_usdc,
            hash160,
            timelock,
            claimed: false,
            refunded: false,
            tx_hash,
        })
    }

    pub(crate) async fn parse_created_log_checked(
        &self,
        log: &serde_json::Value,
    ) -> Result<Option<BaseSwapOrder>, String> {
        let Some(mut order) = self.parse_created_log_static(log) else {
            return Ok(None);
        };
        match self.query_swap_status(&order.swap_id).await {
            Ok((claimed, refunded)) => {
                order.claimed = claimed;
                order.refunded = refunded;
                Ok(Some(order))
            }
            Err(e) if e.contains("does not exist on BaseHTLC") => Ok(None),
            Err(e) => Err(e),
        }
    }

    #[cfg(test)]
    pub(crate) async fn parse_created_log(&self, log: &serde_json::Value) -> Option<BaseSwapOrder> {
        self.parse_created_log_checked(log).await.ok().flatten()
    }

    /// Queries on-chain status of a specific swapId in HTLC contract.
    pub async fn query_swap_status(&self, swap_id: &str) -> Result<(bool, bool), String> {
        let clean_id = swap_id.strip_prefix("0x").unwrap_or(swap_id).trim();
        if clean_id.len() != 64 || clean_id.chars().all(|c| c == '0') || hex::decode(clean_id).is_err() {
            return Err("Invalid 32-byte hex swap ID for query_swap_status".to_string());
        }
        let call_data = format!("0xeb84e7f2{}", clean_id);

        let payload = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "eth_call",
            "params": [{
                "to": self.contract_addr,
                "data": call_data
            }, "latest"]
        });

        let body = self.send_rpc_with_failover(&payload).await?;
        let res_hex = body
            .get("result")
            .and_then(|r| r.as_str())
            .unwrap_or("")
            .strip_prefix("0x")
            .unwrap_or("");

        if res_hex.len() >= 512 && res_hex.is_ascii() {
            let sender_word = &res_hex[0..64];
            let clean_sender = sender_word.trim_start_matches('0');
            if clean_sender.is_empty() {
                return Err("Swap does not exist on BaseHTLC (sender is zero address)".to_string());
            }
            let claimed = parse_abi_bool_word(&res_hex[384..448])?;
            let refunded = parse_abi_bool_word(&res_hex[448..512])?;
            return Ok((claimed, refunded));
        }

        Err(format!(
            "Truncated or empty eth_call swaps() response (got {} hex chars, expected >= 512)",
            res_hex.len()
        ))
    }
}

#[cfg(test)]
mod utf8_guard_tests {
    use super::*;
    use crate::chains::ChainId;

    #[test]
    fn test_parse_claimed_log_rejects_multibyte_utf8_without_panicking() {
        let (tx, _rx) = tokio::sync::broadcast::channel(4);
        let watcher = EvmWatcher::new(
            ChainId::BaseSepolia,
            "https://sepolia.base.org".to_string(),
            "0x1111111111111111111111111111111111111111".to_string(),
            tx,
        );
        // 65 3-byte UTF-8 chars = 195 bytes (>= 192), where byte index 64 falls mid-codepoint!
        let multibyte = format!("0x{}", "€".repeat(65));
        let log = serde_json::json!({
            "address": "0x1111111111111111111111111111111111111111",
            "removed": false,
            "topics": [TOPIC_SWAP_CLAIMED, format!("0x{}", "aa".repeat(32))],
            "data": multibyte
        });
        assert!(watcher.parse_claimed_log_with_block(&log).is_none());
    }
}

