use tracing::info;
use crate::relay::crypto::{
    canonical_take_message, canonical_take_message_solana,
    recover_personal_sign_address, recover_tru_address, verify_solana_signature,
};
use crate::relay::protocol::{RelayBroadcastEvent, RelayOrder, TakeOrderPayload};

pub(crate) fn normalize_base_addr(raw: &str) -> String {
    let trimmed = raw.trim();
    let clean = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .unwrap_or(trimmed);
    format!("0x{}", clean.to_ascii_lowercase())
}

fn sol_addr_err(code: &str, msg: &str) -> Box<RelayBroadcastEvent> {
    Box::new(RelayBroadcastEvent::Error {
        code: code.to_string(),
        message: msg.to_string(),
    })
}

fn validate_solana_taker_addr(payload: &TakeOrderPayload) -> Result<&str, Box<RelayBroadcastEvent>> {
    match payload.taker_solana_address.as_deref().map(|s| s.trim()) {
        Some(s) if s.len() >= 32 && s.len() <= 44 => {
            let decoded = crate::core::keys::base58_decode(s);
            if !decoded
                .as_ref()
                .map(|b| b.len() == 32 && !b.iter().all(|&x| x == 0))
                .unwrap_or(false)
            {
                return Err(sol_addr_err(
                    "INVALID_SOLANA_ADDRESS",
                    "taker_solana_address must be a valid non-zero 32-byte Base58 Solana address",
                ));
            }
            Ok(s)
        }
        _ => Err(sol_addr_err(
            "MISSING_SOLANA_ADDRESS",
            "taker_solana_address is required for Solana take orders",
        )),
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VerifiedTakerAuth {
    pub base: bool,
    pub solana: bool,
    pub tru: bool,
}

fn taker_sig_err(msg: impl Into<String>) -> Box<RelayBroadcastEvent> {
    Box::new(RelayBroadcastEvent::Error {
        code: "INVALID_TAKER_SIGNATURE".to_string(),
        message: msg.into(),
    })
}

pub fn verify_taker_signature(
    order: &RelayOrder,
    payload: &TakeOrderPayload,
    canonical_taker_tru: &str,
    domain: &str,
) -> Result<VerifiedTakerAuth, Box<RelayBroadcastEvent>> {
    let is_order_solana = order.chain.eq_ignore_ascii_case("solana");
    let norm_base = normalize_base_addr(&payload.taker_base_address);
    let sol_addr_opt = if is_order_solana {
        Some(validate_solana_taker_addr(payload)?)
    } else {
        None
    };

    let canon = if let Some(sol_addr) = sol_addr_opt {
        canonical_take_message_solana(&payload.order_id, sol_addr, canonical_taker_tru, domain)
    } else {
        canonical_take_message(&payload.order_id, &norm_base, canonical_taker_tru, domain)
    };

    let mut auth = VerifiedTakerAuth::default();

    // P0-1 defense: reject unused cross-chain signature fields so callers cannot mutate
    // unused signature strings to bypass consumed_take_sigs replay protection.
    if is_order_solana && payload.signature_base.as_deref().is_some_and(|s| !s.trim().is_empty()) {
        return Err(taker_sig_err("Solana TakeOrder must not include signature_base"));
    }
    if !is_order_solana && payload.signature_solana.as_deref().is_some_and(|s| !s.trim().is_empty()) {
        return Err(taker_sig_err("Base TakeOrder must not include signature_solana"));
    }

    if !is_order_solana {
        if let Some(ref sig_base) = payload.signature_base {
            let clean_sig = sig_base.trim();
            if !clean_sig.is_empty() {
                let rec_ok = recover_personal_sign_address(&canon, clean_sig)
                    .map(|rec| {
                        if normalize_base_addr(&rec) == norm_base {
                            info!("[RELAY-TAKE] Order {} verified by Base taker signature {}", payload.order_id, rec);
                            true
                        } else {
                            false
                        }
                    })
                    .unwrap_or(false);
                if !rec_ok {
                    return Err(taker_sig_err("Base taker signature does not match taker_base_address"));
                }
                auth.base = true;
            }
        }
    } else if let Some(sol_addr) = sol_addr_opt {
        if let Some(ref sig_sol) = payload.signature_solana {
            let clean_sig = sig_sol.trim();
            if !clean_sig.is_empty() {
                if verify_solana_signature(&canon, clean_sig, sol_addr).unwrap_or(false) {
                    info!("[RELAY-TAKE] Order {} verified by Solana taker signature {}", payload.order_id, sol_addr);
                    auth.solana = true;
                } else {
                    return Err(taker_sig_err("Solana taker signature does not match taker_solana_address"));
                }
            }
        }
    }

    if let Some(ref sig_tru) = payload.signature_tru {
        let clean_sig = sig_tru.trim();
        if !clean_sig.is_empty() {
            let rec_ok = recover_tru_address(&canon, clean_sig)
                .map(|rec_tru| {
                    if rec_tru == canonical_taker_tru {
                        info!("[RELAY-TAKE] Order {} verified by TRU taker signature {}", payload.order_id, rec_tru);
                        true
                    } else {
                        false
                    }
                })
                .unwrap_or(false);
            if !rec_ok {
                return Err(taker_sig_err("TRU taker signature does not match taker_tru_address"));
            }
            auth.tru = true;
        }
    }

    let payout_ok = if is_order_solana { auth.solana } else { auth.base };
    // Security: require BOTH the TRU key signature and the counter-chain (Base/Solana) key signature
    // on both SellTru and BuyTru takes so neither spending nor payout addresses can be spoofed.
    let spending_ok = auth.tru && payout_ok;

    if !spending_ok {
        let req_sig = if is_order_solana {
            "both TRU and Solana (Ed25519) cryptographic signatures proving ownership of taker addresses"
        } else {
            "both TRU and Base (EVM personal_sign) cryptographic signatures proving ownership of taker addresses"
        };
        return Err(taker_sig_err(format!("TakeOrder requires {}", req_sig)));
    }

    Ok(auth)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::relay::crypto::{pubkey_to_eth_address, sign_personal_message};
    use crate::relay::protocol::RelayOrderSide;

    fn sample_order(chain: &str) -> RelayOrder {
        RelayOrder {
            order_id: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_string(),
            side: RelayOrderSide::SellTru,
            amount_tru: 5.0,
            amount_usdc: 25.0,
            price: 5.0,
            hash160_hex: "aa".repeat(20),
            timelock: 1_800_000_000,
            maker_tru_address: "TLXm111111111111111111111111111111".to_string(),
            maker_tru_pubkey: None,
            maker_base_address: "0x1111111111111111111111111111111111111111".to_string(),
            maker_solana_address: None,
            chain: chain.to_string(),
            created_at: 1_800_000_000,
            is_matched: false,
        }
    }

    #[test]
    fn test_verify_taker_signature_normalizes_whitespace_and_prefix() {
        let secp = secp256k1::Secp256k1::new();
        let priv_bytes = [0x22u8; 32];
        let sk = secp256k1::SecretKey::from_slice(&priv_bytes).unwrap();
        let pk = secp256k1::PublicKey::from_secret_key(&secp, &sk);
        let eth_addr = pubkey_to_eth_address(&pk);
        let taker_tru_kp = crate::core::keys::generate_keypair();
        let taker_tru = taker_tru_kp.address.clone();
        let order = sample_order("base");
        let dom = crate::relay::crypto::default_relay_domain(false);
        let msg = canonical_take_message(&order.order_id, &eth_addr, &taker_tru, &dom);
        let sig = sign_personal_message(&msg, &priv_bytes).unwrap();
        let sig_tru = crate::relay::crypto::sign_tru_message(&msg, &taker_tru_kp.priv_key).unwrap();

        let padded_no_prefix = format!("  {}  ", eth_addr.strip_prefix("0x").unwrap().to_uppercase());
        // Missing TRU signature on SellTru must be rejected
        let missing_tru_payload = TakeOrderPayload {
            order_id: order.order_id.clone(),
            taker_base_address: padded_no_prefix.clone(),
            taker_solana_address: None,
            chain: "base".to_string(),
            taker_tru_address: taker_tru.clone(),
            taker_tru_pubkey: None,
            signature_base: Some(sig.clone()),
            signature_solana: None,
            signature_tru: None,
        };
        assert!(verify_taker_signature(&order, &missing_tru_payload, &taker_tru, &dom).is_err());

        let payload = TakeOrderPayload {
            order_id: order.order_id.clone(),
            taker_base_address: padded_no_prefix,
            taker_solana_address: None,
            chain: "base".to_string(),
            taker_tru_address: taker_tru.clone(),
            taker_tru_pubkey: None,
            signature_base: Some(sig),
            signature_solana: None,
            signature_tru: Some(sig_tru),
        };
        assert!(verify_taker_signature(&order, &payload, &taker_tru, &dom).is_ok());

        let zero_sol_order = sample_order("solana");
        let sol_bad = TakeOrderPayload {
            taker_solana_address: Some("11111111111111111111111111111111".to_string()),
            chain: "solana".to_string(),
            signature_base: None,
            ..payload
        };
        let err = verify_taker_signature(&zero_sol_order, &sol_bad, &taker_tru, &dom).unwrap_err();
        assert!(matches!(*err, RelayBroadcastEvent::Error { code, .. } if code == "INVALID_SOLANA_ADDRESS"));
    }
}
