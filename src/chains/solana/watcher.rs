use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use serde_json::json;
use tokio::sync::{broadcast, RwLock};
use tracing::info;

use crate::chains::ChainId;
use super::htlc::{
    build_and_sign_claim_swap_with_priority, build_and_sign_init_swap_with_priority,
    build_and_sign_refund_swap_with_priority,
};
use super::pda::find_program_address;
use super::types::{
    estimate_priority_fee_lamports, SolanaSwapOrder, DEFAULT_SOLANA_HTLC_CU_LIMIT,
};

/// On-chain watcher for TRUSWAP Solana HTLC program.
pub struct SolanaWatcher {
    pub(crate) chain_id: ChainId,
    pub(crate) rpc_url: String,
    pub(crate) endpoints: Vec<String>,
    pub(crate) program_id: String,
    pub(crate) usdc_mint: String,
    pub(crate) http_client: reqwest::Client,
    #[allow(dead_code)]
    pub(crate) tx_events: broadcast::Sender<SolanaSwapOrder>,
    pub(crate) is_running: Arc<std::sync::atomic::AtomicBool>,
    pub(crate) cached_balances: Arc<RwLock<HashMap<String, f64>>>,
    pub(crate) seen_signatures: Arc<RwLock<super::types::SignatureCache>>,
    pub(crate) commitment: String,
}

impl SolanaWatcher {
    pub fn new(
        chain_id: ChainId,
        rpc_url: String,
        program_id: String,
        usdc_mint: String,
        tx_events: broadcast::Sender<SolanaSwapOrder>,
    ) -> Self {
        let http_client = reqwest::Client::builder()
            .timeout(Duration::from_secs(12))
            .user_agent(concat!("TRUSWAP-SolanaWatcher/", env!("CARGO_PKG_VERSION")))
            .build()
            .unwrap_or_default();

        let is_testnet = matches!(chain_id, ChainId::SolanaDevnet);
        let endpoints = crate::config::resolve_solana_endpoints(&rpc_url, is_testnet);

        let commitment = std::env::var("SOLANA_COMMITMENT")
            .ok()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| s == "confirmed" || s == "finalized")
            .unwrap_or_else(|| "finalized".to_string());

