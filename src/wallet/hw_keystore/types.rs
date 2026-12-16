pub const HWSEAL_MAGIC: &[u8; 16] = b"TRUSWAP_HWSEALV1";
pub const ANDROID_KEYSTORE_MAGIC: &[u8; 16] = b"TRUSWAP_ANDR_KS1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinuxTpm2Status {
    Available,
    PermissionDenied,
    NotPresent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum HwKeyStatus {
    Tpm2HardwareSealed,
    AndroidKeyStoreSealed,
    WindowsDpapiSealed,
    MachineHardwareSealed,
    PasswordArgon2id,
}

pub struct HardwareKeystore;

