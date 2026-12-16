use serde_json::json;

use crate::chains::evm::signer::EvmSigner;

/// Extracts canonical 0x-prefixed `swapId` and funding terms from a `SwapCreated` log if it matches
/// HTLC contract, USDC token contract, secret hash160, participant address, and optional role/amount constraints.
#[allow(clippy::too_many_arguments)]
pub(crate) fn extract_matching_usdc_swap_id_filtered(
    log: &serde_json::Value,
    htlc_contract: &str,
    usdc_contract: &str,
    clean_hash: &str,
    our_addr: &str,
    min_amount_atomic: u64,
    require_sender: Option<&str>,
    require_beneficiary: Option<&str>,
) -> Option<String> {
    if log.get("removed").and_then(|r| r.as_bool()).unwrap_or(false) {
        return None;
    }
    let addr = log.get("address").and_then(|a| a.as_str())?;
    if !addr.trim().eq_ignore_ascii_case(htlc_contract.trim()) {
        return None;
    }
    let t = log.get("topics").and_then(|t| t.as_array())?;
    if t.len() < 4 || !t[0].as_str().map(|s| s.eq_ignore_ascii_case(crate::chains::evm::types::TOPIC_SWAP_CREATED)).unwrap_or(false) {
        return None;
    }
    let data_str = log.get("data").and_then(|d| d.as_str()).unwrap_or("");
    let clean_data = crate::core::strip_0x_prefix(data_str);
    if clean_data.len() < 256 || !clean_data.bytes().all(|b| b.is_ascii_hexdigit())
        || !clean_data[0..24].chars().all(|c| c == '0') || !clean_data[168..192].chars().all(|c| c == '0') {
        return None;
    }
    let event_token = format!("0x{}", &clean_data[24..64]);
    if !event_token.eq_ignore_ascii_case(usdc_contract.trim()) || !clean_data[128..168].eq_ignore_ascii_case(clean_hash) {
        return None;
    }
    let clean_amt = clean_data[64..128].trim_start_matches('0');
    let amount_atomic = if clean_amt.is_empty() {
        0u128
    } else {
        u128::from_str_radix(clean_amt, 16).ok()?
    };
    if amount_atomic == 0 || amount_atomic < min_amount_atomic as u128 {
        return None;
    }
    let b_hex = crate::core::strip_0x_prefix(t[3].as_str()?);
    let s_hex = crate::core::strip_0x_prefix(t[2].as_str()?);
    if b_hex.len() != 64 || s_hex.len() != 64 || !b_hex.bytes().all(|b| b.is_ascii_hexdigit())
        || !s_hex.bytes().all(|b| b.is_ascii_hexdigit())
        || !b_hex[0..24].chars().all(|c| c == '0') || !s_hex[0..24].chars().all(|c| c == '0') {
        return None;
    }
    let benef = format!("0x{}", &b_hex[24..64]);
    let snd = format!("0x{}", &s_hex[24..64]);
    if let Some(req_s) = require_sender {
        if !snd.eq_ignore_ascii_case(req_s.trim()) {
            return None;
        }
    }
    if let Some(req_b) = require_beneficiary {
        if !benef.eq_ignore_ascii_case(req_b.trim()) {
            return None;
        }
    }
    if require_sender.is_none()
        && require_beneficiary.is_none()
        && !benef.eq_ignore_ascii_case(our_addr)
        && !snd.eq_ignore_ascii_case(our_addr)
    {
        return None;
    }
    let c_sid = crate::core::strip_0x_prefix(t[1].as_str()?);
    (c_sid.len() == 64 && !c_sid.chars().all(|c| c == '0') && hex::decode(c_sid).is_ok())
        .then(|| format!("0x{}", c_sid.to_ascii_lowercase()))
}