        Self {
            chain_id,
            rpc_url,
            endpoints,
            program_id,
            usdc_mint,
            http_client,
            tx_events,
            is_running: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            cached_balances: Arc::new(RwLock::new(HashMap::new())),
            seen_signatures: Arc::new(RwLock::new(super::types::SignatureCache::default())),
            commitment,
        }
    }

    pub fn program_id(&self) -> &str { &self.program_id }
    pub fn usdc_mint(&self) -> &str { &self.usdc_mint }
    pub fn chain_id(&self) -> ChainId { self.chain_id }
    pub fn is_running(&self) -> bool { self.is_running.load(std::sync::atomic::Ordering::Relaxed) }
    pub fn commitment(&self) -> &str { &self.commitment }

    /// Invalidates cached SOL and SPL balances across all addresses or for a specified address
    pub async fn invalidate_balance_cache(&self, address: Option<&str>) {
        let mut cache = self.cached_balances.write().await;
        if let Some(addr) = address {
            let sol_key = format!("sol:{}", addr);
            cache.remove(&sol_key);
            cache.retain(|k, _| !k.contains(addr));
        } else {
            cache.clear();
        }
    }

    /// Verifies minimum SOL (and optional SPL USDC) balance for a keypair before signing/broadcasting.
    pub(crate) async fn verify_keypair_funds(&self, keypair_bytes: &[u8; 64], min_lamports: u64, min_usdc_atomic: u64) -> Result<(), String> {
        let pubkey_bytes: [u8; 32] = keypair_bytes[32..64]
            .try_into()
            .map_err(|_| "Invalid keypair public bytes".to_string())?;
        let addr = crate::core::keys::base58_encode(&pubkey_bytes);
        let sol = self.get_balance(&addr).await?;
        if sol < min_lamports {
            return Err(format!("Insufficient SOL balance: have {:.6} SOL, need at least {:.6} SOL", sol as f64 / 1e9, min_lamports as f64 / 1e9));
        }
        if min_usdc_atomic > 0 {
            let usdc = self.get_spl_token_balance_atomic_live(&addr, &self.usdc_mint).await?;
            if usdc < min_usdc_atomic {
                return Err(format!("Insufficient SPL-USDC balance: have {:.2} USDC, need {:.2} USDC", crate::core::units::atomic_to_usdc(usdc), crate::core::units::atomic_to_usdc(min_usdc_atomic)));
            }
        }
        Ok(())
    }

    /// Checks caller's USDC ATA existence and verifies sufficient SOL for fee, optional ATA rent, and rent floor.
    pub(crate) async fn verify_htlc_caller_sol_preflight(
        &self,
        keypair_bytes: &[u8; 64],
        fee_needed: u64,
        require_wallet_rent_floor: bool,
    ) -> Result<(), String> {
        let caller_pubkey_b32: [u8; 32] = keypair_bytes[32..64]
            .try_into()
            .map_err(|_| "Invalid keypair public bytes".to_string())?;
        let caller_b58 = crate::core::keys::base58_encode(&caller_pubkey_b32);
        let caller_ata = super::pda::find_associated_token_address(&caller_b58, &self.usdc_mint)?;
        let ata_owner = self.get_account_owner(&caller_ata).await?;
        if let Some(ref owner) = ata_owner {
            if owner != super::types::TOKEN_PROGRAM_ID_B58
                && owner != super::types::SYSTEM_PROGRAM_ID_B58
            {
                return Err(format!(
                    "Caller USDC ATA {} has unexpected owner program {}",
                    caller_ata, owner
                ));
            }
        }
        // Only an existing SPL Token-owned ATA avoids rent; a dust-funded System-owned ATA still requires rent.
        let need_ata = ata_owner.as_deref() != Some(super::types::TOKEN_PROGRAM_ID_B58);
        let ata_rent_extra = if need_ata { 2_039_280 } else { 0 };
        let rent_floor = if need_ata || require_wallet_rent_floor {
            890_880
        } else {
            0
        };
        let min_sol_needed = fee_needed
            .saturating_add(ata_rent_extra)
            .saturating_add(rent_floor);
        self.verify_keypair_funds(keypair_bytes, min_sol_needed, 0).await
    }

    /// Creates an on-chain HTLC atomic swap on Solana with exact atomic micro-units.
    pub async fn create_htlc_swap_atomic(
        &self,
        keypair_bytes: &[u8; 64],
        recipient_wallet_b58: &str,
        amount_raw: u64,
        hash160: [u8; 20],
        timelock: i64,
    ) -> Result<(String, String), String> {
        if amount_raw == 0 {
            return Err("Solana swap USDC amount must be greater than 0".to_string());
        }
        if !crate::core::keys::is_valid_swap_hash160(&hash160) {
            return Err("Solana swap hash160 cannot be all zeroes or HASH160(0)".to_string());
        }
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
        if timelock <= now {
            return Err("Solana swap timelock must be in the future".to_string());
        }
        let recipient_bytes = crate::core::keys::base58_decode(recipient_wallet_b58)
            .ok_or_else(|| "Invalid recipient wallet Base58 address".to_string())?;
        if recipient_bytes.len() != 32 || recipient_bytes.iter().all(|&b| b == 0) {
            return Err("Invalid or zero recipient wallet address".to_string());
        }
        if recipient_bytes.as_slice() == &keypair_bytes[32..64] {
            return Err("Self-lock not allowed: recipient cannot match sender".to_string());
        }
        // Security [C-3]: derive deterministic swap_id from immutable swap terms and verify
        // whether the Swap PDA already exists before broadcasting to prevent duplicate USDC locks.
        let mut id_preimage = Vec::with_capacity(140);
        id_preimage.extend_from_slice(b"truswap_solana_swap_v1:");
        id_preimage.extend_from_slice(&keypair_bytes[32..64]);
        id_preimage.extend_from_slice(&recipient_bytes);
        id_preimage.extend_from_slice(&hash160);
        id_preimage.extend_from_slice(&amount_raw.to_le_bytes());
        id_preimage.extend_from_slice(&timelock.to_le_bytes());
        let swap_id = crate::core::keys::sha256(&id_preimage);
        let swap_id_hex = hex::encode(swap_id);

        if let Ok((existing_recv, existing_amt, existing_h160, _existing_tl)) = self.get_swap_claim_terms(swap_id).await {
            if existing_recv.as_slice() == recipient_bytes.as_slice()
                && existing_amt >= amount_raw
                && existing_h160 == hash160
            {
                let sig = self
                    .resolve_swap_init_signature(swap_id)
                    .await
                    .unwrap_or_default();
                info!(
                    "[{}] Recovered existing active Solana HTLC swap (swap_id: 0x{}, sig: {})",
                    self.chain_id.display_name(),
                    &swap_id_hex[..8],
                    sig
                );
                return Ok((swap_id_hex, sig));
            }
            return Err("Deterministic Solana Swap PDA already exists with mismatched terms".to_string());
        }

        // P0-3 / P1-1 defense: Solana ClaimSwap/RefundSwap close the Swap PDA, erasing it from getAccountInfo.
        // Paginate PDA signature history (defeating failed-tx spam) and inspect confirmed transactions so:
        // - prior HTLC program interactions (InitSwap/ClaimSwap/RefundSwap) ALWAYS refuse duplicate lock;
        // - plain SystemProgram::Transfer lamport pre-funding does NOT DoS InitSwap!
        let (swap_pda_b58, _) = find_program_address(&[b"htlc_swap", &swap_id], &self.program_id)?;
        if self.has_prior_program_interaction(&swap_pda_b58).await? {
            return Err(
                "Deterministic Solana Swap PDA already has prior HTLC program history (closed/claimed/refunded); refusing duplicate lock"
                    .to_string(),
            );
        }

        let prio_fee = self.get_priority_fee_microlamports().await;
        let fee_headroom = 5_000 + estimate_priority_fee_lamports(DEFAULT_SOLANA_HTLC_CU_LIMIT, prio_fee);
        let min_sol_needed = 5_428_800u64.saturating_add(fee_headroom);
        self.verify_keypair_funds(keypair_bytes, min_sol_needed, amount_raw).await?;
        let tx_signature = self
            .send_tx_with_blockhash_retry(|blockhash| {
                build_and_sign_init_swap_with_priority(
                    keypair_bytes,
                    recipient_wallet_b58,
                    &self.usdc_mint,
                    &self.program_id,
                    &swap_id,
                    &hash160,
                    amount_raw,
                    timelock,
                    blockhash,
                    DEFAULT_SOLANA_HTLC_CU_LIMIT,
                    prio_fee,
                )
            })
            .await?;
        // Await on-chain confirmation before returning Ok so restart/retries cannot treat unconfirmed tx as settled.
        self.confirm_transaction(&tx_signature, 60).await?;
        let pubkey_bytes: [u8; 32] = keypair_bytes[32..64].try_into().unwrap_or([0u8; 32]);
        let sender_addr = crate::core::keys::base58_encode(&pubkey_bytes);
        self.invalidate_balance_cache(Some(&sender_addr)).await;
        info!(
            "[{}] Created & confirmed Solana HTLC swap (swap_id: 0x{}, sig: {})",
            self.chain_id.display_name(),
            &swap_id_hex[..8],
            tx_signature
        );
        Ok((swap_id_hex, tx_signature))
    }

    /// Creates an on-chain HTLC atomic swap on Solana (f64 wrapper).
    pub async fn create_htlc_swap(
        &self,
        keypair_bytes: &[u8; 64],
        recipient_wallet_b58: &str,
        amount_usdc: f64,
        hash160: [u8; 20],
        timelock: i64,
    ) -> Result<(String, String), String> {
        let usdc_atomic = crate::core::units::usdc_to_atomic(amount_usdc)
            .map_err(|e| format!("Invalid USDC amount: {}", e))?;
        self.create_htlc_swap_atomic(
            keypair_bytes,
            recipient_wallet_b58,
            usdc_atomic,
            hash160,
            timelock,
        )
        .await
    }

    /// Claims an on-chain HTLC atomic swap on Solana enforcing `MIN_SIGNER_CLAIM_BUFFER_SECS`.
    pub async fn claim_htlc_swap(
        &self,
        keypair_bytes: &[u8; 64],
        swap_id: [u8; 32],
        secret: [u8; 32],
    ) -> Result<String, String> {
        self.claim_htlc_swap_with_min_buffer(
            keypair_bytes,
            swap_id,
            secret,
            crate::core::script::MIN_SIGNER_CLAIM_BUFFER_SECS,
        )
        .await
    }

    /// Claims an on-chain HTLC atomic swap on Solana enforcing `min_buffer_secs` before timelock.
    pub async fn claim_htlc_swap_with_min_buffer(
        &self,
        keypair_bytes: &[u8; 64],
        swap_id: [u8; 32],
        mut secret: [u8; 32],
        min_buffer_secs: u64,
    ) -> Result<String, String> {
        if swap_id == [0u8; 32] || secret == [0u8; 32] {
            return Err("Swap ID and claim secret cannot be all zeroes".to_string());
        }
        let secret_z = zeroize::Zeroizing::new(secret);
        zeroize::Zeroize::zeroize(&mut secret);
        let prio_fee = self.get_priority_fee_microlamports().await;
        let fee_needed = 5_000 + estimate_priority_fee_lamports(DEFAULT_SOLANA_HTLC_CU_LIMIT, prio_fee);
        self.verify_htlc_caller_sol_preflight(keypair_bytes, fee_needed, true).await?;
        let (swap_pda_b58, _bump) =
            find_program_address(&[b"htlc_swap", &swap_id], &self.program_id)?;
        let res = self.send_rpc("getAccountInfo", json!([swap_pda_b58, { "encoding": "base64", "commitment": self.commitment() }])).await?;
        let val_opt = res.get("value");
        if val_opt.is_none_or(|v| v.is_null()) {
            return Err("Swap PDA account not found (already closed)".to_string());
        }
        let data_b64 = val_opt.and_then(|v| v.get("data")).and_then(|d| d.as_array()).and_then(|a| a.first()).and_then(|s| s.as_str())
            .ok_or_else(|| "Failed to fetch swap PDA data".to_string())?;
        use base64::Engine;
        let data = base64::engine::general_purpose::STANDARD.decode(data_b64).map_err(|e| format!("Base64 decode failed: {}", e))?;
        if data.len() < 231 || data[0] != 1 { return Err("Swap PDA account uninitialized or corrupted".to_string()); }
        if data[1] != 1 { return Err("Swap is not in Active status on Solana".to_string()); }
        let timelock = i64::from_le_bytes(data[190..198].try_into().unwrap_or([0; 8])).max(0) as u64;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
        if now.saturating_add(min_buffer_secs) >= timelock {
            return Err(format!(
                "Cannot claim expired or imminently expiring Solana HTLC swap: {}s remaining (need >= {}s safety buffer)",
                timelock.saturating_sub(now),
                min_buffer_secs
            ));
        }
        if keypair_bytes[32..64] != data[66..98] {
            return Err("Caller keypair does not match on-chain swap receiver".to_string());
        }
        if crate::core::keys::hash160(secret_z.as_ref()) != data[170..190] {
            return Err("Secret hash160 does not match on-chain swap hash160".to_string());
        }
        let mut sender_pubkey = [0u8; 32];
        sender_pubkey.copy_from_slice(&data[34..66]);

        let tx_signature = self
            .send_tx_with_blockhash_retry(|blockhash| {
                build_and_sign_claim_swap_with_priority(
                    keypair_bytes,
                    &self.usdc_mint,
                    &self.program_id,
                    &swap_id,
                    &secret_z,
                    &sender_pubkey,
                    blockhash,
                    DEFAULT_SOLANA_HTLC_CU_LIMIT,
                    prio_fee,
                )
            })
            .await?;
        let pubkey_bytes: [u8; 32] = keypair_bytes[32..64].try_into().unwrap_or([0u8; 32]);
        let receiver_addr = crate::core::keys::base58_encode(&pubkey_bytes);
        self.invalidate_balance_cache(Some(&receiver_addr)).await;
        info!("[{}] Claimed Solana HTLC swap (swap_id: 0x{}, sig: {})", self.chain_id.display_name(), &hex::encode(swap_id)[..8], tx_signature);
        Ok(tx_signature)
    }

    /// Refunds an on-chain HTLC atomic swap on Solana after timelock expiration.
    pub async fn refund_htlc_swap(
        &self,
        keypair_bytes: &[u8; 64],
        swap_id: [u8; 32],
    ) -> Result<String, String> {
        if swap_id == [0u8; 32] {
            return Err("Swap ID cannot be all zeroes".to_string());
        }
        let prio_fee = self.get_priority_fee_microlamports().await;
        let fee_needed = 5_000 + estimate_priority_fee_lamports(DEFAULT_SOLANA_HTLC_CU_LIMIT, prio_fee);
        self.verify_htlc_caller_sol_preflight(keypair_bytes, fee_needed, false).await?;
        let (swap_pda_b58, _bump) =
            find_program_address(&[b"htlc_swap", &swap_id], &self.program_id)?;
        let res = self.send_rpc("getAccountInfo", json!([swap_pda_b58, { "encoding": "base64", "commitment": self.commitment() }])).await?;
        let val_opt = res.get("value");
        if val_opt.is_none_or(|v| v.is_null()) {
            return Err("Swap PDA account not found (already closed)".to_string());
        }
        let data_b64 = val_opt.and_then(|v| v.get("data")).and_then(|d| d.as_array()).and_then(|a| a.first()).and_then(|s| s.as_str())
            .ok_or_else(|| "Failed to fetch swap PDA data for refund".to_string())?;
        use base64::Engine;
        let data = base64::engine::general_purpose::STANDARD.decode(data_b64).map_err(|e| format!("Base64 decode failed: {}", e))?;
        if data.len() < 231 || data[0] != 1 { return Err("Swap PDA account uninitialized or corrupted".to_string()); }
        if data[1] != 1 { return Err("Swap is not in Active status on Solana".to_string()); }
        if keypair_bytes[32..64] != data[34..66] {
            return Err("Caller keypair does not match on-chain swap sender".to_string());
        }
        let timelock = i64::from_le_bytes(data[190..198].try_into().unwrap_or([0; 8])).max(0) as u64;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
        if now < timelock {
            return Err(format!("Solana HTLC timelock has not expired yet: {}s remaining", timelock.saturating_sub(now)));
        }

        let tx_signature = self
            .send_tx_with_blockhash_retry(|blockhash| {
                build_and_sign_refund_swap_with_priority(
                    keypair_bytes,
                    &self.usdc_mint,
                    &self.program_id,
                    &swap_id,
                    blockhash,
                    DEFAULT_SOLANA_HTLC_CU_LIMIT,
                    prio_fee,
                )
            })
            .await?;
        let pubkey_bytes: [u8; 32] = keypair_bytes[32..64].try_into().unwrap_or([0u8; 32]);
        let sender_addr = crate::core::keys::base58_encode(&pubkey_bytes);
        self.invalidate_balance_cache(Some(&sender_addr)).await;
        info!("[{}] Refunded Solana HTLC swap (swap_id: 0x{}, sig: {})", self.chain_id.display_name(), &hex::encode(swap_id)[..8], tx_signature);
        Ok(tx_signature)
    }

    /// Checks whether a deterministic Swap PDA has any prior confirmed transaction invoking our HTLC
    /// program (InitSwap/ClaimSwap/RefundSwap), while ignoring plain `SystemProgram::Transfer` pre-funding
    /// dust attacks and paginating past failed-transaction spam.
    async fn has_prior_program_interaction(&self, swap_pda_b58: &str) -> Result<bool, String> {
        const PAGE_LIMIT: usize = 50;
        const MAX_PAGES: usize = 5;
        let mut before_sig: Option<String> = None;

        for _ in 0..MAX_PAGES {
            let mut opts = serde_json::Map::new();
            opts.insert("limit".to_string(), json!(PAGE_LIMIT));
            opts.insert("commitment".to_string(), json!("confirmed"));
            if let Some(ref b) = before_sig {
                opts.insert("before".to_string(), json!(b));
            }
            let hist = self
                .send_rpc(
                    "getSignaturesForAddress",
                    json!([swap_pda_b58, serde_json::Value::Object(opts)]),
                )
                .await
                .map_err(|e| format!("Failed to verify Swap PDA history before InitSwap: {}", e))?;
            let Some(arr) = hist.as_array() else {
                return Err("Malformed getSignaturesForAddress response for Swap PDA".to_string());
            };
            if arr.is_empty() {
                return Ok(false);
            }

            for item in arr {
                // Skip errored/reverted transactions (failed-tx spam cannot close/claim a PDA)
                if !item.get("err").is_none_or(|e| e.is_null()) {
                    continue;
                }
                let Some(sig) = item.get("signature").and_then(|s| s.as_str()) else {
                    return Err("Malformed confirmed signature entry for Swap PDA".to_string());
                };
                let tx_val = self
                    .send_rpc(
                        "getTransaction",
                        json!([sig, {
                            "encoding": "jsonParsed",
                            "commitment": "confirmed",
                            "maxSupportedTransactionVersion": 0
                        }]),
                    )
                    .await
                    .map_err(|e| {
                        format!(
                            "Failed to inspect prior Swap PDA transaction {} before InitSwap: {}",
                            sig, e
                        )
                    })?;
                if tx_val.is_null() {
                    // Fail closed if RPC pruned a confirmed historical tx on this PDA
                    return Err(format!(
                        "Prior confirmed Swap PDA transaction {} unavailable on RPC; refusing InitSwap fail-closed",
                        sig
                    ));
                }
                if tx_invokes_program(&tx_val, &self.program_id) {
                    return Ok(true);
                }
            }

            if arr.len() < PAGE_LIMIT {
                return Ok(false);
            }
            before_sig = arr
                .last()
                .and_then(|x| x.get("signature"))
                .and_then(|s| s.as_str())
                .map(str::to_string);
            if before_sig.is_none() {
                break;
            }
        }
        // Fail closed if >250 signatures exist on this fresh deterministic PDA without reaching end
        Err("Swap PDA signature history exceeds inspection window (250+ txs); refusing InitSwap fail-closed".to_string())
    }
}

