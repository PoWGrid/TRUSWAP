use aes_gcm::{
    aead::{Aead, KeyInit, Payload},
    Aes256Gcm, Nonce,
};
use base64::{engine::general_purpose::STANDARD as B64_STANDARD, Engine as _};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use zeroize::{Zeroize, Zeroizing};

use crate::relay::crypto::{
    canonical_backup_fetch_message, sign_tru_message,
};
use crate::relay::protocol::{FetchSwapBackupsPayload, SwapBackupEntry};

use super::crypto::{compress_payload, decompress_payload};
use super::types::{SwapRecord, NONCE_SIZE};

type HmacSha256 = Hmac<Sha256>;

const BACKUP_PAYLOAD_VERSION: u8 = 1;
const BACKUP_AEAD_CONTEXT: &[u8] = b"TRUSWAP_BACKUP_AEAD_KEY_V1";
const BACKUP_TAG_CONTEXT: &[u8] = b"TRUSWAP_BACKUP_TAG_KEY_V1";
const BACKUP_AAD_PREFIX: &str = "TRUSWAP_BACKUP_V1";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BackupSwapHints {
    pub base_swap_id: Option<String>,
    pub base_lock_tx: Option<String>,
    pub tru_lock_tx: Option<String>,
    pub taker_address: Option<String>,
    pub counterparty_pubkey: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupSwapPayloadV1 {
    pub version: u8,
    pub swap_id: [u8; 32],
    pub secret: [u8; 32],
    pub hash160: [u8; 20],
    pub direction: u8,
    pub step: u8,
    pub status: u8,
    pub tru_atoms: u64,
    pub usdc_atomic: u64,
    pub timelock: u32,
    pub created_at: u64,
    pub beneficiary: String,
    pub updated_at: u64,
    #[serde(default)]
    pub base_swap_id: Option<String>,
    #[serde(default)]
    pub base_lock_tx: Option<String>,
    #[serde(default)]
    pub tru_lock_tx: Option<String>,
    #[serde(default)]
    pub taker_address: Option<String>,
    #[serde(default)]
    pub counterparty_pubkey: Option<String>,
}

impl std::fmt::Debug for BackupSwapPayloadV1 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BackupSwapPayloadV1")
            .field("version", &self.version)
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
            .field("updated_at", &self.updated_at)
            .finish()
    }
}

impl Drop for BackupSwapPayloadV1 {
    fn drop(&mut self) {
        self.secret.zeroize();
    }
}

impl BackupSwapPayloadV1 {
    pub fn to_swap_record(&self, account_index: u32) -> SwapRecord {
        SwapRecord {
            swap_id: self.swap_id,
            secret: self.secret,
            hash160: self.hash160,
            direction: self.direction,
            step: self.step,
            status: self.status,
            tru_atoms: self.tru_atoms,
            usdc_atomic: self.usdc_atomic,
            timelock: self.timelock,
            created_at: self.created_at,
            beneficiary: self.beneficiary.clone(),
            account_index,
        }
    }
}

fn hmac_sha256_bytes(key: &[u8; 32], parts: &[&[u8]]) -> Result<[u8; 32], String> {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(key)
        .map_err(|e| format!("HMAC init failed: {}", e))?;
    for (idx, part) in parts.iter().enumerate() {
        if idx > 0 {
            mac.update(b"|");
        }
        mac.update(part);
    }
    let bytes = mac.finalize().into_bytes();
    let mut out = [0u8; 32];
    out.copy_from_slice(&bytes);
    Ok(out)
}

pub type BackupKeyPair = (Zeroizing<[u8; 32]>, Zeroizing<[u8; 32]>);

/// Derives deterministic zero-trust AEAD encryption and blinded-tag subkeys from an account's TRU keypair.
pub fn derive_backup_keys(
    tru_priv_key: &[u8; 32],
    tru_pubkey: &[u8; 33],
    domain: &str,
) -> Result<BackupKeyPair, String> {
    let dom = domain.trim().as_bytes();
    let aead_key = hmac_sha256_bytes(tru_priv_key, &[BACKUP_AEAD_CONTEXT, dom, tru_pubkey])?;
    let tag_key = hmac_sha256_bytes(tru_priv_key, &[BACKUP_TAG_CONTEXT, dom, tru_pubkey])?;
    Ok((Zeroizing::new(aead_key), Zeroizing::new(tag_key)))
}