/// Extracts canonical 0x-prefixed `swapId` from a `SwapCreated` log if it matches
/// HTLC contract, USDC token contract, secret hash160, and our participant address.
#[cfg(test)]
pub(crate) fn extract_matching_usdc_swap_id(
    log: &serde_json::Value,
    htlc_contract: &str,
    usdc_contract: &str,
    clean_hash: &str,
    our_addr: &str,
) -> Option<String> {
    extract_matching_usdc_swap_id_filtered(
        log,
        htlc_contract,
        usdc_contract,
        clean_hash,
        our_addr,
        1,
        None,
        None,
    )
}

impl EvmSigner {
    pub(crate) async fn fetch_swap_words(&self, swap_id_hex: &str) -> Result<Option<String>, String> {
        let clean_id = crate::core::strip_0x_prefix(swap_id_hex);
        if clean_id.len() != 64 || clean_id.chars().all(|c| c == '0') || hex::decode(clean_id).is_err() {
            return Err("Invalid 32-byte hex swap ID".to_string());
        }
        let payload = json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "eth_call",
            "params": [{ "to": self.htlc_contract, "data": format!("0xeb84e7f2{}", clean_id) }, "latest"]
        });
        let body = self.send_rpc(&payload).await?;
        let clean = crate::chains::evm::signer::rpc::extract_clean_hex(&body, "eth_call BaseHTLC.swaps")?;
        if clean.len() < 512 || !clean.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!("Malformed eth_call BaseHTLC.swaps response length={}", clean.len()));
        }
        if clean[0..64].trim_start_matches('0').is_empty() {
            return Ok(None);
        }
        Ok(Some(clean.to_string()))
    }

    /// Queries on-chain pre-flight details `(claimed, refunded, timelock, hash160)` from BaseHTLC.
    pub async fn query_swap_claim_preflight(&self, swap_id_hex: &str) -> Result<Option<(bool, bool, u64, [u8; 20])>, String> {
        let Some(res_hex) = self.fetch_swap_words(swap_id_hex).await? else { return Ok(None); };
        let claimed = crate::chains::evm::parser::parse_abi_bool_word(&res_hex[384..448])?;
        let refunded = crate::chains::evm::parser::parse_abi_bool_word(&res_hex[448..512])?;
        let clean_tl = res_hex[320..384].trim_start_matches('0');
        let timelock = if clean_tl.is_empty() {
            0
        } else {
            u64::from_str_radix(clean_tl, 16)
                .map_err(|_| "Malformed BaseHTLC swap timelock word".to_string())?
        };
        if !res_hex[296..320].bytes().all(|b| b == b'0') {
            return Err("Non-canonical BaseHTLC bytes20 hash160Digest with non-zero trailing 12 bytes".to_string());
        }
        let mut h160 = [0u8; 20];
        let b = hex::decode(&res_hex[256..296]).map_err(|_| "Malformed BaseHTLC hash160 word".to_string())?;
        if b.len() != 20 {
            return Err("Invalid BaseHTLC hash160 length".to_string());
        }
        h160.copy_from_slice(&b);
        Ok(Some((claimed, refunded, timelock, h160)))
    }

    /// Queries on-chain funding terms `(beneficiary, token, amount_atomic, hash160)` from BaseHTLC.
    pub async fn query_swap_funding_terms(&self, swap_id_hex: &str) -> Result<Option<(String, String, u128, [u8; 20])>, String> {
        let Some((ben, tok, amount_atomic, h160, _)) = self.query_swap_claim_terms(swap_id_hex).await? else {
            return Ok(None);
        };
        Ok(Some((ben, tok, amount_atomic, h160)))
    }

    /// Queries on-chain claim terms `(beneficiary, token, amount_atomic, hash160, timelock)` from BaseHTLC.
    pub async fn query_swap_claim_terms(&self, swap_id_hex: &str) -> Result<Option<(String, String, u128, [u8; 20], u64)>, String> {
        let Some(res_hex) = self.fetch_swap_words(swap_id_hex).await? else { return Ok(None); };
        let ben = parse_abi_address_word(&res_hex[64..128])?.ok_or_else(|| "Zero BaseHTLC swap beneficiary".to_string())?;
        let tok = parse_abi_address_word(&res_hex[128..192])?.ok_or_else(|| "Zero BaseHTLC swap token".to_string())?;
        let clean_amt = res_hex[192..256].trim_start_matches('0');
        let amount_atomic = if clean_amt.is_empty() {
            0
        } else {
            u128::from_str_radix(clean_amt, 16).map_err(|_| "Malformed BaseHTLC swap amount word".to_string())?
        };
        if !res_hex[296..320].bytes().all(|b| b == b'0') {
            return Err("Non-canonical BaseHTLC bytes20 hash160Digest with non-zero trailing 12 bytes".to_string());
        }
        let mut h160 = [0u8; 20];
        let b = hex::decode(&res_hex[256..296]).map_err(|_| "Malformed BaseHTLC hash160 word".to_string())?;
        if b.len() != 20 { return Err("Invalid BaseHTLC hash160 length".to_string()); }
        h160.copy_from_slice(&b);
        let clean_tl = res_hex[320..384].trim_start_matches('0');
        let timelock = if clean_tl.is_empty() {
            0
        } else {
            u64::from_str_radix(clean_tl, 16)
                .map_err(|_| "Malformed BaseHTLC swap timelock word".to_string())?
        };
        Ok(Some((ben, tok, amount_atomic, h160, timelock)))
    }

    /// Queries on-chain status of a swap from BaseHTLC.
    pub async fn query_swap_status(&self, swap_id_hex: &str) -> Result<Option<(bool, bool)>, String> {
        let Some(res_hex) = self.fetch_swap_words(swap_id_hex).await? else { return Ok(None); };
        let claimed = crate::chains::evm::parser::parse_abi_bool_word(&res_hex[384..448])?;
        let refunded = crate::chains::evm::parser::parse_abi_bool_word(&res_hex[448..512])?;
        Ok(Some((claimed, refunded)))
    }

    /// Queries on-chain sender address for a BaseHTLC swap.
    pub async fn query_swap_sender(&self, swap_id_hex: &str) -> Result<Option<String>, String> {
        let Some(res_hex) = self.fetch_swap_words(swap_id_hex).await? else { return Ok(None); };
        let word = res_hex.get(0..64).ok_or_else(|| "Truncated BaseHTLC swap sender word".to_string())?;
        parse_abi_address_word(word)
    }

    /// Queries on-chain beneficiary address for a BaseHTLC swap.
    pub async fn query_swap_beneficiary(&self, swap_id_hex: &str) -> Result<Option<String>, String> {
        let Some(res_hex) = self.fetch_swap_words(swap_id_hex).await? else { return Ok(None); };
        let word = res_hex.get(64..128).ok_or_else(|| "Truncated BaseHTLC swap beneficiary word".to_string())?;
        parse_abi_address_word(word)
    }

    /// Queries on-chain timelock expiration timestamp for a BaseHTLC swap.
    pub async fn query_swap_timelock(&self, swap_id_hex: &str) -> Result<Option<u64>, String> {
        let Some(res_hex) = self.fetch_swap_words(swap_id_hex).await? else { return Ok(None); };
        let clean_tl = res_hex[320..384].trim_start_matches('0');
        if clean_tl.is_empty() {
            Ok(None)
        } else {
            Ok(Some(
                u64::from_str_radix(clean_tl, 16)
                    .map_err(|_| "Malformed BaseHTLC swap timelock word".to_string())?,
            ))
        }
    }

    pub(crate) async fn get_latest_block_on_rpc(&self, rpc: &str) -> Result<u64, String> {
        let payload = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "eth_blockNumber",
            "params": []
        });
        let res = self.http_client.post(rpc).json(&payload).send().await.map_err(|e| e.to_string())?;
        if !res.status().is_success() {
            return Err(format!("eth_blockNumber HTTP {} from {}", res.status(), rpc));
        }
        let val = res.json::<serde_json::Value>().await.map_err(|e| e.to_string())?;
        if let Some(err) = val.get("error").filter(|e| !e.is_null()) {
            return Err(format!("eth_blockNumber RPC error from {}: {}", rpc, err));
        }
        let hex_str = val.get("result").and_then(|r| r.as_str()).ok_or("No result in eth_blockNumber")?;
        let clean = crate::core::strip_0x_prefix(hex_str);
        u64::from_str_radix(clean, 16).map_err(|e| e.to_string())
    }

    /// Resolves on-chain `swapId` from `BaseHTLC.SwapCreated` logs within the default 24h (43,200 blocks) window.
    pub async fn resolve_onchain_swap_id(&self, hash160_hex: &str) -> Option<String> {
        self.resolve_onchain_swap_id_with_lookback(hash160_hex, 43_200).await
    }

    /// Resolves on-chain `swapId` from `BaseHTLC.SwapCreated` logs using caller-specified lookback (capped at 7d = 302,400 blocks).
    pub async fn resolve_onchain_swap_id_with_lookback(
        &self,
        hash160_hex: &str,
        lookback_blocks: u64,
    ) -> Option<String> {
        self.resolve_onchain_swap_id_filtered(hash160_hex, lookback_blocks, 1, None, None)
            .await
    }

    /// Resolves on-chain `swapId` matching `hash160_hex` with optional minimum USDC atomic amount
    /// and required sender/beneficiary EVM addresses (prevents 1-wei/decoy log shadowing).
    pub async fn resolve_onchain_swap_id_filtered(
        &self,
        hash160_hex: &str,
        lookback_blocks: u64,
        min_amount_atomic: u64,
        require_sender: Option<&str>,
        require_beneficiary: Option<&str>,
    ) -> Option<String> {
        self.resolve_onchain_swap_id_filtered_checked(
            hash160_hex,
            lookback_blocks,
            min_amount_atomic,
            require_sender,
            require_beneficiary,
        )
        .await
        .ok()
        .flatten()
    }

    /// Fail-closed variant of `resolve_onchain_swap_id_filtered` returning `Err` if all RPCs fail.
    /// Uses indexed `topics[2]`/`topics[3]` filters when sender/beneficiary are provided, scans
    /// newest-first within each chunk, skips refunded swaps, and prefers active swaps over claimed.
    pub async fn resolve_onchain_swap_id_filtered_checked(
        &self,
        hash160_hex: &str,
        lookback_blocks: u64,
        min_amount_atomic: u64,
        require_sender: Option<&str>,
        require_beneficiary: Option<&str>,
    ) -> Result<Option<String>, String> {
        let clean_hash = crate::core::strip_0x_prefix(hash160_hex).to_lowercase();
        if clean_hash.len() != 40 {
            return Ok(None);
        }
        let bounded_lookback = lookback_blocks.clamp(1_800, 302_400);

        let pad_addr_topic = |opt: Option<&str>| -> Option<String> {
            let raw = opt?.trim();
            let clean = crate::core::strip_0x_prefix(raw);
            if clean.len() == 40 && clean.bytes().all(|b| b.is_ascii_hexdigit()) {
                Some(format!("0x000000000000000000000000{}", clean.to_ascii_lowercase()))
            } else {
                None
            }
        };
        let sender_topic = pad_addr_topic(require_sender);
        let bene_topic = pad_addr_topic(require_beneficiary);
        let topics = match (&sender_topic, &bene_topic) {
            (Some(s), Some(b)) => json!([crate::chains::evm::TOPIC_SWAP_CREATED, serde_json::Value::Null, s, b]),
            (Some(s), None) => json!([crate::chains::evm::TOPIC_SWAP_CREATED, serde_json::Value::Null, s]),
            (None, Some(b)) => json!([crate::chains::evm::TOPIC_SWAP_CREATED, serde_json::Value::Null, serde_json::Value::Null, b]),
            (None, None) => json!([crate::chains::evm::TOPIC_SWAP_CREATED]),
        };

        let mut rpc_endpoints = vec![self.rpc_url.as_str()];
        if crate::config::networks::is_official_base_rpc_for_network(&self.rpc_url, self.chain_id == 84532) {
            let fallbacks = if self.chain_id == 84532 {
                Self::SEPOLIA_FALLBACK_RPCS
            } else {
                Self::MAINNET_FALLBACK_RPCS
            };
            for fb in fallbacks {
                if *fb != self.rpc_url.as_str() {
                    rpc_endpoints.push(*fb);
                }
            }
        }

        let mut last_err = String::from("No Base RPC endpoints responded");
        for rpc in rpc_endpoints {
            let block_num = match self.get_latest_block_on_rpc(rpc).await {
                Ok(b) => b,
                Err(e) => {
                    last_err = e;
                    continue;
                }
            };

            let min_block = block_num.saturating_sub(bounded_lookback);
            let mut curr = block_num;
            let mut chunk_size = 500u64;
            let mut endpoint_failed = false;
            let mut fallback_sid: Option<String> = None;

            while curr >= min_block {
                let from = curr.saturating_sub(chunk_size.saturating_sub(1)).max(min_block);
                let payload = json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "eth_getLogs",
                    "params": [{
                        "address": self.htlc_contract,
                        "topics": topics,
                        "fromBlock": format!("0x{:x}", from),
                        "toBlock": format!("0x{:x}", curr)
                    }]
                });

                let chunk_logs: Option<Vec<serde_json::Value>> = match self.http_client.post(rpc).json(&payload).send().await {
                    Ok(res) if res.status().is_success() => match res.json::<serde_json::Value>().await {
                        Ok(body) if body.get("error").is_none_or(|e| e.is_null()) => {
                            body.get("result").and_then(|r| r.as_array()).cloned()
                        }
                        _ => None,
                    },
                    _ => None,
                };

                let Some(logs) = chunk_logs else {
                    if chunk_size > 10 {
                        chunk_size = (chunk_size / 2).max(10);
                        continue;
                    }
                    last_err = format!("eth_getLogs failed on {} for blocks {}..{}", rpc, from, curr);
                    endpoint_failed = true;
                    break;
                };

                let our_addr = self.address().trim();
                for log in logs.iter().rev() {
                    if let Some(sid) = extract_matching_usdc_swap_id_filtered(
                        log,
                        &self.htlc_contract,
                        &self.usdc_contract,
                        &clean_hash,
                        our_addr,
                        min_amount_atomic,
                        require_sender,
                        require_beneficiary,
                    ) {
                        match self.query_swap_status(&sid).await {
                            Ok(Some((false, false))) => return Ok(Some(sid)),
                            Ok(Some((_, true))) => {
                                // Skip refunded swap so it cannot shadow a newer active swap
                                continue;
                            }
                            Ok(Some((true, false))) | Ok(None) | Err(_) => {
                                if fallback_sid.is_none() {
                                    fallback_sid = Some(sid);
                                }
                            }
                        }
                    }
                }

                if from == 0 || from <= min_block {
                    break;
                }
                curr = from.saturating_sub(1);
            }

            if !endpoint_failed {
                return Ok(fallback_sid);
            }
        }

        Err(last_err)
    }
}

