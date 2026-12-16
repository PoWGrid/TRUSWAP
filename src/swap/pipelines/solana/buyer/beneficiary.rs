use crate::swap::context::SwapContext;

pub async fn resolve_solana_beneficiary(
    ctx: &SwapContext,
    beneficiary: &str,
    hash_hex: &str,
    own_sol_addr: &str,
) -> Option<String> {
    let all_sol_addrs: std::collections::HashSet<String> = {
        let mut v = ctx.vault.lock().await;
        let mut set = std::collections::HashSet::new();
        if let Ok(accs) = v.get_accounts() {
            for a in accs {
                if !a.solana_address.is_empty() {
                    set.insert(a.solana_address);
                }
            }
        }
        if let Ok(active_s) = v.get_solana_address() {
            set.insert(active_s);
        }
        if !own_sol_addr.is_empty() {
            set.insert(own_sol_addr.to_string());
        }
        set
    };

    let (program_id, usdc_mint) = if let Some(w) = ctx.solana_watcher.read().await.as_ref() {
        (w.program_id().to_string(), w.usdc_mint().to_string())
    } else {
        (String::new(), String::new())
    };

    let is_valid_sol_addr = |s: &str| {
        !all_sol_addrs.contains(s)
            && s != program_id
            && s != usdc_mint
            && s != crate::chains::solana::types::TOKEN_PROGRAM_ID_B58
            && s != crate::chains::solana::types::ASSOCIATED_TOKEN_PROGRAM_ID_B58
            && s != crate::chains::solana::types::SYSTEM_PROGRAM_ID_B58
            && crate::core::keys::base58_decode(s)
                .map(|b| b.len() == 32 && !b.iter().all(|&x| x == 0))
                .unwrap_or(false)
    };

    let mut target_beneficiary = beneficiary.to_string();
    let is_self_or_invalid = target_beneficiary.is_empty()
        || target_beneficiary.starts_with("0x")
        || target_beneficiary.starts_with("chain:")
        || !is_valid_sol_addr(&target_beneficiary);

    if is_self_or_invalid {
        if let Some(sol) = ctx
            .orderbook
            .get_taker_solana(hash_hex)
            .await
            .filter(|s| is_valid_sol_addr(s))
        {
            target_beneficiary = sol;
        } else if let Some(sol) = ctx
            .orderbook
            .get_maker_solana(hash_hex)
            .await
            .filter(|s| is_valid_sol_addr(s))
        {
            target_beneficiary = sol;
        } else if let Some(o) = ctx.orderbook.get_order_by_hash(hash_hex).await {
            target_beneficiary = o
                .taker_solana_address
                .filter(|s| is_valid_sol_addr(s))
                .or_else(|| o.maker_solana_address.filter(|s| is_valid_sol_addr(s)))
                .unwrap_or_default();
        }
    }

    if is_valid_sol_addr(&target_beneficiary) {
        Some(target_beneficiary)
    } else {
        None
    }
}
