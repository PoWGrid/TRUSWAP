//! Hardware-backed and host-bound cryptographic key sealing for TRUSWAP vaults.
//! Supports Linux TPM 2.0, AndroidKeyStore, and Machine Hardware Sealing
//! (host fingerprint bound via Argon2id + AES-256-GCM for `.hwseal` / `.dpapi`).

pub mod fingerprint;
pub mod machine_hw;
pub mod tpm2;
pub mod types;

pub use types::{HardwareKeystore, HwKeyStatus, LinuxTpm2Status, ANDROID_KEYSTORE_MAGIC, HWSEAL_MAGIC};

use std::path::Path;
#[allow(unused_imports)]
use tracing::{info, warn};

impl HardwareKeystore {
    /// Loads an existing master key or creates and seals a new one using available hardware security.
    pub fn load_or_seal_key(key_path: &Path) -> Result<(zeroize::Zeroizing<[u8; 32]>, HwKeyStatus), String> {
        // 1. Password override takes precedence if set to a non-empty value
        if let Ok(mut pass) = std::env::var("TRUSWAP_VAULT_PASSWORD") {
            let is_non_empty = !pass.trim().is_empty();
            if is_non_empty {
                let key_res = Self::derive_from_password(&pass, key_path);
                zeroize::Zeroize::zeroize(&mut pass);
                let key = zeroize::Zeroizing::new(key_res?);
                return Ok((key, HwKeyStatus::PasswordArgon2id));
            }
            zeroize::Zeroize::zeroize(&mut pass);
        }

        // 2. Android Hardware KeyStore (AES-256-GCM sealing via AndroidKeyStore)
        #[cfg(target_os = "android")]
        {
            let keystore_path = key_path.with_extension("keystore");
            if keystore_path.exists() {
                let data = std::fs::read(&keystore_path)
                    .map_err(|e| format!("Failed to read AndroidKeyStore key file: {}", e))?;
                if data.len() < 16 + 12 + 16 || &data[..16] != ANDROID_KEYSTORE_MAGIC {
                    return Err("Invalid AndroidKeyStore sealed key format or header mismatch".to_string());
                }
                let key = zeroize::Zeroizing::new(crate::android::unseal_key(&data[16..])?);
                info!("[VAULT-HW] Successfully unsealed master key from Android KeyStore");
                return Ok((key, HwKeyStatus::AndroidKeyStoreSealed));
            }

            // Remove obsolete pseudo-seal file if present
            let hwseal_path = key_path.with_extension("hwseal");
            if hwseal_path.exists() {
                let _ = std::fs::remove_file(&hwseal_path);
            }

            // Generate fresh random 32-byte key and seal into Android KeyStore
            let mut key = zeroize::Zeroizing::new([0u8; 32]);
            rand::RngCore::fill_bytes(&mut rand::thread_rng(), key.as_mut());

            let sealed = crate::android::seal_key(&key)?;
            let mut out = Vec::with_capacity(16 + sealed.len());
            out.extend_from_slice(ANDROID_KEYSTORE_MAGIC);
            out.extend_from_slice(&sealed);

            Self::write_atomic_0600(&keystore_path, &out)?;

            info!("[VAULT-HW] Master key sealed and hardware-bound via Android KeyStore ({:?})", keystore_path);
            Ok((key, HwKeyStatus::AndroidKeyStoreSealed))
        }

        #[cfg(not(target_os = "android"))]
        {
            // 3. Check if a TPM2 sealed key exists
            let tpm2_path = key_path.with_extension("tpm2");
            if tpm2_path.exists() {
                match Self::unseal_linux_tpm2(&tpm2_path) {
                    Ok(key) => {
                        info!("[VAULT-HW] Successfully unsealed master key from Hardware TPM 2.0");
                        return Ok((zeroize::Zeroizing::new(key), HwKeyStatus::Tpm2HardwareSealed));
                    }
                    Err(e) => {
                        return Err(format!(
                            "Existing TPM 2.0 sealed key ({}) could not be unsealed: {}. Check /dev/tpmrm0 access (group 'tss' required) or launch via 'sg tss'. Refusing silent key re-generation.",
                            tpm2_path.display(), e
                        ));
                    }
                }
            }

            let strict_hardware = std::env::var("TRUSWAP_STRICT_HARDWARE")
                .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
                .unwrap_or(false);

            // 4. Check if Windows DPAPI sealed key exists
            let dpapi_path = key_path.with_extension("dpapi");
            if dpapi_path.exists() {
                #[cfg(target_os = "windows")]
                {
                    match Self::unseal_windows_dpapi(&dpapi_path, strict_hardware) {
                        Ok((key, is_dpapi)) => {
                            if is_dpapi {
                                info!("[VAULT-HW] Successfully unsealed master key from Windows DPAPI");
                                return Ok((zeroize::Zeroizing::new(key), HwKeyStatus::WindowsDpapiSealed));
                            }
                            info!("[VAULT-HW] Successfully unsealed legacy .dpapi key via Host Hardware Fingerprint");
                            return Ok((zeroize::Zeroizing::new(key), HwKeyStatus::MachineHardwareSealed));
                        }
                        Err(e) => {
                            return Err(format!(
                                "Existing Windows DPAPI sealed key ({}) could not be unsealed: {}. Refusing silent key re-generation.",
                                dpapi_path.display(), e
                            ));
                        }
                    }
                }
                #[cfg(not(target_os = "windows"))]
                {
                    return Err(format!(
                        "Existing Windows DPAPI sealed key ({}) cannot be unsealed on non-Windows host. Refusing silent key re-generation.",
                        dpapi_path.display()
                    ));
                }
            }

            // 5. Check if Machine Hardware Sealed key exists
            let hwseal_path = key_path.with_extension("hwseal");
            if hwseal_path.exists() {
                if strict_hardware {
                    return Err(format!(
                        "Strict hardware security requested, refusing non-TPM/non-DPAPI sealed key ({})",
                        hwseal_path.display()
                    ));
                }
                match Self::unseal_machine_hw(&hwseal_path) {
                    Ok(key) => {
                        info!("[VAULT-HW] Successfully unsealed master key bound to Host Hardware Fingerprint");
                        return Ok((zeroize::Zeroizing::new(key), HwKeyStatus::MachineHardwareSealed));
                    }
                    Err(e) => {
                        warn!("[VAULT-HW] Failed to unseal Machine Hardware key: {}", e);
                        return Err(format!("Hardware authentication failed: {}", e));
                    }
                }
            }

            // 6. Generate fresh random 32-byte key
            let mut key = zeroize::Zeroizing::new([0u8; 32]);
            rand::RngCore::fill_bytes(&mut rand::thread_rng(), key.as_mut());

            // 7. Attempt Hardware Sealing:
            #[cfg(target_os = "linux")]
            {
                let tpm_status = Self::check_linux_tpm2_status();
                if tpm_status == LinuxTpm2Status::Available {
                    match Self::seal_linux_tpm2(&tpm2_path, &key) {
                        Ok(()) => {
                            info!("[VAULT-HW] Master key successfully sealed into Hardware TPM 2.0 ({:?})", tpm2_path);
                            return Ok((key, HwKeyStatus::Tpm2HardwareSealed));
                        }
                        Err(e) => {
                            if strict_hardware {
                                return Err(format!("Strict hardware security requested, but TPM 2.0 sealing failed: {}", e));
                            }
                            warn!("[VAULT-HW] TPM 2.0 sealing failed: {}. Falling back to machine hardware sealing.", e);
                        }
                    }
                } else if tpm_status == LinuxTpm2Status::PermissionDenied {
                    if strict_hardware {
                        return Err("Strict hardware security requested, but /dev/tpmrm0 access was denied (add user to group 'tss')".to_string());
                    }
                    warn!("[VAULT-HW] TPM 2.0 detected on machine, but /dev/tpmrm0 access denied (requires group 'tss'). Falling back to machine hardware sealing.");
                } else if strict_hardware {
                    return Err("Strict hardware security requested, but no hardware TPM 2.0 was detected on this Linux host".to_string());
                }
            }

            #[cfg(target_os = "windows")]
            {
                match Self::seal_windows_dpapi(&dpapi_path, &key) {
                    Ok(()) => {
                        info!("[VAULT-HW] Master key successfully sealed into Windows DPAPI ({:?})", dpapi_path);
                        return Ok((key, HwKeyStatus::WindowsDpapiSealed));
                    }
                    Err(e) => {
                        if strict_hardware {
                            return Err(format!("Strict hardware security requested, but Windows DPAPI sealing failed: {}", e));
                        }
                        warn!("[VAULT-HW] Windows DPAPI sealing failed: {}. Falling back to machine hardware sealing.", e);
                    }
                }
            }

            #[cfg(not(any(target_os = "linux", target_os = "windows")))]
            if strict_hardware {
                return Err("Strict hardware security requested, but no hardware TPM2/DPAPI/KeyStore backend is available on this platform".to_string());
            }

            Self::seal_machine_hw(&hwseal_path, &key)?;
            info!("[VAULT-HW] Master key sealed and bound to Host Hardware Fingerprint ({:?})", hwseal_path);

            Ok((key, HwKeyStatus::MachineHardwareSealed))
        }
    }
}