/// Parses a canonical 64-hex-char ABI address word, rejecting non-hex or non-zero upper 12 bytes.
pub(crate) fn parse_abi_address_word(word_hex: &str) -> Result<Option<String>, String> {
    if word_hex.len() != 64 || !word_hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Invalid ABI address word length or non-hex characters".to_string());
    }
    if !word_hex[0..24].bytes().all(|b| b == b'0') {
        return Err("Non-canonical ABI address word with non-zero upper 12 bytes".to_string());
    }
    let addr_hex = &word_hex[24..64];
    if addr_hex.bytes().all(|b| b == b'0') {
        return Ok(None);
    }
    Ok(Some(format!("0x{}", addr_hex.to_ascii_lowercase())))
}

#[cfg(test)]
mod tests {
    use super::{extract_matching_usdc_swap_id, extract_matching_usdc_swap_id_filtered, parse_abi_address_word};
    use crate::chains::evm::parser::parse_abi_bool_word;

    #[test]
    fn test_filtered_swap_id_rejects_decoy_1wei_and_wrong_role() {
        let htlc = "0x1111111111111111111111111111111111111111";
        let usdc = "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913";
        let sender = "0x2222222222222222222222222222222222222222";
        let seller = "0x3333333333333333333333333333333333333333";
        let hash = "aa".repeat(20);
        let sid = format!("0x{}", "55".repeat(32));
        let mk_log = |amt_atomic: u64, snd: &str, ben: &str| {
            let data = format!(
                "0x{:0>64}{:064x}{}{}000000000000000000000000{:064x}",
                &usdc[2..],
                amt_atomic,
                hash,
                "",
                1_900_000_000u64
            );
            serde_json::json!({
                "address": htlc,
                "topics": [
                    crate::chains::evm::types::TOPIC_SWAP_CREATED,
                    sid,
                    format!("0x{:0>64}", &snd[2..]),
                    format!("0x{:0>64}", &ben[2..]),
                ],
                "data": data,
            })
        };

        // 1-wei decoy targeting seller must be rejected when min_amount_atomic = 10_000_000 (10 USDC)
        let decoy = mk_log(1, sender, seller);
        assert!(extract_matching_usdc_swap_id_filtered(&decoy, htlc, usdc, &hash, seller, 10_000_000, None, Some(seller)).is_none());

        // Real 10 USDC lock passes when role + amount match, fails if wrong role requested
        let legit = mk_log(10_000_000, sender, seller);
        assert_eq!(
            extract_matching_usdc_swap_id_filtered(&legit, htlc, usdc, &hash, seller, 10_000_000, None, Some(seller)),
            Some(sid.clone())
        );
        assert!(
            extract_matching_usdc_swap_id_filtered(&legit, htlc, usdc, &hash, seller, 10_000_000, Some(seller), None).is_none()
        );
    }

