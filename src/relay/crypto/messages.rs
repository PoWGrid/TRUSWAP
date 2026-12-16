fn strip_0x_trimmed(raw: &str) -> &str {
    let t = raw.trim();
    t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")).unwrap_or(t)
}

/// Normalizes an address or a 33-byte compressed pubkey hex to a canonical TRU address (Base58Check, starts with 'T')
pub fn normalize_to_tru_address(addr_or_pubkey: &str) -> String {
    let trimmed = addr_or_pubkey.trim();
    let clean = strip_0x_trimmed(trimmed);
    if clean.len() == 66 && (clean.starts_with("02") || clean.starts_with("03")) {
        if let Ok(bytes) = hex::decode(clean) {
            if bytes.len() == 33 {
                let mut arr = [0u8; 33];
                arr.copy_from_slice(&bytes);
                let pkh = crate::core::keys::hash160(&arr);
                return crate::core::keys::pkh_to_tru_address(&pkh);
            }
        }
    }
    trimmed.to_string()
}

/// Formats the canonical domain separation scope binding relay signatures
/// to a specific network (`mainnet`/`testnet`) and deployed HTLC contracts.
pub fn format_relay_domain(is_testnet: bool, base_htlc: &str, solana_program: &str) -> String {
    let net = if is_testnet { "testnet" } else { "mainnet" };
    format!("{}:{}:{}", net, base_htlc.trim().to_lowercase(), solana_program.trim())
}

/// Derives the canonical relay signature domain from a Config instance.
pub fn config_relay_domain(cfg: &crate::config::Config) -> String {
    format_relay_domain(cfg.is_testnet, &cfg.base_htlc_contract, &cfg.solana_htlc_program_id)
}

/// Derives the canonical relay signature domain for default mainnet or testnet config.
pub fn default_relay_domain(is_testnet: bool) -> String {
    let mut cfg = crate::config::Config::default();
    if is_testnet {
        cfg.set_testnet(true);
    }
    config_relay_domain(&cfg)
}

/// Formats unified canonical order message with exact integer atomic units (TRU atoms, USDC micro-units)
/// binding `chain`, `maker_tru_address`, and counter-chain maker address (`base` or `solana`) into a single
/// payload signed by BOTH spending and payout maker keys (eliminates cross-chain/cross-address splice attacks).
#[allow(clippy::too_many_arguments)]
pub fn canonical_order_message_atomic(
    order_id: &str,
    side: &str,
    chain: &str,
    tru_atoms: u64,
    usdc_atomic: u64,
    hash160_hex: &str,
    timelock: u32,
    maker_tru_address: &str,
    maker_counter_address: &str,
    domain: &str,
) -> String {
    let chain_norm = chain.trim().to_ascii_lowercase();
    let canonical_tru = normalize_to_tru_address(maker_tru_address);
    let canonical_counter = if chain_norm == "solana" {
        maker_counter_address.trim().to_string()
    } else {
        let stripped = strip_0x_trimmed(maker_counter_address);
        if stripped.is_empty() {
            String::new()
        } else {
            format!("0x{}", stripped.to_ascii_lowercase())
        }
    };
    format!(
        "TRUSWAP_ORDER_V2:{}:{}:{}:{}:{}.{:08}:{}.{:06}:{}:{}:{}:{}",
        domain.trim(),
        strip_0x_trimmed(order_id).to_ascii_lowercase(),
        side.trim(),
        chain_norm,
        tru_atoms / 100_000_000,
        tru_atoms % 100_000_000,
        usdc_atomic / 1_000_000,
        usdc_atomic % 1_000_000,
        strip_0x_trimmed(hash160_hex).to_ascii_lowercase(),
        timelock,
        canonical_tru,
        canonical_counter,
    )
}

/// Formats the unified canonical message for order intent signing (Base or Solana).
#[allow(clippy::too_many_arguments)]
pub fn canonical_order_message(
    order_id: &str,
    side: &str,
    chain: &str,
    amount_tru: f64,
    amount_usdc: f64,
    hash160_hex: &str,
    timelock: u32,
    maker_tru_address: &str,
    maker_counter_address: &str,
    domain: &str,
) -> String {
    let tru_atoms = crate::core::units::tru_to_atoms(amount_tru).unwrap_or(0);
    let usdc_atomic = crate::core::units::usdc_to_atomic(amount_usdc).unwrap_or(0);
    canonical_order_message_atomic(
        order_id,
        side,
        chain,
        tru_atoms,
        usdc_atomic,
        hash160_hex,
        timelock,
        maker_tru_address,
        maker_counter_address,
        domain,
    )
}

