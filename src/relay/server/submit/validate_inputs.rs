use super::super::types::RelayServerContext;
use crate::relay::protocol::{RelayBroadcastEvent, SignedOrderPayload};

pub struct ValidatedInputData {
    pub is_solana: bool,
    pub clean_base: String,
    pub clean_solana: Option<String>,
    pub clean_hash: String,
    pub clean_maker_tru: String,
}

fn input_err(code: &str, message: impl Into<String>) -> Box<RelayBroadcastEvent> {
    Box::new(RelayBroadcastEvent::Error {
        code: code.to_string(),
        message: message.into(),
    })
}

pub fn validate_order_inputs(
    ctx: &RelayServerContext,
    payload: &SignedOrderPayload,
) -> Result<ValidatedInputData, Box<RelayBroadcastEvent>> {
    let chain_lower = payload.chain.trim().to_ascii_lowercase();
    if chain_lower != "base" && chain_lower != "solana" {
        return Err(input_err(
            "INVALID_CHAIN",
            "Order chain must be either 'base' or 'solana'",
        ));
    }
    let is_solana = chain_lower == "solana";
    if payload.order_id.is_empty()
        || payload.order_id.len() > 128
        || !payload
            .order_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(input_err(
            "INVALID_ORDER_ID",
            "order_id must be non-empty, <= 128 ASCII chars ([A-Za-z0-9_-])",
        ));
    }

    let clean_maker_tru = crate::relay::crypto::normalize_to_tru_address(&payload.maker_tru_address);
    let trimmed_base = payload.maker_base_address.trim();
    let base_hex = trimmed_base
        .strip_prefix("0x")
        .or_else(|| trimmed_base.strip_prefix("0X"))
        .unwrap_or(trimmed_base);

    // Validate numeric and format constraints before crypto verification and rate limiting
    if !payload.amount_tru.is_finite()
        || payload.amount_tru <= 0.0
        || payload.amount_tru > 100_000_000.0
        || !payload.amount_usdc.is_finite()
        || payload.amount_usdc <= 0.0
        || payload.amount_usdc > 1_000_000_000.0
    {
        return Err(input_err(
            "INVALID_AMOUNT",
            "Amounts must be strictly positive finite numbers within network limits (max 100M TRU, max 1B USDC)",
        ));
    }

    let atoms = crate::core::units::tru_to_atoms(payload.amount_tru).unwrap_or(0);
    let usdc_atomic = crate::core::units::usdc_to_atomic(payload.amount_usdc).unwrap_or(0);
    if atoms < crate::wallet::vault::client::TruLiteClient::DUST_LIMIT_ATOMS
        || usdc_atomic < crate::config::constants::MIN_ORDER_USDC_ATOMIC
    {
        return Err(input_err(
            "DUST_AMOUNT",
            format!(
                "Amount too small: minimum order size is {} TRU atoms and {:.2} USDC",
                crate::wallet::vault::client::TruLiteClient::DUST_LIMIT_ATOMS,
                crate::config::constants::MIN_ORDER_USDC
            ),
        ));
    }

    let now_sec = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as u32;
    let min_allowed_tl = now_sec.saturating_add(900); // at least 15m in future (matching BaseHTLC / network min)
    let max_allowed_tl = now_sec.saturating_add(31536000); // 1 year maximum
    if payload.timelock < min_allowed_tl || payload.timelock > max_allowed_tl {
        return Err(input_err(
            "INVALID_TIMELOCK",
            "Order timelock must be at least 15 minutes and at most 1 year in the future",
        ));
    }

    let hash_trimmed = payload.hash160_hex.trim();
    let clean_hash = hash_trimmed
        .strip_prefix("0x")
        .or_else(|| hash_trimmed.strip_prefix("0X"))
        .unwrap_or(hash_trimmed)
        .to_string();
    if clean_hash.len() != 40
        || clean_hash.chars().all(|c| c == '0')
        || clean_hash.eq_ignore_ascii_case(crate::core::keys::HASH160_ZERO_SECRET_HEX)
        || hex::decode(&clean_hash).is_err()
    {
        return Err(input_err(
            "INVALID_HASH160",
            "hash160 must be a valid non-zero 20-byte (40-char) hex string and not HASH160(0)",
        ));
    }

    let mut clean_base = String::new();
    if !is_solana {
        let usdc_trimmed = ctx.base_watcher.usdc_contract.trim();
        let usdc_clean = usdc_trimmed
            .strip_prefix("0x")
            .or_else(|| usdc_trimmed.strip_prefix("0X"))
            .unwrap_or(usdc_trimmed);
        if base_hex.len() != 40
            || base_hex.chars().all(|c| c == '0')
            || hex::decode(base_hex).is_err()
            || base_hex.eq_ignore_ascii_case(usdc_clean)
        {
            return Err(input_err(
                "INVALID_BASE_ADDRESS",
                "maker_base_address must be a valid non-zero 20-byte (40-hex) user EVM address, not the token contract",
            ));
        }
        clean_base = base_hex.to_lowercase();
    } else {
        let sol_addr = match payload.maker_solana_address.as_deref().map(|s| s.trim()) {
            Some(s) if !s.is_empty() => s,
            _ => {
                return Err(input_err(
                    "MISSING_SOLANA_ADDRESS",
                    "maker_solana_address is required for Solana orders",
                ));
            }
        };
        let decoded = crate::core::keys::base58_decode(sol_addr);
        if sol_addr.len() < 32
            || sol_addr.len() > 44
            || !decoded.as_ref().map(|b| b.len() == 32 && !b.iter().all(|&x| x == 0)).unwrap_or(false)
            || sol_addr == ctx.solana_watcher.program_id
            || sol_addr == ctx.solana_watcher.usdc_mint
            || sol_addr == crate::chains::solana::types::TOKEN_PROGRAM_ID_B58
            || sol_addr == crate::chains::solana::types::ASSOCIATED_TOKEN_PROGRAM_ID_B58
            || sol_addr == crate::chains::solana::types::SYSTEM_PROGRAM_ID_B58
        {
            return Err(input_err(
                "INVALID_SOLANA_ADDRESS",
                "maker_solana_address must be a valid non-zero 32-byte Base58 user wallet address, not a program or mint",
            ));
        }
    }

    if !crate::core::script::is_valid_tru_destination(&clean_maker_tru) {
        return Err(input_err(
            "INVALID_TRU_ADDRESS",
            "Invalid TRU address or quantum descriptor format",
        ));
    }

    let clean_solana = if is_solana {
        payload.maker_solana_address.as_deref().map(|s| s.trim().to_string())
    } else {
        None
    };

    Ok(ValidatedInputData {
        is_solana,
        clean_base,
        clean_solana,
        clean_hash,
        clean_maker_tru,
    })
}

