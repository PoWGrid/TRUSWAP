use tracing::info;

use crate::relay::crypto::{
    canonical_order_message, normalize_to_tru_address, recover_personal_sign_address,
    recover_tru_address, verify_solana_signature,
};
use crate::relay::protocol::{RelayBroadcastEvent, RelayOrderSide, SignedOrderPayload};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VerifiedMakerAuth {
    pub tru: bool,
    pub base: bool,
    pub solana: bool,
}

fn auth_err(msg: impl Into<String>) -> Box<RelayBroadcastEvent> {
    Box::new(RelayBroadcastEvent::Error {
        code: "CRYPTO_VERIFY_FAILED".to_string(),
        message: msg.into(),
    })
}

pub fn verify_order_signature(
    payload: &SignedOrderPayload,
    is_solana: bool,
    clean_hash: &str,
    domain: &str,
) -> Result<VerifiedMakerAuth, Box<RelayBroadcastEvent>> {
    // Reject non-empty unused cross-chain signatures to prevent cross-chain signature confusion
    if is_solana && !payload.signature_base.trim().is_empty() {
        return Err(auth_err("Solana order must not include signature_base"));
    }
    if !is_solana
        && payload
            .signature_solana
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
    {
        return Err(auth_err("Base order must not include signature_solana"));
    }

    let chain_str = if is_solana { "solana" } else { "base" };
    let clean_tru_target = normalize_to_tru_address(&payload.maker_tru_address);
    let counter_addr = if is_solana {
        payload
            .maker_solana_address
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| auth_err("Missing maker_solana_address for Solana order"))?
    } else {
        payload.maker_base_address.trim()
    };

    // Unified v2 canonical message binds chain + maker_tru_address + counter-chain maker address
    // in BOTH spending and payout signatures (prevents cross-chain/cross-address signature splicing).
    let canonical_msg = canonical_order_message(
        &payload.order_id,
        payload.side.as_str(),
        chain_str,
        payload.amount_tru,
        payload.amount_usdc,
        clean_hash,
        payload.timelock,
        &clean_tru_target,
        counter_addr,
        domain,
    );

    let mut auth = VerifiedMakerAuth::default();

    // 1. TRU signature check
    if let Some(ref sig_tru) = payload.signature_tru {
        let clean_sig = sig_tru.trim();
        if !clean_sig.is_empty() {
            let matched = match recover_tru_address(&canonical_msg, clean_sig) {
                Ok(rec_tru) if rec_tru == clean_tru_target => {
                    info!(
                        "[RELAY-SUBMIT] Order {} verified by TRU maker signature {}",
                        payload.order_id, rec_tru
                    );
                    true
                }
                _ => false,
            };
            if !matched {
                return Err(auth_err("TRU maker signature does not match maker_tru_address"));
            }
            auth.tru = true;
        }
    }

    // 2. Solana Ed25519 signature check
    if is_solana {
        if let Some(ref sig_sol) = payload.signature_solana {
            let clean_sig = sig_sol.trim();
            if !clean_sig.is_empty() {
                if verify_solana_signature(&canonical_msg, clean_sig, counter_addr).unwrap_or(false) {
                    info!(
                        "[RELAY-SUBMIT] Order {} verified by Solana maker signature {}",
                        payload.order_id, counter_addr
                    );
                    auth.solana = true;
                } else {
                    return Err(auth_err("Solana maker signature does not match maker_solana_address"));
                }
            }
        }
    }

    // 3. Base EVM signature check
    if !is_solana && !payload.signature_base.trim().is_empty() {
        let norm_evm = |raw: &str| -> String {
            let t = raw.trim();
            let body = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")).unwrap_or(t);
            format!("0x{}", body.to_lowercase())
        };
        let matched = recover_personal_sign_address(&canonical_msg, &payload.signature_base)
            .map(|recovered_addr| {
                if norm_evm(&recovered_addr) == norm_evm(&payload.maker_base_address) {
                    info!(
                        "[RELAY-SUBMIT] Order {} verified by Base EVM maker signature {}",
                        payload.order_id, recovered_addr
                    );
                    true
                } else {
                    false
                }
            })
            .unwrap_or(false);
        if !matched {
            return Err(auth_err("Base EVM maker signature does not match maker_base_address"));
        }
        auth.base = true;
    }

    // Require cryptographic ownership of both the spending wallet and payout wallet.
    let (spending_ok, payout_ok) = match payload.side {
        RelayOrderSide::SellTru => (
            auth.tru,
            if is_solana { auth.solana } else { auth.base },
        ),
        RelayOrderSide::BuyTru if is_solana => (auth.solana, auth.tru),
        RelayOrderSide::BuyTru => (auth.base, auth.tru),
    };
    if !spending_ok {
        return Err(auth_err(
            "Failed to verify cryptographic signature for spending maker address",
        ));
    }
    if !payout_ok {
        return Err(auth_err(
            "Order requires verified cryptographic signature for payout address",
        ));
    }

    Ok(auth)
}