/// Computes an unlinkable 32-hex-char Relay slot identifier for a swap `hash160`.
pub fn compute_backup_record_id(tag_key: &[u8; 32], hash160: &[u8; 20]) -> Result<String, String> {
    let digest = hmac_sha256_bytes(tag_key, &[b"RECORD_ID", hash160])?;
    Ok(hex::encode(&digest[..16]))
}

fn format_backup_aad(owner_address: &str, record_id: &str, domain: &str) -> String {
    format!(
        "{}|{}|{}|{}",
        BACKUP_AAD_PREFIX,
        owner_address.trim(),
        record_id.trim().to_lowercase(),
        domain.trim()
    )
}

/// Encrypts and authenticates a single `SwapRecord` + optional counterchain hints for zero-trust Relay backup.
pub fn encrypt_swap_backup(
    record: &SwapRecord,
    hints: &BackupSwapHints,
    tru_priv_key: &[u8; 32],
    tru_address: &str,
    tru_pubkey: &[u8; 33],
    domain: &str,
    updated_at: u64,
) -> Result<SwapBackupEntry, String> {
    if record.hash160 == [0u8; 20] {
        return Err("Cannot back up SwapRecord with all-zero hash160".to_string());
    }
    let owner = tru_address.trim().to_string();
    let dom = domain.trim().to_string();
    let (aead_key, tag_key) = derive_backup_keys(tru_priv_key, tru_pubkey, &dom)?;
    let record_id = compute_backup_record_id(&tag_key, &record.hash160)?;

    let payload = BackupSwapPayloadV1 {
        version: BACKUP_PAYLOAD_VERSION,
        swap_id: record.swap_id,
        secret: record.secret,
        hash160: record.hash160,
        direction: record.direction,
        step: record.step,
        status: record.status,
        tru_atoms: record.tru_atoms,
        usdc_atomic: record.usdc_atomic,
        timelock: record.timelock,
        created_at: record.created_at,
        beneficiary: record.beneficiary.clone(),
        updated_at,
        base_swap_id: hints.base_swap_id.clone(),
        base_lock_tx: hints.base_lock_tx.clone(),
        tru_lock_tx: hints.tru_lock_tx.clone(),
        taker_address: hints.taker_address.clone(),
        counterparty_pubkey: hints.counterparty_pubkey.clone(),
    };

    let json_bytes = Zeroizing::new(
        serde_json::to_vec(&payload)
            .map_err(|e| format!("Failed to serialize swap backup payload: {}", e))?,
    );
    let compressed = Zeroizing::new(compress_payload(&json_bytes)?);

    let nonce_bytes: [u8; NONCE_SIZE] = rand::random();
    let cipher = Aes256Gcm::new_from_slice(&*aead_key)
        .map_err(|e| format!("AES-256-GCM init failed: {}", e))?;
    let nonce = Nonce::from_slice(&nonce_bytes);
    let aad = format_backup_aad(&owner, &record_id, &dom);
    let ciphertext = cipher
        .encrypt(
            nonce,
            Payload {
                msg: compressed.as_ref(),
                aad: aad.as_bytes(),
            },
        )
        .map_err(|e| format!("Swap backup encryption failed: {}", e))?;

    let ciphertext_b64 = B64_STANDARD.encode(&ciphertext);
    let nonce_b64 = B64_STANDARD.encode(nonce_bytes);
    let ct_sha256_hex = hex::encode(crate::core::keys::sha256(&ciphertext));
    let terminal = record.status == 1 || record.status == 2;
    let sign_msg = crate::relay::crypto::canonical_backup_upsert_message(
        &owner,
        &record_id,
        updated_at,
        terminal,
        &ct_sha256_hex,
        &nonce_b64,
        &dom,
    );
    let signature_tru = sign_tru_message(&sign_msg, tru_priv_key)?;

    Ok(SwapBackupEntry {
        owner_address: owner,
        record_id,
        updated_at,
        terminal,
        ciphertext_b64,
        nonce_b64,
        domain: dom,
        signature_tru,
    })
}

