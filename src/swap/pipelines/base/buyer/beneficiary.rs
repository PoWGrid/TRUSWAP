use crate::swap::context::SwapContext;

pub async fn resolve_base_beneficiary(
    ctx: &SwapContext,
    hash_hex: &str,
    beneficiary: &str,
) -> String {
    let all_base_addrs: std::collections::HashSet<String> = {
        let mut v = ctx.vault.lock().await;
        let mut set = std::collections::HashSet::new();
        if let Ok(accs) = v.get_accounts() {
            for a in accs {
                if !a.base_address.is_empty() {
                    set.insert(a.base_address.to_lowercase());
                }
            }
        }
        if let Ok(active_b) = v.get_base_address() {
            set.insert(active_b.to_lowercase());
        }
        set
    };

    let (htlc_contract, usdc_contract) = if let Some(signer) = ctx.evm_signer.read().await.as_ref() {
        (signer.htlc_contract.to_lowercase(), signer.usdc_contract.to_lowercase())
    } else {
        (String::new(), "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913".to_string())
    };

    let is_valid_candidate = |addr: &str| -> bool {
        let clean = addr.to_lowercase();
        addr.starts_with("0x")
            && addr.len() == 42
            && hex::decode(&addr[2..]).map(|b| b.len() == 20 && !b.iter().all(|&x| x == 0)).unwrap_or(false)
            && !all_base_addrs.contains(&clean)
            && clean != htlc_contract
            && clean != usdc_contract
    };

    if is_valid_candidate(beneficiary) {
        return beneficiary.to_string();
    }
    if let Some(tb) = ctx.orderbook.get_taker_base(hash_hex).await {
        if is_valid_candidate(&tb) {
            return tb;
        }
    }
    if let Some(o) = ctx.orderbook.get_order_by_hash(hash_hex).await {
        if let Some(ref tb) = o.taker_base_address {
            if is_valid_candidate(tb) {
                return tb.clone();
            }
        }
        if let Some(ref mb) = o.maker_base_address {
            if is_valid_candidate(mb) {
                return mb.clone();
            }
        }
    }
    if is_valid_candidate(beneficiary) {
        beneficiary.to_string()
    } else {
        String::new()
    }
}