    #[test]
    fn test_strict_abi_bool_and_fake_token_swap_id_rejection() {
        assert_eq!(parse_abi_bool_word(&format!("{:0>64}", "0")), Ok(false));
        assert_eq!(parse_abi_bool_word(&format!("{:0>64}", "1")), Ok(true));
        assert!(parse_abi_bool_word(&format!("{}1", "f".repeat(63))).is_err());
        assert!(parse_abi_bool_word(&format!("{:0>64}", "2")).is_err());

        let htlc = "0x1111111111111111111111111111111111111111";
        let usdc = "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913";
        let fake = "0x9999999999999999999999999999999999999999";
        let h160 = "aabbccddeeff00112233445566778899aabbccdd";
        let our = "0x3333333333333333333333333333333333333333";
        let sid = "0x4444444444444444444444444444444444444444444444444444444444444444";
        let mk_log = |tok: &str| serde_json::json!({
            "address": htlc,
            "topics": [crate::chains::evm::TOPIC_SWAP_CREATED, sid, "0x0000000000000000000000003333333333333333333333333333333333333333", "0x0000000000000000000000005555555555555555555555555555555555555555"],
            "data": format!("0x000000000000000000000000{}{:0>64}{}000000000000000000000000{:0>64}", &tok[2..], "f4240", h160, "67300000")
        });
        assert!(extract_matching_usdc_swap_id(&mk_log(fake), htlc, usdc, h160, our).is_none());
        assert_eq!(extract_matching_usdc_swap_id(&mk_log(usdc), htlc, usdc, h160, our), Some(sid.to_string()));
    }

    #[test]
    fn test_parse_abi_address_word_rejects_dirty_upper_bytes() {
        let zero_word = "0".repeat(64);
        assert_eq!(parse_abi_address_word(&zero_word), Ok(None));

        let canonical = format!("{}{}", "0".repeat(24), "AbCdEf0123456789000000000000000000000042");
        assert_eq!(
            parse_abi_address_word(&canonical),
            Ok(Some("0xabcdef0123456789000000000000000000000042".to_string()))
        );

        let dirty_upper = format!("1{}{}", "0".repeat(23), "abcdef0123456789000000000000000000000042");
        assert!(parse_abi_address_word(&dirty_upper).is_err());
        assert!(parse_abi_address_word(&"0".repeat(63)).is_err());
    }
}

