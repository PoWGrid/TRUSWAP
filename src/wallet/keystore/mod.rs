//! Encrypted and compressed binary storage for TRU wallet keys and atomic swap preimages.
//! Prevents theft, inspection, or unauthorized plain-text reads of secret keys.
//! All sensitive wallet secrets and swap states are kept in a single compressed, encrypted .dat file.

pub mod accounts;
pub mod backup;
pub mod crypto;
pub mod keys;
pub mod storage;
pub mod types;
#[cfg(test)]
mod tests;

pub use types::{
    is_legacy_vault_header, AccountSummary, SwapRecord, VaultAccountData, VaultWalletData,
    WalletExport, MAGIC_HEADER_V7, NONCE_SIZE, PAYLOAD_VERSION_V9, SALT_SIZE,
};

use aes_gcm::{
    aead::{Aead, KeyInit, Payload},
    Aes256Gcm, Nonce,
};
use std::fs;
use std::path::{Path, PathBuf};
use tracing::info;

pub struct EncryptedVault {
    pub(crate) file_path: PathBuf,
    pub(crate) master_key: Box<[u8; 32]>,
    pub(crate) wallet: Option<VaultWalletData>,
    pub(crate) records: Vec<SwapRecord>,
    pub(crate) counterparty_pubkeys: std::collections::HashMap<[u8; 20], String>,
    pub hw_status: super::hw_keystore::HwKeyStatus,
}

impl Drop for EncryptedVault {
    fn drop(&mut self) {
        crate::core::security::secure_zero(self.master_key.as_mut());
        // SAFETY: self.master_key is an active heap allocation of 32 bytes.
        unsafe { crate::core::security::unlock_memory(self.master_key.as_ptr(), 32) };
    }
}

impl EncryptedVault {
    /// Opens or creates the encrypted compressed vault.
    pub fn open(data_dir: &Path) -> Result<Self, String> {
        fs::create_dir_all(data_dir).map_err(|e| format!("Failed to create data dir: {}", e))?;

        let key_path = data_dir.join(".vault.key");
        let (key_guard, hw_status) = Self::load_or_create_key(&key_path)?;
        let master_key = Box::new(*key_guard);
        drop(key_guard);
        // Lock the stable heap address so moves of `EncryptedVault` keep the mlock/MADV_DONTDUMP mapping intact.
        // SAFETY: master_key points to a valid 32-byte Box allocation.
        unsafe { crate::core::security::lock_memory(master_key.as_ptr(), 32) };

        let file_path = data_dir.join("vault.dat");
        let mut vault = Self {
            file_path,
            master_key,
            wallet: None,
            records: Vec::new(),
            counterparty_pubkeys: std::collections::HashMap::new(),
            hw_status,
        };

        // Reset pre-v1.3.0 containers (`TRUSWAP\x01`..`TRUSWAP\x06`) for clean v1.3.0 init;
        // fail closed on unrecognized bytes or decryption/AEAD tampering errors.
        if vault.file_path.exists() {
            let raw = fs::read(&vault.file_path).map_err(|e| {
                format!(
                    "Existing encrypted vault {} could not be unlocked (Failed to read vault file: {}). Refusing destructive backup/reset — check TRUSWAP_VAULT_PASSWORD or hardware keystore.",
                    vault.file_path.display(),
                    e
                )
            })?;
            if is_legacy_vault_header(&raw) {
                let ts = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs();
                let bak_name = format!("vault.dat.pre-v1.3.0.{}.bak", ts);
                let bak_path = vault
                    .file_path
                    .parent()
                    .map(|p| p.join(&bak_name))
                    .unwrap_or_else(|| PathBuf::from(&bak_name));
                info!(
                    "[VAULT] Incompatible pre-v1.3.0 vault container (v{}) detected at {}; preserving backup at {} and initializing fresh v1.3.0 vault",
                    raw[7],
                    vault.file_path.display(),
                    bak_path.display()
                );
                fs::rename(&vault.file_path, &bak_path)
                    .map_err(|e| format!("Failed to preserve legacy vault backup {}: {}", bak_path.display(), e))?;
                return Ok(vault);
            }
            if let Err(e) = vault.load_from_raw(&raw) {
                return Err(format!(
                    "Existing encrypted vault {} could not be unlocked ({}). Refusing destructive backup/reset — check TRUSWAP_VAULT_PASSWORD or hardware keystore.",
                    vault.file_path.display(),
                    e
                ));
            }
        }

        Ok(vault)
    }

