use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::{Mutex, RwLock};
use crate::chains::evm::EvmSigner;
use crate::chains::solana::SolanaWatcher;
use crate::swap::orderbook::Orderbook;
use crate::tru_p2p::scanner::BlockScanner;
use crate::tui::TuiManager;
use crate::wallet::keystore::EncryptedVault;
use crate::wallet::vault::TruLiteClient;

pub type AccountEvmSignerCache = Arc<RwLock<HashMap<(u32, String), Arc<EvmSigner>>>>;

#[derive(Clone)]
pub struct SwapContext {
    pub vault: Arc<Mutex<EncryptedVault>>,
    pub orderbook: Arc<Orderbook>,
    pub block_scanner: Arc<RwLock<Option<Arc<BlockScanner>>>>,
    pub evm_signer: Arc<RwLock<Option<Arc<EvmSigner>>>>,
    /// Per-account cached signers keyed by `(account_index, lowercase_address)` so concurrent
    /// background tasks for non-active accounts still share the exact `tx_lock` nonce mutex.
    pub evm_signers_by_account: AccountEvmSignerCache,
    pub solana_watcher: Arc<RwLock<Option<Arc<SolanaWatcher>>>>,
    pub tru_client: Arc<TruLiteClient>,
    pub tui: Arc<TuiManager>,
    pub tru_lock_mutex: Arc<Mutex<()>>,
    pub active_maker_base_guards: Arc<Mutex<std::collections::HashSet<String>>>,
    pub active_maker_solana_guards: Arc<Mutex<std::collections::HashSet<String>>>,
    pub active_buyer_guards: Arc<Mutex<std::collections::HashSet<String>>>,
    pub active_claim_guards: Arc<Mutex<std::collections::HashSet<String>>>,
    pub active_sweep_guards: Arc<Mutex<std::collections::HashSet<String>>>,
    pub active_tru_lock_guards: Arc<Mutex<std::collections::HashSet<String>>>,
    pub processed_preimages: Arc<Mutex<std::collections::HashSet<String>>>,
    pub relay_domain: Arc<RwLock<String>>,
}

impl SwapContext {
    pub fn new(
        vault: Arc<Mutex<EncryptedVault>>,
        tru_client: Arc<TruLiteClient>,
        orderbook: Arc<Orderbook>,
        tui: Arc<TuiManager>,
    ) -> Self {
        Self {
            vault,
            tru_client: tru_client.clone(),
            orderbook,
            block_scanner: Arc::new(RwLock::new(None)),
            evm_signer: Arc::new(RwLock::new(None)),
            evm_signers_by_account: Arc::new(RwLock::new(HashMap::new())),
            solana_watcher: Arc::new(RwLock::new(None)),
            tui,
            tru_lock_mutex: tru_client.utxo_spend_mutex.clone(),
            active_maker_base_guards: Arc::new(Mutex::new(std::collections::HashSet::new())),
            active_maker_solana_guards: Arc::new(Mutex::new(std::collections::HashSet::new())),
            active_buyer_guards: Arc::new(Mutex::new(std::collections::HashSet::new())),
            active_claim_guards: Arc::new(Mutex::new(std::collections::HashSet::new())),
            active_sweep_guards: Arc::new(Mutex::new(std::collections::HashSet::new())),
            active_tru_lock_guards: Arc::new(Mutex::new(std::collections::HashSet::new())),
            processed_preimages: Arc::new(Mutex::new(std::collections::HashSet::new())),
            relay_domain: Arc::new(RwLock::new(crate::relay::crypto::default_relay_domain(false))),
        }
    }

    pub async fn relay_domain(&self) -> String {
        self.relay_domain.read().await.clone()
    }

    pub async fn set_relay_domain(&self, domain: String) {
        let mut lock = self.relay_domain.write().await;
        *lock = domain;
    }

    pub async fn set_evm_signer(&self, signer: Arc<EvmSigner>) {
        let target_addr = signer.address().to_lowercase();
        let chosen = {
            let mut cache = self.evm_signers_by_account.write().await;
            cache.retain(|_, cached| {
                cached.chain_id() == signer.chain_id()
                    && cached.rpc_url() == signer.rpc_url()
                    && cached.htlc_contract().eq_ignore_ascii_case(signer.htlc_contract())
                    && cached.usdc_contract().eq_ignore_ascii_case(signer.usdc_contract())
            });
            // Reuse existing cached EvmSigner for the same address + network so concurrent
            // background tasks and switched-account callers always share one `tx_lock`.
            cache
                .values()
                .find(|c| c.address().eq_ignore_ascii_case(&target_addr))
                .cloned()
                .unwrap_or(signer)
        };
        let mut lock = self.evm_signer.write().await;
        let prev = lock.replace(chosen);
        drop(lock);
        if let Some(old) = prev {
            let old_addr = old.address().to_lowercase();
            if old_addr != target_addr {
                let mut cache = self.evm_signers_by_account.write().await;
                if !cache.values().any(|c| c.address().eq_ignore_ascii_case(&old_addr)) {
                    cache.insert((u32::MAX, old_addr), old);
                }
            }
        }
    }

    /// Clears cached per-account EVM signers (e.g. after key regeneration or deletion).
    pub async fn invalidate_evm_signer_cache(&self) {
        self.evm_signers_by_account.write().await.clear();
    }

