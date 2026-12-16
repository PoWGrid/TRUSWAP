use std::time::{SystemTime, UNIX_EPOCH};

use super::types::{boxed_relay_err, RelayResult, RelayServerContext};
use crate::relay::crypto::{
    canonical_heartbeat_message, normalize_to_tru_address, recover_personal_sign_address,
    recover_tru_address, verify_solana_signature,
};
use crate::relay::protocol::{HeartbeatPayload, RelayBroadcastEvent};

const MAX_HEARTBEAT_SKEW_SECS: u64 = 60;

fn auth_err(msg: impl Into<String>) -> Box<RelayBroadcastEvent> {
    boxed_relay_err("HEARTBEAT_AUTH_FAILED", msg)
}

fn norm_base_addr(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let clean = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .unwrap_or(trimmed);
    if clean.len() != 40 || !clean.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(format!("0x{}", clean.to_ascii_lowercase()))
}

/// Validates cryptographic ownership proofs for WebSocket Heartbeat maker associations.
pub async fn handle_heartbeat(
    ctx: &RelayServerContext,
    session_id: u64,
    payload: &HeartbeatPayload,
) -> RelayResult<()> {
    ctx.orderbook.touch_session(session_id).await;

    let base_raw = payload.maker_base_address.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let sol_raw = payload.maker_solana_address.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let tru_raw = payload.maker_tru_address.as_deref().map(str::trim).filter(|s| !s.is_empty());

    if base_raw.is_none() && sol_raw.is_none() && tru_raw.is_none() {
        return Ok(());
    }

    let ts = payload.timestamp.ok_or_else(|| {
        auth_err("Heartbeat claiming maker address must include timestamp")
    })?;
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    if now_secs.abs_diff(ts) > MAX_HEARTBEAT_SKEW_SECS {
        return Err(auth_err("Heartbeat timestamp expired or skewed beyond 60s window"));
    }

    let dom = ctx.relay_domain();
    let canonical = canonical_heartbeat_message(ts, base_raw, sol_raw, tru_raw, &dom);

    let validated_base = if let Some(b) = base_raw {
        let expected = norm_base_addr(b).ok_or_else(|| auth_err("Invalid maker_base_address format"))?;
        let sig = payload
            .signature_base
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| auth_err("Missing signature_base for claimed maker_base_address"))?;
        let recovered = recover_personal_sign_address(&canonical, sig)
            .map_err(|e| auth_err(format!("Invalid Base heartbeat signature: {}", e)))?;
        if !recovered.eq_ignore_ascii_case(&expected) {
            return Err(auth_err("Base heartbeat signature does not match maker_base_address"));
        }
        Some(expected)
    } else {
        None
    };

    let validated_sol = if let Some(s) = sol_raw {
        if s == "11111111111111111111111111111111" {
            return Err(auth_err("Invalid zero Solana address in heartbeat"));
        }
        let sig = payload
            .signature_solana
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| auth_err("Missing signature_solana for claimed maker_solana_address"))?;
        match verify_solana_signature(&canonical, sig, s) {
            Ok(true) => Some(s),
            Ok(false) => {
                return Err(auth_err("Solana heartbeat signature does not match maker_solana_address"));
            }
            Err(e) => {
                return Err(auth_err(format!("Invalid Solana heartbeat signature: {}", e)));
            }
        }
    } else {
        None
    };

    let validated_tru = if let Some(t) = tru_raw {
        let expected = normalize_to_tru_address(t);
        if expected.is_empty() {
            return Err(auth_err("Invalid maker_tru_address format"));
        }
        let sig = payload
            .signature_tru
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .ok_or_else(|| auth_err("Missing signature_tru for claimed maker_tru_address"))?;
        let recovered = recover_tru_address(&canonical, sig)
            .map_err(|e| auth_err(format!("Invalid TRU heartbeat signature: {}", e)))?;
        if normalize_to_tru_address(&recovered) != expected {
            return Err(auth_err("TRU heartbeat signature does not match maker_tru_address"));
        }
        Some(expected)
    } else {
        None
    };

    if let Some(ref base_addr) = validated_base {
        ctx.orderbook.associate_session_maker(session_id, base_addr).await;
    }
    if let Some(sol_addr) = validated_sol {
        ctx.orderbook.associate_session_maker_solana(session_id, sol_addr).await;
    }
    if let Some(ref tru_addr) = validated_tru {
        ctx.orderbook.associate_session_maker_tru(session_id, tru_addr).await;
    }

    Ok(())
}

