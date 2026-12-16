use tracing::warn;
use super::types::EvmWatcher;

impl EvmWatcher {
    /// Sends JSON-RPC payload with automatic failover across public Base endpoints
    pub(crate) async fn send_rpc_with_failover(
        &self,
        payload: &serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let mut endpoints = vec![self.rpc_url.as_str()];
        if crate::config::networks::is_official_base_rpc_for_network(&self.rpc_url, self.chain_id.as_u64() == 84532) {
            let fallbacks = if self.chain_id.as_u64() == 84532 {
                crate::chains::evm::signer::EvmSigner::SEPOLIA_FALLBACK_RPCS
            } else {
                crate::chains::evm::signer::EvmSigner::MAINNET_FALLBACK_RPCS
            };
            for fb in fallbacks {
                if *fb != self.rpc_url {
                    endpoints.push(*fb);
                }
            }
        }

        let mut last_err = String::new();
        for ep in endpoints {
            match self.http_client.post(ep).json(payload).send().await {
                Ok(resp) => {
                    let status = resp.status();
                    if !status.is_success() {
                        last_err = format!("HTTP {} from {}", status, ep);
                        continue;
                    }
                    if let Ok(body) = resp.json::<serde_json::Value>().await {
                        if body.get("error").is_none_or(|e| e.is_null()) {
                            return Ok(body);
                        } else {
                            last_err = format!("RPC error from {}: {:?}", ep, body.get("error"));
                        }
                    } else {
                        last_err = format!("Invalid JSON from {}", ep);
                    }
                }
                Err(e) => {
                    last_err = format!("Connection error to {}: {}", ep, e);
                }
            }
        }
        Err(last_err)
    }

    /// Fetches latest block number from EVM RPC
    pub async fn fetch_block_number(&self) -> Result<u64, String> {
        let payload = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "eth_blockNumber",
            "params": []
        });
        let body = self.send_rpc_with_failover(&payload).await?;
        let hex_str = body
            .get("result")
            .and_then(|r| r.as_str())
            .ok_or_else(|| "Missing or null result in eth_blockNumber response".to_string())?;
        let clean = hex_str.strip_prefix("0x").unwrap_or(hex_str);
        let block_num = u64::from_str_radix(clean, 16)
            .map_err(|e| format!("Invalid hex block number '{}': {}", clean, e))?;
        if block_num == 0 {
            return Err("EVM RPC returned block 0 (unhealthy or un-synced node)".to_string());
        }
        Ok(block_num)
    }

    /// Computes next halved eth_getLogs chunk size down to `min_chunk`, returning None at the floor.
    pub(crate) fn next_halved_log_chunk(curr_chunk: u64, min_chunk: u64) -> Option<u64> {
        if curr_chunk > min_chunk {
            Some((curr_chunk / 2).max(min_chunk))
        } else {
            None
        }
    }

    /// Queries eth_getLogs in safe <= 150 block chunks (auto-halving down to 25 blocks on range limits).
    /// Returns Err if any chunk fails across all fallback RPCs, preventing silent skipping and permanent log loss.
    pub(crate) async fn fetch_logs_in_chunks(
        &self,
        from_block: u64,
        to_block: u64,
        topic: &str,
    ) -> Result<Vec<serde_json::Value>, String> {
        const MIN_CHUNK_BLOCKS: u64 = 25;
        let mut chunk_size = 150u64;
        let mut curr_from = from_block;
        let mut all_logs = Vec::new();

        while curr_from <= to_block {
            let curr_to = (curr_from + chunk_size - 1).min(to_block);
            let payload = serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "eth_getLogs",
                "params": [{
                    "address": self.contract_addr,
                    "fromBlock": format!("0x{:x}", curr_from),
                    "toBlock": format!("0x{:x}", curr_to),
                    "topics": [topic]
                }]
            });

            match self.send_rpc_with_failover(&payload).await {
                Ok(body) => {
                    if let Some(err) = body.get("error").filter(|e| !e.is_null()) {
                        let msg = err
                            .get("message")
                            .and_then(|m| m.as_str())
                            .unwrap_or("RPC error");
                        if let Some(smaller) = Self::next_halved_log_chunk(chunk_size, MIN_CHUNK_BLOCKS) {
                            warn!(
                                "[{}] eth_getLogs [0x{:x}..0x{:x}] returned '{}', halving chunk {} -> {}",
                                self.chain_id.display_name(),
                                curr_from,
                                curr_to,
                                msg,
                                chunk_size,
                                smaller
                            );
                            chunk_size = smaller;
                            continue;
                        }
                        return Err(format!(
                            "[{}] eth_getLogs chunk [0x{:x}..0x{:x}] RPC error: {}",
                            self.chain_id.display_name(),
                            curr_from,
                            curr_to,
                            msg
                        ));
                    }
                    let logs = match body.get("result").and_then(|r| r.as_array()) {
                        Some(arr) => arr,
                        None => {
                            if let Some(smaller) = Self::next_halved_log_chunk(chunk_size, MIN_CHUNK_BLOCKS) {
                                chunk_size = smaller;
                                continue;
                            }
                            return Err(format!(
                                "[{}] eth_getLogs chunk [0x{:x}..0x{:x}] missing valid result array",
                                self.chain_id.display_name(),
                                curr_from,
                                curr_to
                            ));
                        }
                    };
                    all_logs.extend(logs.clone());
                }
                Err(e) => {
                    if let Some(smaller) = Self::next_halved_log_chunk(chunk_size, MIN_CHUNK_BLOCKS) {
                        warn!(
                            "[{}] eth_getLogs chunk [0x{:x}..0x{:x}] failed ({}), halving chunk {} -> {}",
                            self.chain_id.display_name(),
                            curr_from,
                            curr_to,
                            e,
                            chunk_size,
                            smaller
                        );
                        chunk_size = smaller;
                        continue;
                    }
                    warn!(
                        "[{}] eth_getLogs chunk [0x{:x}..0x{:x}] failed across all RPCs: {}",
                        self.chain_id.display_name(),
                        curr_from,
                        curr_to,
                        e
                    );
                    return Err(format!(
                        "[{}] eth_getLogs chunk [0x{:x}..0x{:x}] failed across all RPCs: {}",
                        self.chain_id.display_name(),
                        curr_from,
                        curr_to,
                        e
                    ));
                }
            }

            if curr_to >= to_block {
                break;
            }
            curr_from = curr_to + 1;
        }

        Ok(all_logs)
    }
}