    fn load_or_create_key(key_path: &Path) -> Result<(zeroize::Zeroizing<[u8; 32]>, super::hw_keystore::HwKeyStatus), String> {
        let (key, status) = super::hw_keystore::HardwareKeystore::load_or_seal_key(key_path)?;
        info!("[VAULT] Master key loaded successfully (security tier: {:?})", status);
        Ok((key, status))
    }

    /// Decrypts, decompresses, and deserializes a strict v1.3.0 `TRUSWAP\x07` vault buffer.
    fn load_from_raw(&mut self, raw: &[u8]) -> Result<(), String> {
        if raw.len() < 8 {
            return Err("Corrupted vault file: header too short".to_string());
        }

        if &raw[..8] != MAGIC_HEADER_V7 {
            return Err("Unsupported or corrupted vault header".to_string());
        }

        if raw.len() < 8 + SALT_SIZE + NONCE_SIZE + 16 {
            return Err("Corrupted vault file: payload too short for AEAD".to_string());
        }
        let mut _salt = [0u8; SALT_SIZE];
        _salt.copy_from_slice(&raw[8..24]);
        let mut nonce_bytes = [0u8; NONCE_SIZE];
        nonce_bytes.copy_from_slice(&raw[24..36]);
        let ciphertext = &raw[36..];

        let cipher = Aes256Gcm::new_from_slice(self.master_key.as_ref())
            .map_err(|e| format!("AES-256-GCM init failed: {}", e))?;
        let nonce = Nonce::from_slice(&nonce_bytes);
        let payload = Payload {
            msg: ciphertext,
            aad: &raw[..24],
        };
        let decrypted_bytes = cipher
            .decrypt(nonce, payload)
            .map_err(|_| "Vault integrity failure: AES-256-GCM authentication failed (tampered data or wrong key)".to_string())?;
        let decrypted = zeroize::Zeroizing::new(decrypted_bytes);

        let decompressed = zeroize::Zeroizing::new(crypto::decompress_payload(&decrypted)?);
        let (wallet, records, counterparty_pubkeys) = storage::deserialize_payload(&decompressed)?;
        self.wallet = wallet;
        self.records = records;
        self.counterparty_pubkeys = counterparty_pubkeys;
        Ok(())
    }

    /// Serializes, compresses, encrypts with AES-256-GCM (AEAD), and writes to disk atomically with 0o600 permissions.
    pub fn save(&self) -> Result<(), String> {
        let plaintext = zeroize::Zeroizing::new(storage::serialize_payload(
            self.wallet.as_ref(),
            &self.records,
            &self.counterparty_pubkeys,
        ));
        let compressed = zeroize::Zeroizing::new(crypto::compress_payload(&plaintext)?);

        let salt: [u8; SALT_SIZE] = rand::random();
        let nonce_bytes: [u8; NONCE_SIZE] = rand::random();

        let cipher = Aes256Gcm::new_from_slice(self.master_key.as_ref())
            .map_err(|e| format!("AES-256-GCM init failed: {}", e))?;
        let nonce = Nonce::from_slice(&nonce_bytes);

        let mut aad = [0u8; 24];
        aad[..8].copy_from_slice(MAGIC_HEADER_V7);
        aad[8..24].copy_from_slice(&salt);
        let payload = Payload {
            msg: compressed.as_ref(),
            aad: &aad,
        };
        let ciphertext = cipher
            .encrypt(nonce, payload)
            .map_err(|e| format!("AES-256-GCM encryption failed: {}", e))?;

        let mut output = Vec::with_capacity(8 + SALT_SIZE + NONCE_SIZE + ciphertext.len());
        output.extend_from_slice(MAGIC_HEADER_V7);
        output.extend_from_slice(&salt);
        output.extend_from_slice(&nonce_bytes);
        output.extend_from_slice(&ciphertext);

        crate::wallet::hw_keystore::HardwareKeystore::write_atomic_0600(&self.file_path, &output)?;

        Ok(())
    }
}

