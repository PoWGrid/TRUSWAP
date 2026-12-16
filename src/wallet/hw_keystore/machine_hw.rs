use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;

use super::types::{HardwareKeystore, HWSEAL_MAGIC};

const MAX_HWSEAL_BYTES: u64 = 4096;

#[allow(dead_code)]
impl HardwareKeystore {
    pub(crate) fn write_atomic_0600(out_path: &Path, data: &[u8]) -> Result<(), String> {
        let parent = out_path.parent().unwrap_or_else(|| Path::new("."));
        let fname = out_path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| "Invalid output filename for sealed file".to_string())?;
        let suffix: u64 = rand::Rng::gen(&mut rand::thread_rng());
        let tmp_path = parent.join(format!(".{}.tmp.{}.{:016x}", fname, std::process::id(), suffix));

        let write_res: Result<(), String> = (|| {
            let mut opts = OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let mut f = opts
                .open(&tmp_path)
                .map_err(|e| format!("Failed to create temp key file: {}", e))?;
            f.write_all(data)
                .map_err(|e| format!("Failed to write sealed key file: {}", e))?;
            f.sync_all()
                .map_err(|e| format!("Failed to sync sealed key file: {}", e))?;
            Ok(())
        })();

        if let Err(e) = write_res {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(e);
        }
        if let Err(e) = std::fs::rename(&tmp_path, out_path) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(format!("Failed to atomically replace key file: {}", e));
        }
        Ok(())
    }

    /// Cryptographically seals the 32-byte key to this specific physical machine using AES-256-GCM + Argon2id.
    pub(crate) fn seal_machine_hw(out_path: &Path, key: &[u8; 32]) -> Result<(), String> {
        let mut salt = [0u8; 16];
        rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut salt);

        let hw_key = zeroize::Zeroizing::new(Self::derive_hardware_key(&salt)?);
        let cipher = Aes256Gcm::new_from_slice(&*hw_key)
            .map_err(|e| format!("Failed to init AES-GCM cipher: {}", e))?;

        let mut nonce_bytes = [0u8; 12];
        rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut nonce_bytes);
        let nonce = Nonce::from_slice(&nonce_bytes);

        let ciphertext = cipher
            .encrypt(nonce, key.as_ref())
            .map_err(|e| format!("Hardware encryption failed: {}", e))?;

        let mut out = Vec::with_capacity(16 + 16 + 12 + ciphertext.len());
        out.extend_from_slice(HWSEAL_MAGIC);
        out.extend_from_slice(&salt);
        out.extend_from_slice(&nonce_bytes);
        out.extend_from_slice(&ciphertext);

        Self::write_atomic_0600(out_path, &out)
    }

    /// Unseals the 32-byte master key from this physical machine.
    /// Fails with an authentication error if transferred to a different machine.
    pub(crate) fn unseal_machine_hw(in_path: &Path) -> Result<[u8; 32], String> {
        let f = File::open(in_path)
            .map_err(|e| format!("Failed to open sealed hardware key file: {}", e))?;
        let mut data = Vec::new();
        f.take(MAX_HWSEAL_BYTES + 1)
            .read_to_end(&mut data)
            .map_err(|e| format!("Failed to read sealed hardware key file: {}", e))?;

        if data.len() > MAX_HWSEAL_BYTES as usize {
            return Err("Hardware sealed key file exceeds maximum allowed size".to_string());
        }
        if data.len() < 16 + 16 + 12 + 16 || &data[..16] != HWSEAL_MAGIC {
            return Err("Invalid hardware sealed key file format".to_string());
        }

        let mut salt = [0u8; 16];
        salt.copy_from_slice(&data[16..32]);

        let mut nonce_bytes = [0u8; 12];
        nonce_bytes.copy_from_slice(&data[32..44]);
        let nonce = Nonce::from_slice(&nonce_bytes);

        let ciphertext = &data[44..];

        let hw_key = zeroize::Zeroizing::new(Self::derive_hardware_key(&salt)?);
        let cipher = Aes256Gcm::new_from_slice(&*hw_key)
            .map_err(|e| format!("Failed to init AES-GCM cipher: {}", e))?;

        let decrypted = zeroize::Zeroizing::new(
            cipher
                .decrypt(nonce, ciphertext)
                .map_err(|_| "Hardware integrity check failed: file does not match this device hardware or was tampered with".to_string())?,
        );

        if decrypted.len() != 32 {
            return Err("Decrypted key length mismatch".to_string());
        }

        let mut key = [0u8; 32];
        key.copy_from_slice(&decrypted);
        Ok(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_atomic_write_permissions_and_unseal_bounds() {
        let dir = std::env::temp_dir().join(format!("truswap_hw_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("test.hwseal");

        HardwareKeystore::write_atomic_0600(&target, b"first").unwrap();
        HardwareKeystore::write_atomic_0600(&target, b"second").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"second");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&target).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let tmp_leftovers = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp."))
            .count();
        assert_eq!(tmp_leftovers, 0);

        let err_hdr = HardwareKeystore::unseal_machine_hw(&target).unwrap_err();
        assert!(err_hdr.contains("Invalid hardware sealed key"));

        let oversized = vec![0u8; (MAX_HWSEAL_BYTES as usize) + 64];
        std::fs::write(&target, oversized).unwrap();
        let err_big = HardwareKeystore::unseal_machine_hw(&target).unwrap_err();
        assert!(err_big.contains("maximum allowed size"));

        if !HardwareKeystore::get_machine_hardware_fingerprint().is_empty() {
            let secret = [0x42u8; 32];
            HardwareKeystore::seal_machine_hw(&target, &secret).unwrap();
            assert_eq!(HardwareKeystore::unseal_machine_hw(&target).unwrap(), secret);
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}

