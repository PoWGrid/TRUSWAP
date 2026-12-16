#[cfg(all(target_os = "linux", not(target_os = "android")))]
use std::fs::OpenOptions;
#[cfg(all(target_os = "linux", not(target_os = "android")))]
use std::io::Write;
use std::path::Path;
#[cfg(target_os = "windows")]
use zeroize::Zeroize;

use super::types::{HardwareKeystore, LinuxTpm2Status};

#[cfg(target_os = "windows")]
const DPAPI_MAGIC: &[u8; 16] = b"TRUSWAP_DPAPI_V1";
#[cfg(target_os = "windows")]
const DPAPI_ENTROPY: &[u8] = b"TRUSWAP_HWKEY_V1";
#[cfg(target_os = "windows")]
const MAX_DPAPI_BYTES: u64 = 16384;

#[cfg(target_os = "windows")]
mod win_dpapi {
    #[repr(C)]
    pub struct DataBlob {
        pub cb_data: u32,
        pub pb_data: *mut u8,
    }

    pub const CRYPTPROTECT_UI_FORBIDDEN: u32 = 0x1;

    #[link(name = "crypt32")]
    extern "system" {
        pub fn CryptProtectData(
            pDataIn: *const DataBlob,
            szDataDescr: *const u16,
            pOptionalEntropy: *const DataBlob,
            pvReserved: *mut core::ffi::c_void,
            pPromptStruct: *mut core::ffi::c_void,
            dwFlags: u32,
            pDataOut: *mut DataBlob,
        ) -> i32;

        pub fn CryptUnprotectData(
            pDataIn: *const DataBlob,
            ppszDataDescr: *mut *mut u16,
            pOptionalEntropy: *const DataBlob,
            pvReserved: *mut core::ffi::c_void,
            pPromptStruct: *mut core::ffi::c_void,
            dwFlags: u32,
            pDataOut: *mut DataBlob,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        pub fn LocalFree(hMem: *mut core::ffi::c_void) -> *mut core::ffi::c_void;
        pub fn GetLastError() -> u32;
    }
}

impl HardwareKeystore {
    #[cfg(all(target_os = "linux", not(target_os = "android")))]
    fn systemd_creds_bin() -> &'static str {
        const CANONICAL_PATH: &str = "/usr/bin/systemd-creds";
        if Path::new(CANONICAL_PATH).is_file() {
            CANONICAL_PATH
        } else {
            "systemd-creds"
        }
    }

    #[cfg(all(target_os = "linux", not(target_os = "android")))]
    pub fn check_linux_tpm2_status() -> LinuxTpm2Status {
        if let Ok(output) = std::process::Command::new(Self::systemd_creds_bin())
            .arg("has-tpm2")
            .output()
        {
            if output.status.success() {
                let stdout = String::from_utf8_lossy(&output.stdout);
                if stdout.trim().starts_with("yes") {
                    if let Ok(f) = OpenOptions::new().read(true).write(true).open("/dev/tpmrm0") {
                        drop(f);
                        return LinuxTpm2Status::Available;
                    } else {
                        return LinuxTpm2Status::PermissionDenied;
                    }
                }
            }
        }
        LinuxTpm2Status::NotPresent
    }

    #[cfg(any(not(target_os = "linux"), target_os = "android"))]
    pub fn check_linux_tpm2_status() -> LinuxTpm2Status {
        LinuxTpm2Status::NotPresent
    }

    #[allow(dead_code)]
    pub(crate) fn is_linux_tpm2_available() -> bool {
        Self::check_linux_tpm2_status() == LinuxTpm2Status::Available
    }

    #[cfg(all(target_os = "linux", not(target_os = "android")))]
    pub(crate) fn seal_linux_tpm2(out_path: &Path, key: &[u8; 32]) -> Result<(), String> {
        let _out_str = out_path
            .to_str()
            .ok_or_else(|| "TPM2 sealed output path contains invalid UTF-8".to_string())?;
        let fname = out_path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| "Invalid TPM2 sealed output filename".to_string())?;

