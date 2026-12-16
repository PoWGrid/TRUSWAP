use std::fs::File;
use std::io::Read;
use std::path::Path;
use tracing::info;

use super::types::HardwareKeystore;

impl HardwareKeystore {
    /// Derives master key from user password using Argon2id with 64MB memory cost.
    pub(crate) fn derive_from_password(pass: &str, key_path: &Path) -> Result<[u8; 32], String> {
        let salt_path = key_path.with_extension("salt");
        let salt = if salt_path.exists() {
            let mut s = [0u8; 16];
            let mut f = File::open(&salt_path).map_err(|e| e.to_string())?;
            f.read_exact(&mut s).map_err(|e| e.to_string())?;
            s
        } else {
            let mut s = [0u8; 16];
            rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut s);
            Self::write_atomic_0600(&salt_path, &s)?;
            s
        };

        let mut key = zeroize::Zeroizing::new([0u8; 32]);
        let argon2 = argon2::Argon2::new(
            argon2::Algorithm::Argon2id,
            argon2::Version::V0x13,
            argon2::Params::new(65536, 3, 4, Some(32)).map_err(|e| e.to_string())?,
        );
        argon2
            .hash_password_into(pass.as_bytes(), &salt, &mut *key)
            .map_err(|e| format!("Argon2id derivation failed: {}", e))?;
        info!("[VAULT] Master key derived via Argon2id from TRUSWAP_VAULT_PASSWORD");
        Ok(*key)
    }

    /// Gathers immutable hardware identity markers from the physical device.
    /// On Linux: /etc/machine-id, DMI product_name, sys_vendor, board_name, bios_vendor, cpuinfo.
    /// On Windows: MachineGuid, ProcessorIdentifier.
    #[allow(dead_code)]
    pub(crate) fn get_machine_hardware_fingerprint() -> Vec<u8> {
        #[allow(unused_mut)]
        let mut fp = Vec::new();

        #[cfg(all(target_os = "linux", not(target_os = "android")))]
        {
            if let Ok(id) = std::fs::read_to_string("/etc/machine-id")
                .or_else(|_| std::fs::read_to_string("/var/lib/dbus/machine-id"))
            {
                fp.extend_from_slice(b"machine_id:");
                fp.extend_from_slice(id.trim().as_bytes());
                fp.push(b'\n');
            }

            let dmi_files = [
                ("/sys/class/dmi/id/product_name", "product_name"),
                ("/sys/class/dmi/id/sys_vendor", "sys_vendor"),
                ("/sys/class/dmi/id/board_name", "board_name"),
                ("/sys/class/dmi/id/bios_vendor", "bios_vendor"),
            ];
            for (path, tag) in &dmi_files {
                if let Ok(content) = std::fs::read_to_string(path) {
                    let trimmed = content.trim();
                    if !trimmed.is_empty() {
                        fp.extend_from_slice(tag.as_bytes());
                        fp.push(b':');
                        fp.extend_from_slice(trimmed.as_bytes());
                        fp.push(b'\n');
                    }
                }
            }

            if let Ok(cpuinfo) = std::fs::read_to_string("/proc/cpuinfo") {
                for line in cpuinfo.lines() {
                    if line.starts_with("model name")
                        || line.starts_with("Hardware")
                        || line.starts_with("CPU architecture")
                    {
                        fp.extend_from_slice(line.trim().as_bytes());
                        fp.push(b'\n');
                        break;
                    }
                }
            }
        }

        #[cfg(target_os = "windows")]
        {
            if let Ok(output) = std::process::Command::new("reg")
                .args(["query", r"HKLM\SOFTWARE\Microsoft\Cryptography", "/v", "MachineGuid"])
                .output()
            {
                if output.status.success() {
                    let text = String::from_utf8_lossy(&output.stdout);
                    for line in text.lines() {
                        if line.contains("MachineGuid") {
                            if let Some(val) = line.split_whitespace().last() {
                                fp.extend_from_slice(b"machine_guid:");
                                fp.extend_from_slice(val.as_bytes());
                                fp.push(b'\n');
                                break;
                            }
                        }
                    }
                }
            }
            if let Ok(proc_id) = std::env::var("PROCESSOR_IDENTIFIER") {
                fp.extend_from_slice(b"processor_identifier:");
                fp.extend_from_slice(proc_id.as_bytes());
                fp.push(b'\n');
            }
            if let Ok(arch) = std::env::var("PROCESSOR_ARCHITECTURE") {
                fp.extend_from_slice(b"processor_arch:");
                fp.extend_from_slice(arch.as_bytes());
                fp.push(b'\n');
            }
            if let Ok(rev) = std::env::var("PROCESSOR_REVISION") {
                fp.extend_from_slice(b"processor_rev:");
                fp.extend_from_slice(rev.as_bytes());
                fp.push(b'\n');
            }
        }

        fp
    }

    /// Derives an AES-256-GCM encryption key from the machine hardware fingerprint and salt.
    #[allow(dead_code)]
    pub(crate) fn derive_hardware_key(salt: &[u8; 16]) -> Result<[u8; 32], String> {
        let fp = zeroize::Zeroizing::new(Self::get_machine_hardware_fingerprint());
        if fp.is_empty() {
            return Err("Failed to identify physical hardware markers: hardware sealing unavailable on this platform".to_string());
        }
        let mut key = [0u8; 32];
        let argon2 = argon2::Argon2::new(
            argon2::Algorithm::Argon2id,
            argon2::Version::V0x13,
            argon2::Params::new(65536, 3, 4, Some(32)).map_err(|e| e.to_string())?,
        );
        argon2
            .hash_password_into(&fp, salt, &mut key)
            .map_err(|e| format!("Hardware Argon2id derivation failed: {}", e))?;
        Ok(key)
    }
}