/// Formats the canonical message for order cancellation
pub fn canonical_cancel_message(order_id: &str, maker_identifier: &str, domain: &str) -> String {
    let clean_id = strip_0x_trimmed(order_id).to_lowercase();
    let t_ident = maker_identifier.trim();
    let ident = if t_ident.starts_with("0x") || t_ident.starts_with("0X") {
        t_ident.to_lowercase()
    } else {
        t_ident.to_string()
    };
    format!("TRUSWAP_CANCEL:{}:{}:{}", domain.trim(), clean_id, ident)
}

/// Formats the canonical message for order take intent signing.
/// Always normalizes the TRU identifier to a canonical Base58Check TRU address (`T...`).
pub fn canonical_take_message(
    order_id: &str,
    taker_base_address: &str,
    taker_tru_address: &str,
    domain: &str,
) -> String {
    let canonical_tru = normalize_to_tru_address(taker_tru_address);
    format!(
        "TRUSWAP_TAKE:{}:{}:{}:{}",
        domain.trim(),
        strip_0x_trimmed(order_id).to_lowercase(),
        taker_base_address.trim().to_lowercase(),
        canonical_tru
    )
}

/// Formats the canonical message for Solana order take intent signing
pub fn canonical_take_message_solana(
    order_id: &str,
    taker_solana_address: &str,
    taker_tru_address: &str,
    domain: &str,
) -> String {
    let canonical_tru = normalize_to_tru_address(taker_tru_address);
    format!(
        "TRUSWAP_SOLANA_TAKE:{}:{}:{}:{}",
        domain.trim(),
        strip_0x_trimmed(order_id).to_lowercase(),
        taker_solana_address.trim(),
        canonical_tru
    )
}

/// Formats the canonical message for WebSocket Heartbeat session ownership authentication.
pub fn canonical_heartbeat_message(
    timestamp: u64,
    base_address: Option<&str>,
    solana_address: Option<&str>,
    tru_address: Option<&str>,
    domain: &str,
) -> String {
    let norm_base = base_address
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| format!("0x{}", strip_0x_trimmed(s).to_lowercase()))
        .unwrap_or_default();
    let norm_sol = solana_address
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_default();
    let norm_tru = tru_address
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(normalize_to_tru_address)
        .unwrap_or_default();
    format!(
        "TRUSWAP_HEARTBEAT:{}:{}:{}:{}:{}",
        domain.trim(),
        timestamp,
        norm_base,
        norm_sol,
        norm_tru
    )
}

/// Canonical signing string for authenticating E2EE SwapRecord backup uploads to the Relay.
pub fn canonical_backup_upsert_message(
    owner_address: &str,
    record_id: &str,
    updated_at: u64,
    terminal: bool,
    ciphertext_sha256_hex: &str,
    nonce_b64: &str,
    domain: &str,
) -> String {
    let ct_hash = strip_0x_trimmed(ciphertext_sha256_hex).to_lowercase();
    format!(
        "TRUSWAP_BACKUP_UPSERT_V1|owner={}|id={}|ts={}|term={}|ct={}|nonce={}|domain={}",
        normalize_to_tru_address(owner_address),
        record_id.trim().to_lowercase(),
        updated_at,
        if terminal { 1 } else { 0 },
        ct_hash,
        nonce_b64.trim(),
        domain.trim()
    )
}

/// Canonical signing string for authenticating E2EE SwapRecord backup downloads from the Relay.
pub fn canonical_backup_fetch_message(
    owner_address: &str,
    timestamp: u64,
    domain: &str,
) -> String {
    format!(
        "TRUSWAP_BACKUP_FETCH_V1|owner={}|ts={}|domain={}",
        normalize_to_tru_address(owner_address),
        timestamp,
        domain.trim()
    )
}