/// Builds a signed `FetchSwapBackupsPayload` proving ownership of `tru_address` at `timestamp`.
pub fn build_signed_fetch_backups_payload(
    tru_priv_key: &[u8; 32],
    tru_address: &str,
    domain: &str,
    timestamp: u64,
) -> Result<FetchSwapBackupsPayload, String> {
    let owner = tru_address.trim().to_string();
    let dom = domain.trim().to_string();
    let msg = canonical_backup_fetch_message(&owner, timestamp, &dom);
    let signature_tru = sign_tru_message(&msg, tru_priv_key)?;
    Ok(FetchSwapBackupsPayload {
        owner_address: owner,
        timestamp,
        domain: dom,
        signature_tru,
    })
}

/// Decrypts and verifies an encrypted Relay backup entry against local account keys and expected network domain.
pub fn decrypt_swap_backup(
    entry: &SwapBackupEntry,
    tru_priv_key: &[u8; 32],
    tru_address: &str,
    tru_pubkey: &[u8; 33],
    expected_domain: &str,
) -> Result<BackupSwapPayloadV1, String> {
    if entry.owner_address.trim() != tru_address.trim() {
        return Err("Backup entry owner does not match local account".to_string());
    }
    let exp_dom = expected_domain.trim();
    if exp_dom.is_empty() || entry.domain.trim() != exp_dom {
        return Err(format!(
            "Backup entry domain '{}' does not match expected domain '{}'",
            entry.domain.trim(),
            exp_dom
        ));
    }

    let nonce_vec = B64_STANDARD
        .decode(entry.nonce_b64.trim())
        .map_err(|e| format!("Invalid backup nonce base64: {}", e))?;
    if nonce_vec.len() != NONCE_SIZE {
        return Err(format!("Invalid backup nonce length: {}", nonce_vec.len()));
    }
    let ciphertext = B64_STANDARD
        .decode(entry.ciphertext_b64.trim())
        .map_err(|e| format!("Invalid backup ciphertext base64: {}", e))?;

    let (aead_key, tag_key) = derive_backup_keys(tru_priv_key, tru_pubkey, &entry.domain)?;
    let aad = format_backup_aad(&entry.owner_address, &entry.record_id, &entry.domain);

    let cipher = Aes256Gcm::new_from_slice(&*aead_key)
        .map_err(|e| format!("AES-256-GCM init failed: {}", e))?;
    let nonce = Nonce::from_slice(&nonce_vec);
    let compressed = Zeroizing::new(
        cipher
            .decrypt(
                nonce,
                Payload {
                    msg: &ciphertext,
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| "Swap backup authentication failed (wrong key or tampered data)".to_string())?,
    );

    let plaintext = Zeroizing::new(decompress_payload(&compressed)?);
    let payload: BackupSwapPayloadV1 = serde_json::from_slice(&plaintext)
        .map_err(|e| format!("Invalid decrypted backup payload JSON: {}", e))?;

    if payload.version != BACKUP_PAYLOAD_VERSION {
        return Err(format!("Unsupported backup payload version {}", payload.version));
    }
    if payload.hash160 == [0u8; 20] {
        return Err("Decrypted backup payload has empty hash160".to_string());
    }

    let expected_record_id = compute_backup_record_id(&tag_key, &payload.hash160)?;
    if expected_record_id != entry.record_id.trim().to_lowercase() {
        return Err("Backup record_id tag mismatch (possible slot substitution)".to_string());
    }

    Ok(payload)
}

fn is_placeholder_beneficiary(bene: &str) -> bool {
    let trimmed = bene.trim();
    trimmed.is_empty()
        || trimmed.starts_with("chain:")
        || (trimmed.len() == 66 && (trimmed.starts_with("02") || trimmed.starts_with("03")))
}

/// Monotonically merges a decrypted remote `BackupSwapPayloadV1` into local vault `SwapRecord`s.
/// Returns `true` if `records` was mutated.
pub fn merge_backup_payload_into_records(
    records: &mut Vec<SwapRecord>,
    payload: &BackupSwapPayloadV1,
    target_account_index: u32,
) -> bool {
    if payload.hash160 == [0u8; 20] {
        return false;
    }

    let Some(loc) = records
        .iter_mut()
        .find(|r| r.hash160 == payload.hash160 && r.account_index == target_account_index)
    else {
        records.push(payload.to_swap_record(target_account_index));
        return true;
    };

    let mut changed = false;

    if loc.secret == [0u8; 32] && payload.secret != [0u8; 32] {
        loc.secret = payload.secret;
        changed = true;
    }
    if loc.usdc_atomic == 0 && payload.usdc_atomic > 0 {
        loc.usdc_atomic = payload.usdc_atomic;
        changed = true;
    }
    if loc.tru_atoms == 0 && payload.tru_atoms > 0 {
        loc.tru_atoms = payload.tru_atoms;
        changed = true;
    }
    if loc.timelock == 0 && payload.timelock > 0 {
        loc.timelock = payload.timelock;
        changed = true;
    }
    if is_placeholder_beneficiary(&loc.beneficiary) && !is_placeholder_beneficiary(&payload.beneficiary) {
        loc.beneficiary = payload.beneficiary.clone();
        changed = true;
    }
    if loc.swap_id == [0u8; 32] && payload.swap_id != [0u8; 32] {
        loc.swap_id = payload.swap_id;
        changed = true;
    }

    // Status & step monotonic convergence across restored / secondary devices:
    // status: 1 = Settled/Claimed (highest terminal), 3 = PendingClaim, 0 = Active, 2 = Refunded/Cancelled
    match (loc.status, payload.status) {
        (1, _) => {}
        (_, 1) => {
            loc.status = 1;
            loc.step = loc.step.max(payload.step).max(4);
            if payload.swap_id != [0u8; 32] {
                loc.swap_id = payload.swap_id;
            }
            changed = true;
        }
        (0, 3) => {
            loc.status = 3;
            if payload.step > loc.step {
                loc.step = payload.step;
            }
            if payload.swap_id != [0u8; 32] {
                loc.swap_id = payload.swap_id;
            }
            changed = true;
        }
        (0, 2)
            if payload.step >= loc.step || (loc.step < 3 && payload.updated_at > loc.created_at) =>
        {
            loc.status = 2;
            loc.step = loc.step.max(payload.step);
            changed = true;
        }
        (2, 0) | (2, 3) if loc.step < 3 && payload.step >= 3 => {
            // Do not leave a locked on-chain HTLC forgotten as pre-lock cancelled
            loc.status = payload.status;
            loc.step = payload.step;
            if payload.swap_id != [0u8; 32] {
                loc.swap_id = payload.swap_id;
            }
            if payload.timelock > 0 {
                loc.timelock = payload.timelock;
            }
            changed = true;
        }
        (0, 0) | (3, 3) if payload.step > loc.step => {
            loc.step = payload.step;
            if payload.swap_id != [0u8; 32] {
                loc.swap_id = payload.swap_id;
            }
            if payload.timelock > 0 {
                loc.timelock = payload.timelock;
            }
            changed = true;
        }
        _ => {}
    }

    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_record() -> SwapRecord {
        SwapRecord {
            swap_id: [0x11u8; 32],
            secret: [0x22u8; 32],
            hash160: [0x33u8; 20],
            direction: 2,
            step: 3,
            status: 0,
            tru_atoms: 150_000_000,
            usdc_atomic: 2_500_000,
            timelock: 1_900_000_000,
            created_at: 1_800_000_000,
            beneficiary: "0xaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string(),
            account_index: 2,
        }
    }

    #[test]
    fn test_encrypt_decrypt_roundtrip_and_tamper_rejection() {
        let kp = crate::core::keys::generate_keypair();
        let rec = sample_record();
        let hints = BackupSwapHints {
            base_swap_id: Some(hex::encode([0x44u8; 32])),
            base_lock_tx: Some(hex::encode([0x55u8; 32])),
            tru_lock_tx: Some(hex::encode([0x66u8; 32])),
            taker_address: Some("0xbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_string()),
            counterparty_pubkey: Some(hex::encode(kp.pub_key)),
        };

        let mut entry = encrypt_swap_backup(
            &rec,
            &hints,
            &kp.priv_key,
            &kp.address,
            &kp.pub_key,
            "truswap_mainnet",
            1_800_000_123,
        )
        .expect("encrypt backup");

        let decrypted = decrypt_swap_backup(
            &entry,
            &kp.priv_key,
            &kp.address,
            &kp.pub_key,
            "truswap_mainnet",
        )
        .expect("decrypt backup");
        assert_eq!(decrypted.hash160, rec.hash160);
        assert_eq!(decrypted.secret, rec.secret);
        assert_eq!(decrypted.swap_id, rec.swap_id);
        assert_eq!(decrypted.usdc_atomic, rec.usdc_atomic);
        assert_eq!(decrypted.base_swap_id, hints.base_swap_id);
        assert_eq!(decrypted.counterparty_pubkey, hints.counterparty_pubkey);

        // Cross-domain snapshot (e.g. testnet vs mainnet) must be rejected
        assert!(decrypt_swap_backup(
            &entry,
            &kp.priv_key,
            &kp.address,
            &kp.pub_key,
            "truswap_testnet",
        )
        .is_err());

        // Wrong key cannot decrypt
        let wrong_kp = crate::core::keys::generate_keypair();
        assert!(decrypt_swap_backup(
            &entry,
            &wrong_kp.priv_key,
            &kp.address,
            &wrong_kp.pub_key,
            "truswap_mainnet",
        )
        .is_err());

        // AAD mismatch (record_id / domain substitution) fails authentication
        let orig_id = entry.record_id.clone();
        entry.record_id = "deadbeefdeadbeefdeadbeefdeadbeef".to_string();
        assert!(decrypt_swap_backup(
            &entry,
            &kp.priv_key,
            &kp.address,
            &kp.pub_key,
            "truswap_mainnet",
        )
        .is_err());
        entry.record_id = orig_id;
    }

    #[test]
    fn test_merge_preserves_secret_amounts_and_remaps_account_index() {
        let payload = BackupSwapPayloadV1 {
            version: 1,
            swap_id: [0x99u8; 32],
            secret: [0x77u8; 32],
            hash160: [0x88u8; 20],
            direction: 2,
            step: 3,
            status: 0,
            tru_atoms: 100_000_000,
            usdc_atomic: 1_000_000,
            timelock: 1_900_000_000,
            created_at: 1_800_000_000,
            beneficiary: "0x1111111111111111111111111111111111111111".to_string(),
            updated_at: 1_800_000_050,
            base_swap_id: None,
            base_lock_tx: None,
            tru_lock_tx: None,
            taker_address: None,
            counterparty_pubkey: None,
        };

        // Case 1: Empty wiped vault inserts restored record under local account index 0
        let mut records = Vec::new();
        assert!(merge_backup_payload_into_records(&mut records, &payload, 0));
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].account_index, 0);
        assert_eq!(records[0].secret, [0x77u8; 32]);

        // Merging same payload again is a no-op
        assert!(!merge_backup_payload_into_records(&mut records, &payload, 0));

        // Case 2: Local record lost secret and had placeholder beneficiary / lower step
        records[0].secret = [0u8; 32];
        records[0].step = 2;
        records[0].usdc_atomic = 0;
        records[0].beneficiary = "chain:base".to_string();
        assert!(merge_backup_payload_into_records(&mut records, &payload, 0));
        assert_eq!(records[0].secret, [0x77u8; 32]);
        assert_eq!(records[0].step, 3);
        assert_eq!(records[0].usdc_atomic, 1_000_000);
        assert_eq!(records[0].beneficiary, "0x1111111111111111111111111111111111111111");
    }

    #[test]
    fn test_stale_prelock_cancel_snapshot_does_not_halt_locked_swap() {
        let mut records = vec![sample_record()]; // step = 3, status = 0, created_at = 1_800_000_000
        let stale_cancel_payload = BackupSwapPayloadV1 {
            version: 1,
            swap_id: [0u8; 32],
            secret: [0u8; 32],
            hash160: records[0].hash160,
            direction: 2,
            step: 1,
            status: 2, // Pre-lock cancel from an older device
            tru_atoms: 150_000_000,
            usdc_atomic: 2_500_000,
            timelock: 1_900_000_000,
            created_at: 1_800_000_000,
            beneficiary: records[0].beneficiary.clone(),
            updated_at: 1_800_000_500, // Later timestamp than created_at, but step < 3!
            base_swap_id: None,
            base_lock_tx: None,
            tru_lock_tx: None,
            taker_address: None,
            counterparty_pubkey: None,
        };

        assert!(!merge_backup_payload_into_records(&mut records, &stale_cancel_payload, 2));
        assert_eq!(records[0].status, 0);
        assert_eq!(records[0].step, 3);

        // Confirmed on-chain refund (step >= loc.step) CAN still transition status to 2
        let confirmed_refund_payload = BackupSwapPayloadV1 {
            version: stale_cancel_payload.version,
            swap_id: stale_cancel_payload.swap_id,
            secret: stale_cancel_payload.secret,
            hash160: stale_cancel_payload.hash160,
            direction: stale_cancel_payload.direction,
            step: 3,
            status: 2,
            tru_atoms: stale_cancel_payload.tru_atoms,
            usdc_atomic: stale_cancel_payload.usdc_atomic,
            timelock: stale_cancel_payload.timelock,
            created_at: stale_cancel_payload.created_at,
            beneficiary: stale_cancel_payload.beneficiary.clone(),
            updated_at: stale_cancel_payload.updated_at,
            base_swap_id: stale_cancel_payload.base_swap_id.clone(),
            base_lock_tx: stale_cancel_payload.base_lock_tx.clone(),
            tru_lock_tx: stale_cancel_payload.tru_lock_tx.clone(),
            taker_address: stale_cancel_payload.taker_address.clone(),
            counterparty_pubkey: stale_cancel_payload.counterparty_pubkey.clone(),
        };
        assert!(merge_backup_payload_into_records(&mut records, &confirmed_refund_payload, 2));
        assert_eq!(records[0].status, 2);

        // Merging a backup with the same hash160 for a different account_index must NOT overwrite account 2's record
        let mut acct1_payload = confirmed_refund_payload;
        acct1_payload.status = 1;
        acct1_payload.direction = 1;
        assert!(merge_backup_payload_into_records(&mut records, &acct1_payload, 1));
        assert_eq!(records.len(), 2, "Distinct account_index must keep separate SwapRecord on shared hash160");
        assert_eq!(records[0].account_index, 2);
        assert_eq!(records[0].status, 2);
        assert_eq!(records[1].account_index, 1);
        assert_eq!(records[1].status, 1);

        // Merging a remote PendingClaim (status=3, step=3) into a pre-lock cancelled local record (status=2, step=1)
        // must rescue the swap to status=3, step=3 and fill the recovered secret.
        let rescue_secret = [0x88u8; 32];
        let rescue_hash = crate::core::keys::hash160(&rescue_secret);
        let mut rescue_rec = sample_record();
        rescue_rec.secret = [0u8; 32];
        rescue_rec.hash160 = rescue_hash;
        rescue_rec.status = 2;
        rescue_rec.step = 1;
        rescue_rec.account_index = 0;
        let mut rescue_vec = vec![rescue_rec.clone()];
        let remote_pending_claim = BackupSwapPayloadV1 {
            version: 1,
            swap_id: [0x77u8; 32],
            secret: rescue_secret,
            hash160: rescue_hash,
            direction: 1,
            step: 3,
            status: 3,
            tru_atoms: rescue_rec.tru_atoms,
            usdc_atomic: rescue_rec.usdc_atomic,
            timelock: 1_900_000_000,
            created_at: rescue_rec.created_at,
            beneficiary: String::new(),
            updated_at: rescue_rec.created_at + 100,
            base_swap_id: None,
            base_lock_tx: None,
            tru_lock_tx: None,
            taker_address: None,
            counterparty_pubkey: None,
        };
        assert!(merge_backup_payload_into_records(&mut rescue_vec, &remote_pending_claim, 0));
        assert_eq!(rescue_vec[0].status, 3);
        assert_eq!(rescue_vec[0].step, 3);
        assert_eq!(rescue_vec[0].secret, rescue_secret);
    }
}