#[cfg(test)]
mod v77_corrupt_vault_tests {
    use super::EncryptedVault;
    use std::fs;

    #[test]
    fn test_corrupt_vault_fails_closed_without_backup_overwrite() {
        let temp_dir = std::env::temp_dir().join(format!("truswap_corrupt_{}", rand::random::<u32>()));
        fs::create_dir_all(&temp_dir).unwrap();
        let vault_path = temp_dir.join("vault.dat");
        let garbage = b"CORRUPT_VAULT_BYTES_DO_NOT_WIPE";
        fs::write(&vault_path, garbage).unwrap();

        let err = EncryptedVault::open(&temp_dir).err().expect("corrupt vault must fail closed");
        assert!(
            err.contains("Refusing destructive backup/reset"),
            "expected non-destructive fail-closed error, got: {}",
            err
        );
        assert_eq!(fs::read(&vault_path).unwrap(), garbage);
        let has_bak = fs::read_dir(&temp_dir)
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().contains(".bak_"));
        assert!(!has_bak, "corrupt vault must not be silently renamed or reset");
        let _ = fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_legacy_pre_v130_vault_resets_for_fresh_account_and_v7_aad_tamper_fails() {
        use super::{is_legacy_vault_header, MAGIC_HEADER_V7, NONCE_SIZE, SALT_SIZE};

        let temp_dir = std::env::temp_dir().join(format!("truswap_legacy_reset_{}", rand::random::<u32>()));
        fs::create_dir_all(&temp_dir).unwrap();
        let vault_path = temp_dir.join("vault.dat");

        for legacy_ver in [5u8, 6u8] {
            let mut legacy = Vec::from(*b"TRUSWAP\x00");
            legacy[7] = legacy_ver;
            legacy.extend_from_slice(&[0xaa; SALT_SIZE + NONCE_SIZE + 32]);
            assert!(is_legacy_vault_header(&legacy));
            fs::write(&vault_path, &legacy).unwrap();

            let mut reopened = EncryptedVault::open(&temp_dir).expect("pre-v1.3.0 vault must reset cleanly");
            assert!(!vault_path.exists(), "legacy vault.dat (v{}) must be moved aside on open", legacy_ver);
            let has_legacy_bak = fs::read_dir(&temp_dir)
                .unwrap()
                .flatten()
                .any(|e| e.file_name().to_string_lossy().starts_with("vault.dat.pre-v1.3.0."));
            assert!(has_legacy_bak, "legacy pre-v1.3.0 vault must be preserved as .bak instead of deleted");
            let kp = reopened.get_or_create_wallet().expect("fresh v1.3.0 Account 1 created");
            assert!(kp.address.starts_with('T'));
            let new_raw = fs::read(&vault_path).expect("new v7 vault persisted");
            assert_eq!(&new_raw[..8], MAGIC_HEADER_V7);
        }

        // Tampering with the AAD salt header on a v1.3.0 TRUSWAP\x07 vault must fail closed.
        let mut tampered = fs::read(&vault_path).expect("read v7 vault");
        tampered[8] ^= 0xff;
        fs::write(&vault_path, &tampered).expect("write tampered v7 vault");
        assert!(
            EncryptedVault::open(&temp_dir).is_err(),
            "AAD-tampered TRUSWAP v7 vault must fail closed"
        );

        let _ = fs::remove_dir_all(&temp_dir);
    }
}

