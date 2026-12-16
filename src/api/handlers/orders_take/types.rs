use crate::api::routes::AppState;
use crate::swap::orderbook::UnifiedOrder;

pub struct TakeContext<'a> {
    pub state: &'a AppState,
    pub order: UnifiedOrder,
    pub is_solana: bool,
    pub hash_bytes: [u8; 20],
    pub our_tru_pubkey: String,
    pub our_tru_addr: String,
    pub our_base_addr: String,
    pub our_sol_addr: String,
    pub signature_base: Option<String>,
    pub signature_solana: Option<String>,
    pub signature_tru: Option<String>,
    pub chain_str: String,
    pub account_index: u32,
}

/// Builds a chain-scoped TakeOrderPayload without leaking cross-chain addresses.
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_take_order_payload(
    order_id: &str,
    is_solana: bool,
    chain: &str,
    our_base_addr: &str,
    our_sol_addr: &str,
    our_tru_addr: &str,
    our_tru_pubkey: &str,
    signature_base: Option<String>,
    signature_solana: Option<String>,
    signature_tru: Option<String>,
) -> crate::relay::protocol::TakeOrderPayload {
    crate::relay::protocol::TakeOrderPayload {
        order_id: order_id.to_string(),
        taker_base_address: if !is_solana {
            our_base_addr.to_string()
        } else {
            String::new()
        },
        taker_solana_address: if is_solana && !our_sol_addr.is_empty() {
            Some(our_sol_addr.to_string())
        } else {
            None
        },
        chain: chain.to_string(),
        taker_tru_address: our_tru_addr.to_string(),
        taker_tru_pubkey: Some(our_tru_pubkey.to_string()),
        signature_base,
        signature_solana,
        signature_tru,
    }
}

impl<'a> TakeContext<'a> {
    /// Builds a chain-scoped TakeOrderPayload from this take context.
    pub(crate) fn build_take_payload(&self) -> crate::relay::protocol::TakeOrderPayload {
        build_take_order_payload(
            &self.order.id,
            self.is_solana,
            &self.chain_str,
            &self.our_base_addr,
            &self.our_sol_addr,
            &self.our_tru_addr,
            &self.our_tru_pubkey,
            self.signature_base.clone(),
            self.signature_solana.clone(),
            self.signature_tru.clone(),
        )
    }
}

pub(crate) fn ensure_no_active_swap_conflict(
    records: &[crate::wallet::keystore::SwapRecord],
    hash160: &[u8; 20],
) -> Result<(), String> {
    if let Some(existing) = records.iter().find(|r| &r.hash160 == hash160) {
        if (existing.status != 2 && existing.status != 3) || existing.secret != [0u8; 32] {
            return Err(format!(
                "Vault already has an active or settled swap record for hash160 0x{} (status={}, step={})",
                hex::encode(&hash160[..4]),
                existing.status,
                existing.step
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{build_take_order_payload, ensure_no_active_swap_conflict};
    use crate::wallet::keystore::SwapRecord;

    fn mk_rec(hash160: [u8; 20], status: u8, step: u8, secret: [u8; 32]) -> SwapRecord {
        SwapRecord {
            swap_id: [0u8; 32], secret, hash160, direction: 2, step, status,
            tru_atoms: 100_000_000, usdc_atomic: 1_000_000, timelock: 0,
            created_at: 0, beneficiary: String::new(), account_index: 0,
        }
    }

    #[test]
    fn test_ensure_no_active_swap_conflict_blocks_live_and_secret_records() {
        let h = [0x33u8; 20];
        assert!(ensure_no_active_swap_conflict(&[mk_rec(h, 0, 2, [0u8; 32])], &h).is_err());
        assert!(ensure_no_active_swap_conflict(&[mk_rec(h, 1, 5, [0u8; 32])], &h).is_err());
        assert!(ensure_no_active_swap_conflict(&[mk_rec(h, 2, 4, [0x99u8; 32])], &h).is_err());
        assert!(ensure_no_active_swap_conflict(&[mk_rec(h, 2, 4, [0u8; 32])], &h).is_ok());
        assert!(ensure_no_active_swap_conflict(&[mk_rec(h, 3, 2, [0u8; 32])], &h).is_ok());
    }

    #[test]
    fn test_build_take_order_payload_scopes_cross_chain_addresses() {
        let base = build_take_order_payload(
            "ord1", false, "base", "0xBase", "SolAddr", "TTru", "02pk",
            Some("sb".into()), None, Some("st".into()),
        );
        assert_eq!(base.taker_base_address, "0xBase");
        assert_eq!(base.taker_solana_address, None);

        let sol = build_take_order_payload(
            "ord2", true, "solana", "0xBase", "SolAddr", "TTru", "02pk",
            None, Some("ss".into()), Some("st".into()),
        );
        assert_eq!(sol.taker_base_address, "");
        assert_eq!(sol.taker_solana_address.as_deref(), Some("SolAddr"));
    }
}

