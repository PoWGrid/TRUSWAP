use std::sync::Arc;
use tokio::sync::Mutex;
use crate::wallet::keystore::EncryptedVault;

pub mod claim;
pub mod lock;
pub mod refund;
pub mod validator;

pub use claim::TruClaim;
pub use lock::TruLock;
pub use refund::TruRefund;
pub use validator::TruValidator;

pub(crate) async fn collect_ordered_tru_keys(
    vault: &Arc<Mutex<EncryptedVault>>,
    clean_hash_hex: &str,
) -> Vec<(u32, zeroize::Zeroizing<[u8; 32]>, String, [u8; 33])> {
    let mut vault_lock = vault.lock().await;
    let recs = vault_lock.load_records().unwrap_or_default();
    let target_acc_idx = recs
        .iter()
        .find(|r| hex::encode(r.hash160).eq_ignore_ascii_case(clean_hash_hex))
        .map(|r| r.account_index)
        .unwrap_or_else(|| vault_lock.get_active_account_index());

    let mut keys = Vec::new();
    if let Ok((mut pk, addr, pubk)) = vault_lock.get_account_tru_key(target_acc_idx) {
        let zpk = zeroize::Zeroizing::new(pk);
        zeroize::Zeroize::zeroize(&mut pk);
        keys.push((target_acc_idx, zpk, addr, pubk));
    }
    if let Ok(accounts) = vault_lock.get_accounts() {
        for a in accounts {
            if a.index != target_acc_idx {
                if let Ok((mut pk, addr, pubk)) = vault_lock.get_account_tru_key(a.index) {
                    let zpk = zeroize::Zeroizing::new(pk);
                    zeroize::Zeroize::zeroize(&mut pk);
                    keys.push((a.index, zpk, addr, pubk));
                }
            }
        }
    }
    if keys.is_empty() {
        if let (Ok(pk), Ok(mut privk)) = (vault_lock.get_pub_key(), vault_lock.get_priv_key()) {
            let addr = vault_lock.get_address().unwrap_or_default();
            let zpk = zeroize::Zeroizing::new(privk);
            zeroize::Zeroize::zeroize(&mut privk);
            keys.push((0, zpk, addr, pk));
        }
    }
    keys
}

