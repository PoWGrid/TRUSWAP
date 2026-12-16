use serde_json::{json, Value};
use tracing::warn;
use super::watcher::SolanaWatcher;

/// Extracts the parsed SPL token `info` object if the account is initialized and matches `expected_mint`.
pub(crate) fn extract_initialized_spl_info<'a>(acc: &'a Value, expected_mint: &str) -> Option<&'a Value> {
    let info = acc
        .get("account")
        .and_then(|a| a.get("data"))
        .and_then(|d| d.get("parsed"))
        .and_then(|p| p.get("info"))?;
    if let Some(state) = info.get("state").and_then(|s| s.as_str()) {
        if !state.eq_ignore_ascii_case("initialized") {
            return None;
        }
    }
    if !expected_mint.is_empty() {
        let mint = info.get("mint").and_then(|m| m.as_str())?;
        if mint != expected_mint {
            return None;
        }
    }
    Some(info)
}

#[cfg(test)]
pub(crate) fn parse_spendable_spl_token_atomic(accounts: &[Value], expected_mint: &str) -> u64 {
    let mut total_atomic: u64 = 0;
    for acc in accounts {
        let Some(info) = extract_initialized_spl_info(acc, expected_mint) else {
            continue;
        };
        if let Some(ta) = info.get("tokenAmount") {
            if let Some(raw) = ta.get("amount").and_then(|a| a.as_str()).and_then(|a| a.parse::<u64>().ok()) {
                total_atomic = total_atomic.saturating_add(raw);
                continue;
            }
            if let Some(ui) = ta.get("uiAmount").and_then(|ui| ui.as_f64()) {
                total_atomic = total_atomic.saturating_add(crate::core::units::usdc_to_atomic(ui).unwrap_or(0));
            }
        }
    }
    total_atomic
}

/// Counts initialized SPL token balance strictly from the owner's canonical Associated Token Account (ATA),
/// matching `solana_htlc` on-chain lock/claim/refund debits so non-ATA auxiliary token accounts cannot
/// inflate spendable swap liquidity.
pub(crate) fn parse_canonical_ata_spl_token_atomic(
    accounts: &[Value],
    owner: &str,
    expected_mint: &str,
) -> u64 {
    let Ok(expected_ata) = super::pda::find_associated_token_address(owner.trim(), expected_mint.trim()) else {
        return 0;
    };
    let mut total_atomic: u64 = 0;
    for acc in accounts {
        let Some(pubkey) = acc.get("pubkey").and_then(|p| p.as_str()) else {
            continue;
        };
        if pubkey != expected_ata {
            continue;
        }
        let Some(info) = extract_initialized_spl_info(acc, expected_mint) else {
            continue;
        };
        if let Some(ta) = info.get("tokenAmount") {
            if let Some(raw) = ta.get("amount").and_then(|a| a.as_str()).and_then(|a| a.parse::<u64>().ok()) {
                total_atomic = total_atomic.saturating_add(raw);
                continue;
            }
            if let Some(ui) = ta.get("uiAmount").and_then(|ui| ui.as_f64()) {
                total_atomic = total_atomic.saturating_add(crate::core::units::usdc_to_atomic(ui).unwrap_or(0));
            }
        }
    }
    total_atomic
}

/// Parses a numeric `Retry-After` HTTP header (seconds) into bounded milliseconds.
fn parse_retry_after_ms(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    let raw = headers.get(reqwest::header::RETRY_AFTER)?.to_str().ok()?.trim();
    let secs = raw.parse::<u64>().ok()?;
    Some(secs.saturating_mul(1000).clamp(500, 10_000))
}

fn is_solana_rate_limit_error(err: &Value) -> bool {
    let code = err.get("code").and_then(|c| c.as_i64());
    matches!(code, Some(429 | -32005))
        || err
            .get("message")
            .and_then(|m| m.as_str())
            .map(|s| s.to_ascii_lowercase().contains("too many requests"))
            .unwrap_or(false)
}

