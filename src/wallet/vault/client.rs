use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use serde::{Deserialize, Serialize};
use tracing::info;

use crate::tru_p2p::TruP2PNode;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TruSwapOrder {
    pub txid: String,
    pub vout: u32,
    pub amount_tru: f64,
    pub hash160: [u8; 20],
    pub timelock: u32,
    pub claim_pubkey: String,
    pub refund_pubkey: String,
}

/// Pure Rust TRU Lite Client (SPV / LE).
/// Completely eliminates any dependency on local JSON-RPC daemons (trud).
/// All blockchain state, height tracking, and transaction relaying occur
/// directly through the embedded peer-to-peer wire protocol.
pub struct TruLiteClient {
    pub p2p_node: Arc<TruP2PNode>,
    pub vault: Arc<tokio::sync::Mutex<crate::wallet::keystore::EncryptedVault>>,
    pub(crate) local_balance_atoms: AtomicU64,
    pub utxo_spend_mutex: Arc<tokio::sync::Mutex<()>>,
}

pub type TruNodeClient = TruLiteClient;

impl TruLiteClient {
    pub const HTLC_CLAIM_FEE_SURPLUS_ATOMS: u64 = 250;
    pub const HTLC_LOCK_FEE_ATOMS: u64 = 250;
    pub const HTLC_TOTAL_OVERHEAD_ATOMS: u64 = 500;
    pub const DUST_LIMIT_ATOMS: u64 = 546;
    pub const MAX_SELECTABLE_UTXOS: usize = 999;

    pub fn new(
        p2p_node: Arc<TruP2PNode>,
        vault: Arc<tokio::sync::Mutex<crate::wallet::keystore::EncryptedVault>>,
    ) -> Self {
        Self {
            p2p_node,
            vault,
            local_balance_atoms: AtomicU64::new(0),
            utxo_spend_mutex: Arc::new(tokio::sync::Mutex::new(())),
        }
    }

    /// Gets current block height of TRU blockchain from P2P client.
    pub async fn get_block_count(&self) -> u32 {
        let h = self.p2p_node.current_height();
        if h > 0 {
            h as u32
        } else {
            53_000 // Conservative mainnet height floor when P2P height is not yet synced
        }
    }

    /// Broadcasts a raw transaction to the TRU P2P network.
    pub async fn broadcast_raw_tx(&self, txid: &str, raw_hex: &str, pipe_str: Option<&str>) -> Result<(), String> {
        let raw_bytes = hex::decode(crate::core::strip_0x_prefix(raw_hex)).map_err(|e| format!("Invalid hex: {}", e))?;

        let wire_pipe_string = match pipe_str {
            Some(s) => s.to_string(),
            None => {
                match crate::core::RawTransaction::deserialize_binary(&raw_bytes) {
                    Ok(parsed_tx) => parsed_tx.to_pipe_string(txid),
                    Err(_) => {
                        if let Ok(s) = std::str::from_utf8(&raw_bytes) {
                            s.to_string()
                        } else {
                            return Err("Failed to convert transaction to canonical wire pipe format".to_string());
                        }
                    }
                }
            }
        };

        info!(
            "[TRU-P2P] Relaying tx {} to network (payload: {} bytes)",
            txid, wire_pipe_string.len()
        );
        self.p2p_node.broadcast_tx(txid, wire_pipe_string.as_bytes()).await?;
        Ok(())
    }

    /// Loads or creates an isolated mainnet address for TRU from the encrypted compressed vault.
    pub async fn get_or_create_swap_address(&self) -> String {
        let mut vault = self.vault.lock().await;
        vault
            .get_or_create_wallet()
            .map(|kp| kp.address.clone())
            .unwrap_or_default()
    }

    /// Gets balance of TRU in atoms (1 TRU = 100_000_000 atoms).
    pub async fn get_balance_atoms(&self) -> u64 {
        self.local_balance_atoms.load(Ordering::Relaxed)
    }

    /// Sets balance in atoms.
    pub fn set_balance_atoms(&self, atoms: u64) {
        self.local_balance_atoms.store(atoms, Ordering::Relaxed);
    }

    /// Gets public Base EVM checksummed address from local vault.
    pub async fn get_base_address(&self) -> String {
        let mut vault = self.vault.lock().await;
        vault.get_base_address().unwrap_or_default()
    }

    /// Gets raw 32-byte Base EVM private key from local vault.
    pub async fn get_base_priv_key(&self) -> Result<[u8; 32], String> {
        let mut vault = self.vault.lock().await;
        vault.get_base_priv_key()
    }

    /// Sets or imports a specific Base EVM private key into the local vault.
    pub async fn set_base_priv_key(&self, priv_key_hex: &str) -> Result<String, String> {
        let mut vault = self.vault.lock().await;
        vault.set_base_priv_key(priv_key_hex)
    }

    /// Sets or imports a master 12-word or 24-word BIP-39 mnemonic phrase into the local vault.
    pub async fn set_master_mnemonic(&self, phrase: &str) -> Result<(String, String), String> {
        let mut vault = self.vault.lock().await;
        vault.set_master_mnemonic(phrase)
    }

    /// Imports a 12-word or 24-word BIP-39 mnemonic phrase into the local vault.
    pub async fn import_seed_phrase(
        &self,
        phrase: &str,
        derivation_index: Option<u32>,
        name: Option<String>,
    ) -> Result<crate::wallet::keystore::AccountSummary, String> {
        let mut vault = self.vault.lock().await;
        vault.import_seed_phrase(phrase, derivation_index, name)
    }

    /// Returns list of all accounts.
    pub async fn get_accounts(&self) -> Result<Vec<crate::wallet::keystore::AccountSummary>, String> {
        let mut vault = self.vault.lock().await;
        vault.get_accounts()
    }

    /// Creates a new account from the master mnemonic using the next BIP-44 index.
    pub async fn create_account(&self, name: Option<String>) -> Result<crate::wallet::keystore::AccountSummary, String> {
        let mut vault = self.vault.lock().await;
        vault.create_account(name)
    }

    /// Switches the active account.
    pub async fn switch_account(&self, index: u32) -> Result<crate::wallet::keystore::AccountSummary, String> {
        let mut vault = self.vault.lock().await;
        vault.switch_account(index)
    }

    /// Renames an account.
    pub async fn rename_account(&self, index: u32, name: &str) -> Result<crate::wallet::keystore::AccountSummary, String> {
        let mut vault = self.vault.lock().await;
        vault.rename_account(index, name)
    }

    /// Deletes an account.
    pub async fn delete_account(&self, index: u32) -> Result<crate::wallet::keystore::AccountSummary, String> {
        let mut vault = self.vault.lock().await;
        vault.delete_account(index)
    }

    /// Sets or imports a specific 12-word Base BIP-39 mnemonic phrase into the local vault.
    pub async fn set_base_mnemonic(&self, phrase: &str) -> Result<String, String> {
        let mut vault = self.vault.lock().await;
        vault.set_base_mnemonic(phrase)
    }

    /// Regenerates a fresh independent Base EVM wallet in the local vault.
    pub async fn regenerate_base_wallet(&self) -> Result<String, String> {
        let mut vault = self.vault.lock().await;
        vault.regenerate_base_wallet()
    }
}