        // Pipe encrypted credential via stdout and persist with atomic 0600 temp file creation.
        let name_arg = format!("--name={}", fname);
        let mut child = std::process::Command::new(Self::systemd_creds_bin())
            .args(["encrypt", "--with-key=tpm2", &name_arg, "-", "-"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| format!("Failed to spawn systemd-creds: {}", e))?;

        if let Some(mut stdin) = child.stdin.take() {
            if let Err(e) = stdin.write_all(key) {
                let _ = child.wait();
                return Err(format!("Failed to write to stdin: {}", e));
            }
        }

        let output = child
            .wait_with_output()
            .map_err(|e| format!("systemd-creds error: {}", e))?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).to_string());
        }
        if output.stdout.is_empty() || output.stdout.len() > 16384 {
            return Err(format!(
                "Unexpected systemd-creds ciphertext length: {} bytes",
                output.stdout.len()
            ));
        }
        Self::write_atomic_0600(out_path, &output.stdout)
    }

    #[cfg(any(not(target_os = "linux"), target_os = "android"))]
    #[allow(dead_code)]
    pub(crate) fn seal_linux_tpm2(_out_path: &Path, _key: &[u8; 32]) -> Result<(), String> {
        Err("TPM 2.0 via systemd-creds is only supported on Linux".to_string())
    }

    #[cfg(all(target_os = "linux", not(target_os = "android")))]
    pub(crate) fn unseal_linux_tpm2(in_path: &Path) -> Result<[u8; 32], String> {
        let in_str = in_path
            .to_str()
            .ok_or_else(|| "TPM2 sealed input path contains invalid UTF-8".to_string())?;
        let output = std::process::Command::new(Self::systemd_creds_bin())
            .args(["decrypt", "--", in_str, "-"])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .output()
            .map_err(|e| format!("Failed to run systemd-creds decrypt: {}", e))?;

        if !output.status.success() {
            let _ = zeroize::Zeroizing::new(output.stdout);
            return Err(String::from_utf8_lossy(&output.stderr).to_string());
        }

        let stdout_z = zeroize::Zeroizing::new(output.stdout);
        if stdout_z.len() != 32 {
            return Err(format!("Unsealed key length expected 32 bytes, got {}", stdout_z.len()));
        }

        let mut key = [0u8; 32];
        key.copy_from_slice(&stdout_z);
        Ok(key)
    }

    #[cfg(any(not(target_os = "linux"), target_os = "android"))]
    #[allow(dead_code)]
    pub(crate) fn unseal_linux_tpm2(_in_path: &Path) -> Result<[u8; 32], String> {
        Err("TPM 2.0 unseal is only supported on Linux".to_string())
    }

    #[cfg(target_os = "windows")]
    pub(crate) fn seal_windows_dpapi(out_path: &Path, key: &[u8; 32]) -> Result<(), String> {
        let in_blob = win_dpapi::DataBlob {
            cb_data: key.len() as u32,
            pb_data: key.as_ptr() as *mut u8,
        };
        let entropy_blob = win_dpapi::DataBlob {
            cb_data: DPAPI_ENTROPY.len() as u32,
            pb_data: DPAPI_ENTROPY.as_ptr() as *mut u8,
        };
        let mut out_blob = win_dpapi::DataBlob {
            cb_data: 0,
            pb_data: std::ptr::null_mut(),
        };

        let ok = unsafe {
            win_dpapi::CryptProtectData(
                &in_blob,
                std::ptr::null(),
                &entropy_blob,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                win_dpapi::CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            )
        };
        if ok == 0 {
            let err = unsafe { win_dpapi::GetLastError() };
            return Err(format!("Windows CryptProtectData failed (Win32 error {})", err));
        }

        let cipher_res: Result<Vec<u8>, String> = (|| {
            if out_blob.pb_data.is_null() || out_blob.cb_data == 0 {
                return Err("CryptProtectData returned empty ciphertext blob".to_string());
            }
            let slice = unsafe {
                std::slice::from_raw_parts(out_blob.pb_data, out_blob.cb_data as usize)
            };
            let mut out = Vec::with_capacity(DPAPI_MAGIC.len() + slice.len());
            out.extend_from_slice(DPAPI_MAGIC);
            out.extend_from_slice(slice);
            Ok(out)
        })();

        if !out_blob.pb_data.is_null() {
            unsafe { win_dpapi::LocalFree(out_blob.pb_data.cast()) };
        }

        let sealed = cipher_res?;
        Self::write_atomic_0600(out_path, &sealed)
    }

    #[cfg(target_os = "windows")]
    pub(crate) fn unseal_windows_dpapi(in_path: &Path, strict_hardware: bool) -> Result<([u8; 32], bool), String> {
        use std::io::Read;
        let file = std::fs::File::open(in_path)
            .map_err(|e| format!("Failed to open DPAPI key file: {}", e))?;
        let mut raw = Vec::new();
        file.take(MAX_DPAPI_BYTES.saturating_add(1))
            .read_to_end(&mut raw)
            .map_err(|e| format!("Failed to read DPAPI key file: {}", e))?;
        if (raw.len() as u64) > MAX_DPAPI_BYTES {
            return Err("DPAPI sealed key exceeds maximum allowed size".to_string());
        }

        // Backward-compatibility: legacy `.dpapi` files created before Win32 DPAPI FFI
        // used the host-bound Argon2id `.hwseal` container. Refuse fallback under strict hardware mode.
        if !raw.starts_with(DPAPI_MAGIC) {
            if strict_hardware {
                return Err(format!(
                    "Strict hardware security requested, refusing legacy software-sealed .dpapi container ({})",
                    in_path.display()
                ));
            }
            return Self::unseal_machine_hw(in_path).map(|k| (k, false));
        }

        let cipher = &raw[DPAPI_MAGIC.len()..];
        if cipher.is_empty() || cipher.len() > u32::MAX as usize {
            return Err("Corrupt DPAPI sealed key payload".to_string());
        }

        let in_blob = win_dpapi::DataBlob {
            cb_data: cipher.len() as u32,
            pb_data: cipher.as_ptr() as *mut u8,
        };
        let entropy_blob = win_dpapi::DataBlob {
            cb_data: DPAPI_ENTROPY.len() as u32,
            pb_data: DPAPI_ENTROPY.as_ptr() as *mut u8,
        };
        let mut out_blob = win_dpapi::DataBlob {
            cb_data: 0,
            pb_data: std::ptr::null_mut(),
        };

        let ok = unsafe {
            win_dpapi::CryptUnprotectData(
                &in_blob,
                std::ptr::null_mut(),
                &entropy_blob,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                win_dpapi::CRYPTPROTECT_UI_FORBIDDEN,
                &mut out_blob,
            )
        };
        if ok == 0 {
            let err = unsafe { win_dpapi::GetLastError() };
            return Err(format!("Windows CryptUnprotectData failed (Win32 error {})", err));
        }

        let key_res: Result<[u8; 32], String> = (|| {
            if out_blob.pb_data.is_null() || out_blob.cb_data != 32 {
                return Err(format!(
                    "Unsealed DPAPI key length expected 32 bytes, got {}",
                    out_blob.cb_data
                ));
            }
            let slice = unsafe {
                std::slice::from_raw_parts(out_blob.pb_data, out_blob.cb_data as usize)
            };
            let mut key = [0u8; 32];
            key.copy_from_slice(slice);
            Ok(key)
        })();

        if !out_blob.pb_data.is_null() {
            unsafe {
                let mut_slice = std::slice::from_raw_parts_mut(
                    out_blob.pb_data,
                    out_blob.cb_data as usize,
                );
                mut_slice.zeroize();
                win_dpapi::LocalFree(out_blob.pb_data.cast());
            }
        }

        key_res.map(|k| (k, true))
    }
}