/// Returns `true` if a `jsonParsed` Solana transaction references `program_id` in accountKeys,
/// v0 loadedAddresses, top-level instructions, or inner instructions.
pub(crate) fn tx_invokes_program(tx_val: &serde_json::Value, program_id: &str) -> bool {
    if let Some(keys) = tx_val
        .pointer("/transaction/message/accountKeys")
        .and_then(|v| v.as_array())
    {
        for k in keys {
            let pk = k.as_str().or_else(|| k.get("pubkey").and_then(|p| p.as_str()));
            if pk == Some(program_id) {
                return true;
            }
        }
    }
    for ptr in ["/meta/loadedAddresses/writable", "/meta/loadedAddresses/readonly"] {
        if let Some(addrs) = tx_val.pointer(ptr).and_then(|v| v.as_array()) {
            if addrs.iter().any(|a| a.as_str() == Some(program_id)) {
                return true;
            }
        }
    }
    if let Some(ixs) = tx_val
        .pointer("/transaction/message/instructions")
        .and_then(|v| v.as_array())
    {
        if ixs
            .iter()
            .any(|ix| ix.get("programId").and_then(|p| p.as_str()) == Some(program_id))
        {
            return true;
        }
    }
    if let Some(inner_groups) = tx_val
        .pointer("/meta/innerInstructions")
        .and_then(|v| v.as_array())
    {
        for grp in inner_groups {
            if let Some(ixs) = grp.get("instructions").and_then(|v| v.as_array()) {
                if ixs
                    .iter()
                    .any(|ix| ix.get("programId").and_then(|p| p.as_str()) == Some(program_id))
                {
                    return true;
                }
            }
        }
    }
    false
}

