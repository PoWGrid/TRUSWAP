use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

pub const MAGIC_HEADER_V7: &[u8; 8] = b"TRUSWAP\x07";
pub const PAYLOAD_VERSION_V9: u8 = 0x09;

/// Returns true if `raw` begins with a pre-v1.3.0 vault header (`TRUSWAP\x01`..`TRUSWAP\x06`).
pub fn is_legacy_vault_header(raw: &[u8]) -> bool {
    raw.len() >= 8 && &raw[..7] == b"TRUSWAP" && (1..=6).contains(&raw[7])
}

pub const SALT_SIZE: usize = 16;
pub const NONCE_SIZE: usize = 12;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct VaultAccountData {
    pub index: u32,
    pub name: String,
    pub priv_key: [u8; 32],
    pub address: String,
    pub base_priv_key: [u8; 32],
    pub base_address: String,
    pub created_at: u64,
    #[serde(default)]
    pub mnemonic: String,
    #[serde(default)]
    pub derivation_index: u32,
}

impl std::fmt::Debug for VaultAccountData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VaultAccountData")
            .field("index", &self.index)
            .field("name", &self.name)
            .field("priv_key", &"[REDACTED]")
            .field("address", &self.address)
            .field("base_priv_key", &"[REDACTED]")
            .field("base_address", &self.base_address)
            .field("created_at", &self.created_at)
            .field("mnemonic", &"[REDACTED]")
            .field("derivation_index", &self.derivation_index)
            .finish()
    }
}

impl Drop for VaultAccountData {
    fn drop(&mut self) {
        self.priv_key.zeroize();
        self.base_priv_key.zeroize();
        self.mnemonic.zeroize();
    }
}

#[derive(Clone, PartialEq)]
pub struct VaultWalletData {
    pub priv_key: [u8; 32],
    pub address: String,
    pub base_priv_key: [u8; 32],
    pub base_address: String,
    pub base_mnemonic: String,
    pub created_at: u64,
    pub active_account_index: u32,
    pub accounts: Vec<VaultAccountData>,
}

impl std::fmt::Debug for VaultWalletData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VaultWalletData")
            .field("priv_key", &"[REDACTED]")
            .field("address", &self.address)
            .field("base_priv_key", &"[REDACTED]")
            .field("base_address", &self.base_address)
            .field("base_mnemonic", &"[REDACTED]")
            .field("created_at", &self.created_at)
            .field("active_account_index", &self.active_account_index)
            .field("accounts", &self.accounts)
            .finish()
    }
}

impl Drop for VaultWalletData {
    fn drop(&mut self) {
        self.priv_key.zeroize();
        self.base_priv_key.zeroize();
        self.base_mnemonic.zeroize();
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AccountSummary {
    pub index: u32,
    pub name: String,
    pub address: String,
    pub base_address: String,
    pub solana_address: String,
    pub is_active: bool,
    #[serde(default)]
    pub derivation_index: u32,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct WalletExport {
    pub address: String,
    pub pub_key_hex: String,
    pub priv_key_hex: String,
    pub priv_key_wif: String,
    pub mnemonic: String,
    pub base_address: String,
    pub base_priv_key_hex: String,
    pub base_mnemonic: String,
    pub solana_address: String,
    pub solana_priv_key_base58: String,
    pub active_account_index: u32,
    pub accounts: Vec<AccountSummary>,
}

impl std::fmt::Debug for WalletExport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WalletExport")
            .field("address", &self.address)
            .field("pub_key_hex", &self.pub_key_hex)
            .field("priv_key_hex", &"[REDACTED]")
            .field("priv_key_wif", &"[REDACTED]")
            .field("mnemonic", &"[REDACTED]")
            .field("base_address", &self.base_address)
            .field("base_priv_key_hex", &"[REDACTED]")
            .field("base_mnemonic", &"[REDACTED]")
            .field("solana_address", &self.solana_address)
            .field("solana_priv_key_base58", &"[REDACTED]")
            .field("active_account_index", &self.active_account_index)
            .field("accounts", &self.accounts)
            .finish()
    }
}

impl WalletExport {
    pub fn zeroize_secrets(&mut self) {
        self.priv_key_hex.zeroize();
        self.priv_key_wif.zeroize();
        self.mnemonic.zeroize();
        self.base_priv_key_hex.zeroize();
        self.base_mnemonic.zeroize();
        self.solana_priv_key_base58.zeroize();
    }
}

impl Drop for WalletExport {
    fn drop(&mut self) {
        self.zeroize_secrets();
    }
}

#[derive(Clone, PartialEq)]
pub struct SwapRecord {
    pub swap_id: [u8; 32],
    pub secret: [u8; 32],
    pub hash160: [u8; 20],
    pub direction: u8, // 1 = Sell TRU -> Get USDC, 2 = Lock USDC -> Buy TRU
    pub step: u8,      // 1 = Secret Gen, 2 = Source Lock, 3 = Target Lock, 4 = Claimed
    pub status: u8,    // 0 = Pending, 1 = Claimed/Settled, 2 = Refunded
    pub tru_atoms: u64,
    pub usdc_atomic: u64,
    pub timelock: u32,
    pub created_at: u64,
    pub beneficiary: String,
    pub account_index: u32,
}

impl std::fmt::Debug for SwapRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SwapRecord")
            .field("swap_id", &hex::encode(self.swap_id))
            .field("secret", &"[REDACTED]")
            .field("hash160", &hex::encode(self.hash160))
            .field("direction", &self.direction)
            .field("step", &self.step)
            .field("status", &self.status)
            .field("tru_atoms", &self.tru_atoms)
            .field("usdc_atomic", &self.usdc_atomic)
            .field("timelock", &self.timelock)
            .field("created_at", &self.created_at)
            .field("beneficiary", &self.beneficiary)
            .field("account_index", &self.account_index)
            .finish()
    }
}

impl Zeroize for SwapRecord {
    fn zeroize(&mut self) {
        self.secret.zeroize();
    }
}

impl Drop for SwapRecord {
    fn drop(&mut self) {
        self.zeroize();
    }
}

impl SwapRecord {
    pub fn is_solana(&self) -> bool {
        let trimmed = self.beneficiary.trim();
        if trimmed.starts_with("chain:solana") {
            return true;
        }
        if trimmed.starts_with("chain:")
            || trimmed.starts_with("0x")
            || trimmed.starts_with("0X")
            || trimmed.is_empty()
        {
            return false;
        }
        crate::core::keys::base58_decode(trimmed)
            .map(|b| b.len() == 32 && !b.iter().all(|&x| x == 0))
            .unwrap_or(false)
    }

    pub fn is_base(&self) -> bool {
        let trimmed = self.beneficiary.trim();
        if trimmed.starts_with("chain:base") {
            return true;
        }
        if trimmed.starts_with("chain:") || trimmed.is_empty() {
            return false;
        }
        let clean = crate::core::strip_0x_prefix(trimmed);
        clean.len() == 40
            && hex::decode(clean)
                .map(|b| b.len() == 20 && !b.iter().all(|&x| x == 0))
                .unwrap_or(false)
    }
}