fn format_solana_rpc_error(method: &str, err: &Value) -> String {
    let msg = if let Some(m) = err.get("message").and_then(|v| v.as_str()) {
        if m.contains("insufficient funds for rent") || format!("{:?}", err).contains("InsufficientFundsForRent") {
            "Transaction rejected by Solana network: account cannot be left with dust below rent exemption. Either withdraw 100% of SOL (leaving 0) or leave at least 0.00089 SOL.".to_string()
        } else {
            m.to_string()
        }
    } else {
        err.to_string()
    };
    format!("Solana RPC error ({method}): {msg}")
}

fn compute_retry_delay_ms(attempt_completed: u32, rate_limited: bool, retry_after_ms: Option<u64>) -> u64 {
    if rate_limited {
        retry_after_ms.unwrap_or_else(|| (1000u64 << attempt_completed.min(3)).min(6000))
    } else {
        350u64.saturating_mul(u64::from(attempt_completed) + 1)
    }
}

/// Shared Solana JSON-RPC dispatcher with failover across mirrors, transient retries,
/// and `Retry-After`-aware exponential backoff on HTTP 429 / JSON-RPC `-32005` rate limits.
pub(crate) async fn post_json_rpc_envelope(
    client: &reqwest::Client,
    endpoints: &[&str],
    payload: &Value,
    method: &str,
    failover_on_terminal_err: bool,
) -> Result<Value, String> {
    let mut last_err = "No Solana RPC endpoints configured".to_string();
    let per_ep_rate_limit_max: u32 = if endpoints.len() <= 1 { 5 } else { 2 };

    for ep in endpoints {
        let mut attempt = 0u32;
        let mut max_attempts = 3u32;

        loop {
            let (rate_limited, retry_after_ms) = match client.post(*ep).json(payload).send().await {
                Err(e) => {
                    let is_connect_refused = e.is_connect();
                    last_err = format!("Solana RPC request to {ep} failed ({method}): {e}");
                    if is_connect_refused {
                        break;
                    }
                    (false, None)
                }
                Ok(res) => {
                    let status = res.status();
                    if !status.is_success() {
                        let retry_after = parse_retry_after_ms(res.headers());
                        last_err = format!("Solana RPC {ep} returned HTTP status: {status}");
                        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
                            max_attempts = per_ep_rate_limit_max;
                            (true, retry_after)
                        } else if status == reqwest::StatusCode::REQUEST_TIMEOUT || status.is_server_error() {
                            (false, None)
                        } else if failover_on_terminal_err
                            || (endpoints.len() > 1
                                && matches!(
                                    status,
                                    reqwest::StatusCode::UNAUTHORIZED
                                        | reqwest::StatusCode::FORBIDDEN
                                        | reqwest::StatusCode::NOT_FOUND
                                ))
                        {
                            break;
                        } else {
                            return Err(last_err);
                        }
                    } else {
                        match res.json::<Value>().await {
                            Err(e) => {
                                last_err = format!("Failed to parse Solana RPC response from {ep}: {e}");
                                (false, None)
                            }
                            Ok(body) => {
                                if let Some(err) = body.get("error").filter(|e| !e.is_null()) {
                                    if is_solana_rate_limit_error(err) {
                                        let code = err.get("code").and_then(|c| c.as_i64());
                                        last_err = format!("Solana RPC {ep} returned rate limit ({:?})", code);
                                        max_attempts = per_ep_rate_limit_max;
                                        (true, None)
                                    } else {
                                        let formatted = format_solana_rpc_error(method, err);
                                        if failover_on_terminal_err {
                                            last_err = formatted;
                                            break;
                                        }
                                        return Err(formatted);
                                    }
                                } else {
                                    return Ok(body);
                                }
                            }
                        }
                    }
                }
            };

            let delay_ms = compute_retry_delay_ms(attempt, rate_limited, retry_after_ms);
            attempt += 1;
            if attempt >= max_attempts {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
        }
    }

    Err(last_err)
}