    /// Returns an EVM signer customized for the requested account index.
    /// Reuses either the active signer or the per-account cached signer so concurrent operations
    /// on the same account always serialize via one shared `tx_lock` and pending nonce cache.
    pub async fn get_evm_signer_for_account(&self, account_index: u32) -> Result<Arc<EvmSigner>, String> {
        let (base_priv_key, addr_lower, active_signer_opt): (zeroize::Zeroizing<[u8; 32]>, String, _) = {
            use zeroize::Zeroize;
            let active_signer = self.evm_signer.read().await.clone();
            let mut v = self.vault.lock().await;
            let (mut bpk, base_addr) = v.get_account_base_key(account_index)?;
            let addr_lower = base_addr.to_lowercase();
            if let Some(ref s) = active_signer {
                if s.address().eq_ignore_ascii_case(&base_addr) {
                    bpk.zeroize();
                    return Ok(s.clone());
                }
            }
            let wrapped = zeroize::Zeroizing::new(bpk);
            bpk.zeroize();
            (wrapped, addr_lower, active_signer)
        };

        let Some(ref active) = active_signer_opt else {
            return Err("Base EVM signer is not configured".to_string());
        };

        let key = (account_index, addr_lower.clone());
        {
            let cache = self.evm_signers_by_account.read().await;
            if let Some(cached) = cache.get(&key).or_else(|| {
                cache
                    .values()
                    .find(|c| c.address().eq_ignore_ascii_case(&addr_lower))
            }) {
                if cached.chain_id() == active.chain_id()
                    && cached.rpc_url() == active.rpc_url()
                    && cached.htlc_contract().eq_ignore_ascii_case(active.htlc_contract())
                    && cached.usdc_contract().eq_ignore_ascii_case(active.usdc_contract())
                {
                    return Ok(cached.clone());
                }
            }
        }

        let signer = Arc::new(EvmSigner::new(
            *base_priv_key,
            active.chain_id(),
            active.rpc_url().to_string(),
            active.htlc_contract().to_string(),
            active.usdc_contract().to_string(),
        )?);

        let mut cache = self.evm_signers_by_account.write().await;
        if let Some(existing) = cache.get(&key) {
            if existing.chain_id() == active.chain_id()
                && existing.rpc_url() == active.rpc_url()
                && existing.htlc_contract().eq_ignore_ascii_case(active.htlc_contract())
                && existing.usdc_contract().eq_ignore_ascii_case(active.usdc_contract())
            {
                return Ok(existing.clone());
            }
        }
        cache.retain(|(idx, cached_addr), _| *idx != account_index && cached_addr != &addr_lower);
        cache.insert(key, signer.clone());
        Ok(signer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::swap::Orderbook;
    use crate::tru_p2p::TruP2PNode;
    use crate::tui::TuiManager;
    use crate::wallet::keystore::EncryptedVault;
    use crate::wallet::vault::TruLiteClient;

    #[tokio::test]
    async fn test_get_evm_signer_for_account_caches_non_active_signers_and_invalidates_on_regen() {
        let tmp_dir = std::env::temp_dir().join(format!("truswap_ctx_test_{}", rand::random::<u64>()));
        let mut vault_inst = EncryptedVault::open(&tmp_dir).unwrap();
        vault_inst.get_or_create_wallet().unwrap();
        let acc1 = vault_inst.create_account(Some("Secondary".to_string())).unwrap();
        let bpk0 = vault_inst.get_base_priv_key().unwrap();
        let vault = Arc::new(Mutex::new(vault_inst));
        let p2p = Arc::new(TruP2PNode::new(vec![]));
        let tru_client = Arc::new(TruLiteClient::new(p2p, vault.clone()));
        let ctx = SwapContext::new(
            vault.clone(),
            tru_client,
            Arc::new(Orderbook::new()),
            Arc::new(TuiManager::new(String::new(), String::new(), String::new(), "test".into())),
        );

        let signer0 = Arc::new(
            EvmSigner::new(
                bpk0,
                84532,
                "https://sepolia.base.org".to_string(),
                "0xdEfC528f26aD607ed65CcF24149CA72FA074b6a4".to_string(),
                "0x036CbD53842c5426634e7929541eC2318f3dCF7e".to_string(),
            )
            .unwrap(),
        );
        ctx.set_evm_signer(signer0.clone()).await;

        let s0 = ctx.get_evm_signer_for_account(0).await.unwrap();
        assert!(Arc::ptr_eq(&signer0, &s0));

        let s1_a = ctx.get_evm_signer_for_account(acc1.index).await.unwrap();
        let s1_b = ctx.get_evm_signer_for_account(acc1.index).await.unwrap();
        assert!(
            Arc::ptr_eq(&s1_a, &s1_b),
            "Concurrent calls for non-active account must share the same EvmSigner & tx_lock"
        );
        assert!(!Arc::ptr_eq(&signer0, &s1_a));

        // Switch active account to 1 and regenerate its Base key; signer address changes so cache refreshes.
        let new_addr = {
            let mut v = ctx.vault.lock().await;
            v.switch_account(acc1.index).unwrap();
            v.regenerate_base_wallet().unwrap()
        };
        ctx.invalidate_evm_signer_cache().await;
        let s1_regen = ctx.get_evm_signer_for_account(acc1.index).await.unwrap();
        assert!(s1_regen.address().eq_ignore_ascii_case(&new_addr));
        assert!(!Arc::ptr_eq(&s1_a, &s1_regen));

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}