#[cfg(test)]
mod pda_history_tests {
    use super::tx_invokes_program;
    use serde_json::json;

    #[test]
    fn test_tx_invokes_program_ignores_prefund_and_detects_htlc_interactions() {
        let prog = "Ei25k7xHyc21E5XffxvHpiJHNdwaiXF4TEpnVZv6EjKt";
        let prefund_tx = json!({
            "transaction": {
                "message": {
                    "accountKeys": [
                        { "pubkey": "Attacker111111111111111111111111111111111111" },
                        { "pubkey": "SwapPDA1111111111111111111111111111111111111" },
                        { "pubkey": "11111111111111111111111111111111" }
                    ],
                    "instructions": [
                        { "programId": "11111111111111111111111111111111" }
                    ]
                }
            },
            "meta": { "innerInstructions": [], "loadedAddresses": { "writable": [], "readonly": [] } }
        });
        assert!(!tx_invokes_program(&prefund_tx, prog));

        let direct_htlc_tx = json!({
            "transaction": {
                "message": {
                    "accountKeys": [
                        { "pubkey": "Maker111111111111111111111111111111111111111" },
                        { "pubkey": prog }
                    ],
                    "instructions": [{ "programId": prog }]
                }
            },
            "meta": {}
        });
        assert!(tx_invokes_program(&direct_htlc_tx, prog));

        let alt_cpi_tx = json!({
            "transaction": { "message": { "accountKeys": [], "instructions": [] } },
            "meta": {
                "loadedAddresses": { "writable": [], "readonly": [prog] },
                "innerInstructions": [{ "instructions": [{ "programId": prog }] }]
            }
        });
        assert!(tx_invokes_program(&alt_cpi_tx, prog));
    }
}