impl SolanaWatcher {
    async fn send_rpc_with_policy(
        &self,
        method: &str,
        params: Value,
        failover_on_terminal_err: bool,
    ) -> Result<Value, String> {
        let payload = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": method,
            "params": params,
        });

        let endpoints: Vec<&str> = if !self.endpoints.is_empty() {
            self.endpoints.iter().map(String::as_str).collect()
        } else {
            vec![self.rpc_url.as_str()]
        };

        let body = post_json_rpc_envelope(
            &self.http_client,
            &endpoints,
            &payload,
            method,
            failover_on_terminal_err,
        )
        .await?;
        Ok(body.get("result").cloned().unwrap_or(Value::Null))
    }

    /// Internal JSON-RPC caller helper with automatic failover across mirrors and retries for transient errors
    pub(crate) async fn send_rpc(&self, method: &str, params: Value) -> Result<Value, String> {
        self.send_rpc_with_policy(method, params, true).await
    }

    pub(crate) fn validate_address(address: &str) -> Result<&str, String> {
        let clean = address.trim();
        if clean.is_empty() {
            return Err("Solana address cannot be empty".to_string());
        }
        let decoded = crate::core::keys::base58_decode(clean)
            .ok_or_else(|| format!("Invalid Base58 Solana address: {}", clean))?;
        if decoded.len() != 32 || decoded.iter().all(|&b| b == 0) {
            return Err("Solana address must be a valid non-zero 32-byte Base58 address".to_string());
        }
        Ok(clean)
    }

    /// Queries SOL balance (in lamports) for an address
    pub async fn get_balance(&self, address: &str) -> Result<u64, String> {
        let clean = Self::validate_address(address)?;
        let res = self
            .send_rpc(
                "getBalance",
                json!([clean, {"commitment": self.commitment()}]),
            )
            .await?;

        res.get("value")
            .and_then(|v| v.as_u64())
            .ok_or_else(|| "Failed to parse balance from result".to_string())
    }

    fn is_transient_rpc_err(err: &str) -> bool {
        !(err.contains("Invalid")
            || err.contains("-32602")
            || err.contains("cannot be")
            || err.contains("must be")
            || err.contains("Failed to parse"))
    }

    async fn cached_or_err(&self, key: &str, err: String, addr: &str) -> Result<f64, String> {
        if Self::is_transient_rpc_err(&err) {
            if let Some(&cached) = self.cached_balances.read().await.get(key) {
                warn!("[SOLANA] RPC error fetching balance for {}: {}. Returning cached: {}", addr, err, cached);
                return Ok(cached);
            }
        }
        Err(err)
    }

    /// Returns cached SOL balance without network latency if available
    pub async fn get_cached_sol_balance(&self, address: &str) -> Option<f64> {
        let clean = Self::validate_address(address).ok()?;
        self.cached_balances.read().await.get(&format!("sol:{}", clean)).copied()
    }

    /// Returns cached SPL token balance without network latency if available
    pub async fn get_cached_spl_token_balance(&self, owner_address: &str, mint_address: &str) -> Option<f64> {
        let clean_owner = Self::validate_address(owner_address).ok()?;
        let clean_mint = Self::validate_address(mint_address).ok()?;
        self.cached_balances.read().await.get(&format!("spl:{}:{}", clean_owner, clean_mint)).copied()
    }

    /// Queries SOL balance in SOL (as f64) directly via RPC without stale cache fallback (fail-closed for admissions).
    pub async fn get_sol_balance_live(&self, address: &str) -> Result<f64, String> {
        let clean = Self::validate_address(address)?;
        let lamports = self.get_balance(clean).await?;
        let sol = crate::core::units::lamports_to_sol(lamports);
        self.cached_balances.write().await.insert(format!("sol:{}", clean), sol);
        Ok(sol)
    }

    /// Queries SOL balance in SOL (as f64) for an address, with fallback to last known cached balance on transient RPC errors
    pub async fn get_sol_balance(&self, address: &str) -> Result<f64, String> {
        let clean = Self::validate_address(address)?;
        let cache_key = format!("sol:{}", clean);
        match self.get_balance(clean).await {
            Ok(lamports) => {
                let sol = crate::core::units::lamports_to_sol(lamports);
                self.cached_balances.write().await.insert(cache_key, sol);
                Ok(sol)
            }
            Err(e) => self.cached_or_err(&cache_key, e, clean).await,
        }
    }

    /// Queries SPL token balance (atomic u64) directly via RPC without stale cache fallback (fail-closed for admissions).
    pub async fn get_spl_token_balance_atomic_live(&self, owner_address: &str, mint_address: &str) -> Result<u64, String> {
        let clean_owner = Self::validate_address(owner_address)?;
        let clean_mint = Self::validate_address(mint_address)?;
        let bal = self.get_spl_token_balance_internal_atomic(clean_owner, clean_mint).await?;
        let mut cache = self.cached_balances.write().await;
        cache.insert(format!("spl_raw:{}:{}", clean_owner, clean_mint), bal as f64);
        cache.insert(
            format!("spl:{}:{}", clean_owner, clean_mint),
            crate::core::units::atomic_to_usdc(bal),
        );
        Ok(bal)
    }

    /// Queries SPL token balance (in raw atomic micro-units, u64) for an address
    pub async fn get_spl_token_balance_atomic(&self, owner_address: &str, mint_address: &str) -> Result<u64, String> {
        let clean_owner = Self::validate_address(owner_address)?;
        let clean_mint = Self::validate_address(mint_address)?;
        let raw_key = format!("spl_raw:{}:{}", clean_owner, clean_mint);
        let token_key = format!("spl:{}:{}", clean_owner, clean_mint);
        match self.get_spl_token_balance_internal_atomic(clean_owner, clean_mint).await {
            Ok(bal) => {
                let mut cache = self.cached_balances.write().await;
                cache.insert(raw_key, bal as f64);
                cache.insert(token_key, crate::core::units::atomic_to_usdc(bal));
                Ok(bal)
            }
            Err(e) => self.cached_or_err(&raw_key, e, clean_owner).await.map(|v| v as u64),
        }
    }

    /// Queries SPL token balance for an address, with fallback to last known cached balance on transient RPC errors
    pub async fn get_spl_token_balance(&self, owner_address: &str, mint_address: &str) -> Result<f64, String> {
        let clean_owner = Self::validate_address(owner_address)?;
        let clean_mint = Self::validate_address(mint_address)?;
        match self.get_spl_token_balance_atomic(clean_owner, clean_mint).await {
            Ok(atomic) => Ok(crate::core::units::atomic_to_usdc(atomic)),
            Err(e) => self.cached_or_err(&format!("spl:{}:{}", clean_owner, clean_mint), e, clean_owner).await,
        }
    }

    async fn fetch_spl_token_accounts_by_owner(&self, owner_address: &str, mint_address: &str) -> Result<Vec<Value>, String> {
        let clean_owner = Self::validate_address(owner_address)?;
        let clean_mint = Self::validate_address(mint_address)?;
        let res = self.send_rpc("getTokenAccountsByOwner", json!([
            clean_owner,
            { "mint": clean_mint },
            { "encoding": "jsonParsed", "commitment": self.commitment() }
        ])).await?;
        res.get("value")
            .and_then(|v| v.as_array())
            .cloned()
            .ok_or_else(|| "Failed to parse Solana getTokenAccountsByOwner result".to_string())
    }

    /// Returns whether the owner already holds an initialized canonical SPL Associated Token Account for `mint_address`.
    pub async fn has_initialized_spl_token_account(&self, owner_address: &str, mint_address: &str) -> Result<bool, String> {
        let clean_owner = Self::validate_address(owner_address)?;
        let clean_mint = Self::validate_address(mint_address)?;
        let expected_ata = super::pda::find_associated_token_address(clean_owner, clean_mint)?;
        let accounts = self.fetch_spl_token_accounts_by_owner(clean_owner, clean_mint).await?;
        Ok(accounts.iter().any(|acc| {
            acc.get("pubkey").and_then(|p| p.as_str()) == Some(expected_ata.as_str())
                && extract_initialized_spl_info(acc, clean_mint).is_some()
        }))
    }

    async fn get_spl_token_balance_internal_atomic(&self, owner_address: &str, mint_address: &str) -> Result<u64, String> {
        let clean_owner = Self::validate_address(owner_address)?;
        let clean_mint = Self::validate_address(mint_address)?;
        let accounts = self.fetch_spl_token_accounts_by_owner(clean_owner, clean_mint).await?;
        Ok(parse_canonical_ata_spl_token_atomic(&accounts, clean_owner, clean_mint))
    }

    /// Extracts 75th-percentile priority fee (microlamports/CU) from `getRecentPrioritizationFees` samples,
    /// clamped within safe bounds `[MIN_SOLANA_PRIORITY_FEE_MICROLAMPORTS, MAX_SOLANA_PRIORITY_FEE_MICROLAMPORTS]`.
    pub(crate) fn parse_priority_fee_from_samples(samples: &serde_json::Value) -> u64 {
        use super::types::{
            DEFAULT_SOLANA_PRIORITY_FEE_MICROLAMPORTS, MAX_SOLANA_PRIORITY_FEE_MICROLAMPORTS,
            MIN_SOLANA_PRIORITY_FEE_MICROLAMPORTS,
        };
        let Some(arr) = samples.as_array() else {
            return DEFAULT_SOLANA_PRIORITY_FEE_MICROLAMPORTS;
        };
        let mut fees: Vec<u64> = arr
            .iter()
            .filter_map(|v| v.get("prioritizationFee").and_then(|f| f.as_u64()))
            .filter(|&f| f > 0)
            .collect();
        if fees.is_empty() {
            return DEFAULT_SOLANA_PRIORITY_FEE_MICROLAMPORTS;
        }
        fees.sort_unstable();
        let idx = (fees.len() * 3) / 4;
        let selected = fees[idx.min(fees.len() - 1)];
        selected.clamp(
            MIN_SOLANA_PRIORITY_FEE_MICROLAMPORTS,
            MAX_SOLANA_PRIORITY_FEE_MICROLAMPORTS,
        )
    }

    /// Queries adaptive Solana priority fee (micro-lamports per CU) for HTLC / SPL transactions.
    pub async fn get_priority_fee_microlamports(&self) -> u64 {
        if let Ok(raw) = std::env::var("SOLANA_PRIORITY_FEE_MICROLAMPORTS") {
            if let Ok(parsed) = raw.trim().parse::<u64>() {
                return parsed.clamp(0, 500_000);
            }
        }
        match self
            .send_rpc("getRecentPrioritizationFees", json!([[self.program_id]]))
            .await
        {
            Ok(val) => Self::parse_priority_fee_from_samples(&val),
            Err(_) => super::types::DEFAULT_SOLANA_PRIORITY_FEE_MICROLAMPORTS,
        }
    }

    /// Returns whether `conf_status` satisfies configured Solana `commitment` ("finalized" vs "confirmed").
    pub(crate) fn is_confirmation_satisfied(conf_status: &str, commitment: &str) -> bool {
        if commitment.eq_ignore_ascii_case("finalized") {
            conf_status.eq_ignore_ascii_case("finalized")
        } else {
            conf_status.eq_ignore_ascii_case("confirmed")
                || conf_status.eq_ignore_ascii_case("finalized")
        }
    }

    /// Queries the latest confirmed blockhash from Solana RPC
    pub async fn get_latest_blockhash(&self) -> Result<String, String> {
        let res = self.send_rpc("getLatestBlockhash", json!([{"commitment": "confirmed"}])).await?;
        res.get("value")
            .and_then(|v| v.get("blockhash"))
            .and_then(|b| b.as_str())
            .map(String::from)
            .ok_or_else(|| "Failed to get latest blockhash".to_string())
    }

    /// Broadcasts a raw signed transaction (base64 encoded) to Solana network without terminal-error
    /// failover (prevents leaking claim preimages to fallback mirrors on simulation reverts).
    pub async fn send_raw_transaction(&self, tx_bytes: &[u8]) -> Result<String, String> {
        use base64::Engine;
        if tx_bytes.len() < 65 || tx_bytes[0] == 0 {
            return Err(format!(
                "Invalid Solana transaction: payload too short ({} bytes, expected >= 65)",
                tx_bytes.len()
            ));
        }
        let expected_sig = crate::core::keys::base58_encode(&tx_bytes[1..65]);
        let b64_tx = base64::engine::general_purpose::STANDARD.encode(tx_bytes);
        let res = self
            .send_rpc_with_policy(
                "sendTransaction",
                json!([b64_tx, {"encoding": "base64", "preflightCommitment": "confirmed"}]),
                false,
            )
            .await?;
        let returned_sig = res
            .as_str()
            .ok_or_else(|| format!("Invalid response from sendTransaction: {:?}", res))?;
        if returned_sig != expected_sig {
            return Err(format!(
                "Solana RPC returned mismatched transaction signature (expected {}, got {})",
                expected_sig, returned_sig
            ));
        }
        Ok(expected_sig)
    }

    /// Fetches a fresh blockhash, invokes `build_tx`, and broadcasts with automatic retry if the blockhash expired mid-flight.
    pub(crate) async fn send_tx_with_blockhash_retry<F>(&self, mut build_tx: F) -> Result<String, String>
    where
        F: FnMut(&str) -> Result<Vec<u8>, String>,
    {
        for attempt in 0..3u8 {
            let blockhash = self.get_latest_blockhash().await?;
            let tx_bytes = build_tx(&blockhash)?;
            let expected_sig = (tx_bytes.len() >= 65 && tx_bytes[0] >= 1)
                .then(|| crate::core::keys::base58_encode(&tx_bytes[1..65]));
            match self.send_raw_transaction(&tx_bytes).await {
                Ok(sig) => return Ok(sig),
                Err(e) => {
                    // Before re-signing with a new blockhash (which would change the tx signature and risk
                    // double-sending SOL/SPL transfers), verify whether the prior tx already landed on-chain.
                    if let Some(ref sig) = expected_sig {
                        if let Ok(val) = self
                            .send_rpc(
                                "getSignatureStatuses",
                                json!([[sig], { "searchTransactionHistory": true }]),
                            )
                            .await
                        {
                            if let Some(st) = val
                                .get("value")
                                .and_then(|v| v.as_array())
                                .and_then(|a| a.first())
                                .filter(|s| !s.is_null())
                            {
                                if st.get("err").is_none_or(|er| er.is_null()) {
                                    return Ok(sig.clone());
                                }
                            }
                        }
                    }
                    let low = e.to_ascii_lowercase();
                    if attempt < 2
                        && (low.contains("blockhash not found")
                            || low.contains("block height exceeded")
                            || low.contains("expired"))
                    {
                        tracing::warn!(
                            "[{}] Solana tx hit expired blockhash on attempt {}, refreshing...",
                            self.chain_id.display_name(),
                            attempt + 1
                        );
                        tokio::time::sleep(std::time::Duration::from_millis(350)).await;
                        continue;
                    }
                    return Err(e);
                }
            }
        }
        Err("Solana transaction exhausted blockhash retry attempts".to_string())
    }

    /// Checks whether an account exists on-chain and returns its owner program ID and optional SPL token mint
    pub async fn get_account_owner_and_token_mint(&self, address: &str) -> Result<(Option<String>, Option<String>), String> {
        let clean = Self::validate_address(address)?;
        let res = self.send_rpc("getAccountInfo", json!([clean, {"encoding": "jsonParsed", "commitment": self.commitment()}])).await?;
        let Some(val) = res.get("value").filter(|v| !v.is_null()) else {
            return Ok((None, None));
        };
        let owner = val.get("owner").and_then(|o| o.as_str()).map(ToString::to_string);
        let mint = val
            .get("data")
            .and_then(|d| d.get("parsed"))
            .and_then(|p| p.get("info"))
            .and_then(|i| i.get("mint"))
            .and_then(|m| m.as_str())
            .map(ToString::to_string);
        Ok((owner, mint))
    }

    /// Checks whether an account exists on-chain and returns its owner program ID if it exists
    pub async fn get_account_owner(&self, address: &str) -> Result<Option<String>, String> {
        Ok(self.get_account_owner_and_token_mint(address).await?.0)
    }

    /// Polls `getSignatureStatuses` until the Solana transaction satisfies `self.commitment` or fails.
    pub async fn confirm_transaction(&self, sig: &str, timeout_secs: u64) -> Result<(), String> {
        let start = std::time::Instant::now();
        loop {
            if start.elapsed().as_secs() >= timeout_secs {
                return Err(format!(
                    "Timed out waiting for Solana {} confirmation for {}",
                    self.commitment(),
                    sig
                ));
            }
            if let Ok(val) = self
                .send_rpc(
                    "getSignatureStatuses",
                    json!([[sig], { "searchTransactionHistory": true }]),
                )
                .await
            {
                if let Some(status) = val
                    .get("value")
                    .and_then(|v| v.as_array())
                    .and_then(|arr| arr.first())
                    .filter(|s| !s.is_null())
                {
                    if let Some(err) = status.get("err").filter(|e| !e.is_null()) {
                        return Err(format!("Solana transaction {} failed on-chain: {}", sig, err));
                    }
                    if let Some(conf) = status.get("confirmationStatus").and_then(|c| c.as_str()) {
                        if Self::is_confirmation_satisfied(conf, self.commitment()) {
                            return Ok(());
                        }
                    }
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(1000)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::watcher::SolanaWatcher;

    #[tokio::test]
    async fn test_rpc_cache_normalization_and_transient_error_classification() {
        let (tx, _rx) = tokio::sync::broadcast::channel(10);
        let client = SolanaWatcher::new(
            crate::chains::ChainId::SolanaDevnet,
            "https://api.devnet.solana.com".to_string(),
            "3JF3sEqM796hk5WFqA6EtmEwJQ9quALszsfJyvXNQKy3".to_string(),
            "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU".to_string(),
            tx,
        );
        let owner = "9LcYp5JB7vpUEPVhCnYjAQjznkCgYnTY42YyWAjBVaMQ";
        let mint = "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU";
        client.cached_balances.write().await.insert(format!("sol:{}", owner), 2.5);
        client.cached_balances.write().await.insert(format!("spl:{}:{}", owner, mint), 10.0);

        assert_eq!(client.get_cached_sol_balance(&format!("  {}  ", owner)).await, Some(2.5));
        assert_eq!(client.get_cached_spl_token_balance(owner, &format!("  {}  ", mint)).await, Some(10.0));
        assert!(client.get_sol_balance("11111111111111111111111111111111").await.is_err());
        assert!(!SolanaWatcher::is_transient_rpc_err("Solana RPC error (getBalance): Invalid param (-32602)"));
        assert!(SolanaWatcher::is_transient_rpc_err("HTTP timeout connecting to upstream"));
    }

    #[test]
    fn test_extract_initialized_spl_info_filters_state_and_mint() {
        let mint = "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU";
        let mk_acc = |state: &str, m: &str| serde_json::json!({
            "account": { "data": { "parsed": { "info": {
                "state": state,
                "mint": m,
                "tokenAmount": { "amount": "1500000" }
            } } } }
        });
        assert!(super::extract_initialized_spl_info(&mk_acc("initialized", mint), mint).is_some());
        assert!(super::extract_initialized_spl_info(&mk_acc("frozen", mint), mint).is_none());
        assert!(super::extract_initialized_spl_info(&mk_acc("initialized", "WrongMint"), mint).is_none());
        assert_eq!(
            super::parse_spendable_spl_token_atomic(
                &[mk_acc("initialized", mint), mk_acc("frozen", mint), mk_acc("initialized", "WrongMint")],
                mint,
            ),
            1_500_000
        );
    }

    #[test]
    fn test_rate_limit_helpers_and_backoff() {
        use reqwest::header::{HeaderMap, HeaderValue, RETRY_AFTER};

        let mut headers = HeaderMap::new();
        assert_eq!(super::parse_retry_after_ms(&headers), None);

        headers.insert(RETRY_AFTER, HeaderValue::from_static("0"));
        assert_eq!(super::parse_retry_after_ms(&headers), Some(500));

        headers.insert(RETRY_AFTER, HeaderValue::from_static("3"));
        assert_eq!(super::parse_retry_after_ms(&headers), Some(3000));

        headers.insert(RETRY_AFTER, HeaderValue::from_static("99"));
        assert_eq!(super::parse_retry_after_ms(&headers), Some(10_000));

        assert!(super::is_solana_rate_limit_error(&serde_json::json!({ "code": -32005 })));
        assert!(super::is_solana_rate_limit_error(&serde_json::json!({ "code": 429 })));
        assert!(super::is_solana_rate_limit_error(&serde_json::json!({ "message": "Too many requests for a specific RPC call" })));
        assert!(!super::is_solana_rate_limit_error(&serde_json::json!({ "code": -32602, "message": "Invalid param" })));

        assert_eq!(super::compute_retry_delay_ms(0, true, None), 1000);
        assert_eq!(super::compute_retry_delay_ms(1, true, None), 2000);
        assert_eq!(super::compute_retry_delay_ms(2, true, None), 4000);
        assert_eq!(super::compute_retry_delay_ms(3, true, None), 6000);
        assert_eq!(super::compute_retry_delay_ms(0, true, Some(1500)), 1500);
        assert_eq!(super::compute_retry_delay_ms(0, false, None), 350);
    }

    #[tokio::test]
    async fn test_post_json_rpc_envelope_recovers_after_429() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");

        let server = tokio::spawn(async move {
            for attempt in 0..2 {
                let (mut stream, _) = listener.accept().await.expect("accept");
                let mut buf = [0u8; 2048];
                let _ = stream.read(&mut buf).await;
                let ok_body = r#"{"jsonrpc":"2.0","id":1,"result":{"ok":1}}"#;
                let resp = if attempt == 0 {
                    "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 0\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".to_string()
                } else {
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        ok_body.len(),
                        ok_body
                    )
                };
                stream.write_all(resp.as_bytes()).await.expect("write");
            }
        });

        let client = reqwest::Client::new();
        let ep = format!("http://{}", addr);
        let payload = serde_json::json!({"jsonrpc":"2.0","id":1,"method":"getHealth","params":[]});
        let body = super::post_json_rpc_envelope(&client, &[ep.as_str()], &payload, "getHealth", false)
            .await
            .expect("should recover from 429");
        assert_eq!(body["result"]["ok"], 1);
        server.await.expect("server join");
    }

    #[tokio::test]
    async fn test_post_json_rpc_envelope_fails_over_on_http_error_to_fallback() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let dead_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind dead");
        let dead_addr = dead_listener.local_addr().expect("dead addr");
        let dead_srv = tokio::spawn(async move {
            if let Ok((mut stream, _)) = dead_listener.accept().await {
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf).await;
                let _ = stream
                    .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 9\r\nConnection: close\r\n\r\nforbidden")
                    .await;
            }
        });

        let ok_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind ok");
        let ok_addr = ok_listener.local_addr().expect("ok addr");
        let ok_srv = tokio::spawn(async move {
            let (mut stream, _) = ok_listener.accept().await.expect("accept ok");
            let mut buf = [0u8; 2048];
            let _ = stream.read(&mut buf).await;
            let ok_body = r#"{"jsonrpc":"2.0","id":1,"result":{"slot":4242}}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                ok_body.len(),
                ok_body
            );
            stream.write_all(resp.as_bytes()).await.expect("write ok");
        });

        let client = reqwest::Client::builder().no_proxy().build().expect("client");
        let ep1 = format!("http://{}", dead_addr);
        let ep2 = format!("http://{}", ok_addr);
        let payload = serde_json::json!({"jsonrpc":"2.0","id":1,"method":"getSlot","params":[]});
        let body = super::post_json_rpc_envelope(&client, &[ep1.as_str(), ep2.as_str()], &payload, "getSlot", false)
            .await
            .expect("should fail over from HTTP 403 primary to healthy fallback");
        assert_eq!(body["result"]["slot"], 4242);
        let _ = dead_srv.await;
        ok_srv.await.expect("ok srv join");
    }
}
