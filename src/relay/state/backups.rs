use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use base64::{engine::general_purpose::STANDARD as B64_STANDARD, Engine as _};
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, Notify, RwLock};
use tracing::warn;

use crate::relay::crypto::{
    canonical_backup_fetch_message, canonical_backup_upsert_message, normalize_to_tru_address,
    recover_tru_address,
};
use crate::relay::protocol::{FetchSwapBackupsPayload, SwapBackupEntry};

pub const MAX_BACKUP_OWNERS: usize = 25_000;
pub const MAX_BACKUPS_PER_OWNER: usize = 256;
pub const MAX_TOTAL_BACKUP_ENTRIES: usize = 50_000;
pub const MAX_BACKUP_CIPHERTEXT_B64_LEN: usize = 4096;
pub const ACTIVE_BACKUP_TTL_SECS: u64 = 60 * 86_400;
pub const TERMINAL_BACKUP_TTL_SECS: u64 = 14 * 86_400;
pub const BACKUP_MAX_CLOCK_SKEW_SECS: u64 = 300;
pub const BACKUP_PERSIST_DEBOUNCE_MS: u64 = 10_000;

#[derive(Serialize, Deserialize)]
struct PersistedBackupStoreV1 {
    version: u8,
    entries: Vec<SwapBackupEntry>,
}

#[derive(Default)]
struct BackupMapState {
    /// Keyed by `(normalized_owner_tru_address, domain)` -> `record_id -> SwapBackupEntry`.
    buckets: HashMap<(String, String), HashMap<String, SwapBackupEntry>>,
}

/// Persistent zero-trust encrypted SwapRecord backup store maintained on the Relay.
/// Stores only AEAD-encrypted blobs authenticated by owner TRU signatures.
pub struct SwapBackupStore {
    state: RwLock<BackupMapState>,
    storage_path: RwLock<Option<PathBuf>>,
    disk_lock: Mutex<()>,
    mutation_seq: AtomicU64,
    persisted_seq: AtomicU64,
    last_persist_at: Mutex<Option<Instant>>,
    debounce: Duration,
    flusher_active: AtomicBool,
    flush_notify: Arc<Notify>,
}

impl Drop for SwapBackupStore {
    fn drop(&mut self) {
        self.flush_notify.notify_waiters();
    }
}

impl SwapBackupStore {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            state: RwLock::new(BackupMapState::default()),
            storage_path: RwLock::new(None),
            disk_lock: Mutex::new(()),
            mutation_seq: AtomicU64::new(0),
            persisted_seq: AtomicU64::new(0),
            last_persist_at: Mutex::new(None),
            debounce: Duration::from_millis(BACKUP_PERSIST_DEBOUNCE_MS),
            flusher_active: AtomicBool::new(false),
            flush_notify: Arc::new(Notify::new()),
        })
    }

    pub fn is_dirty(&self) -> bool {
        self.persisted_seq.load(Ordering::Acquire) < self.mutation_seq.load(Ordering::Acquire)
    }

    pub fn start_flush_loop(self: Arc<Self>) -> tokio::task::JoinHandle<()> {
        self.flusher_active.store(true, Ordering::Release);
        tokio::spawn(async move {
            let store_weak = Arc::downgrade(&self);
            drop(self);
            let mut last_prune = Instant::now();
            loop {
                let maybe_notify = {
                    let Some(store) = store_weak.upgrade() else {
                        return;
                    };
                    if store.is_dirty() {
                        None
                    } else {
                        Some(store.flush_notify.clone())
                    }
                };
                if let Some(notify) = maybe_notify {
                    let notified = notify.notified();
                    tokio::pin!(notified);
                    notified.as_mut().enable();
                    if let Some(store) = store_weak.upgrade() {
                        if !store.is_dirty() {
                            drop(store);
                            notified.await;
                        }
                    } else {
                        return;
                    }
                }
                loop {
                    let wait_for = {
                        let Some(store) = store_weak.upgrade() else {
                            return;
                        };
                        if !store.is_dirty() {
                            break;
                        }
                        let last = store.last_persist_at.lock().await;
                        match *last {
                            None => Duration::ZERO,
                            Some(t) => store.debounce.saturating_sub(t.elapsed()),
                        }
                    };
                    if !wait_for.is_zero() {
                        tokio::time::sleep(wait_for).await;
                    }
                    let Some(store) = store_weak.upgrade() else {
                        return;
                    };
                    if let Err(e) = store.flush_if_dirty().await {
                        warn!("[RELAY-BACKUP] Debounced backup persistence failed: {}", e);
                        let backoff = store.debounce;
                        drop(store);
                        tokio::time::sleep(backoff).await;
                        break;
                    }
                    if !store.is_dirty() {
                        break;
                    }
                }
                if last_prune.elapsed() >= Duration::from_secs(300) {
                    if let Some(store) = store_weak.upgrade() {
                        let now_prune = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_secs();
                        let _ = store.prune_expired(now_prune).await;
                    }
                    last_prune = Instant::now();
                }
            }
        })
    }

    pub async fn attach_and_load(&self, path: PathBuf, now_secs: u64) -> Result<usize, String> {
        {
            let mut sp = self.storage_path.write().await;
            *sp = Some(path.clone());
        }
        if !path.exists() {
            return Ok(0);
        }
        let raw = tokio::fs::read(&path)
            .await
            .map_err(|e| format!("Failed reading swap backup store {}: {}", path.display(), e))?;
        let persisted: PersistedBackupStoreV1 = serde_json::from_slice(&raw)
            .map_err(|e| format!("Failed parsing swap backup store {}: {}", path.display(), e))?;

        let mut loaded = 0usize;
        let mut st = self.state.write().await;
        let mut entries = persisted.entries;
        entries.sort_by_key(|e| std::cmp::Reverse(e.updated_at));
        for entry in entries {
            if is_entry_expired(&entry, now_secs) {
                continue;
            }
            if loaded >= MAX_TOTAL_BACKUP_ENTRIES {
                break;
            }
            let key = (
                normalize_to_tru_address(&entry.owner_address),
                entry.domain.trim().to_string(),
            );
            if !st.buckets.contains_key(&key) && st.buckets.len() >= MAX_BACKUP_OWNERS {
                continue;
            }
            let rid = entry.record_id.trim().to_lowercase();
            let bucket = st.buckets.entry(key).or_default();
            if bucket.contains_key(&rid) || bucket.len() >= MAX_BACKUPS_PER_OWNER {
                continue;
            }
            bucket.insert(rid, entry);
            loaded += 1;
        }
        Ok(loaded)
    }

    async fn flush_with_disk_guard(&self, _guard: tokio::sync::MutexGuard<'_, ()>) -> Result<bool, String> {
        let path_opt = self.storage_path.read().await.clone();
        let Some(path) = path_opt else {
            return Ok(false);
        };

        let (seq_snap, snapshot): (u64, Vec<SwapBackupEntry>) = {
            let st = self.state.read().await;
            let cur_seq = self.mutation_seq.load(Ordering::Acquire);
            if cur_seq <= self.persisted_seq.load(Ordering::Acquire) {
                return Ok(false);
            }
            let snap = st
                .buckets
                .values()
                .flat_map(|m| m.values().cloned())
                .collect();
            (cur_seq, snap)
        };
        let payload = PersistedBackupStoreV1 {
            version: 1,
            entries: snapshot,
        };
        tokio::task::spawn_blocking(move || -> Result<(), String> {
            let bytes = serde_json::to_vec(&payload)
                .map_err(|e| format!("Failed to serialize swap backup store: {}", e))?;
            if let Some(parent) = path.parent() {
                if !parent.as_os_str().is_empty() {
                    let _ = std::fs::create_dir_all(parent);
                }
            }
            crate::wallet::hw_keystore::HardwareKeystore::write_atomic_0600(&path, &bytes)
        })
        .await
        .map_err(|e| format!("Swap backup persistence join failed: {}", e))??;

        self.persisted_seq.store(seq_snap, Ordering::Release);
        *self.last_persist_at.lock().await = Some(Instant::now());
        Ok(true)
    }

    pub async fn flush_if_dirty(&self) -> Result<bool, String> {
        if !self.is_dirty() {
            return Ok(false);
        }
        let guard = self.disk_lock.lock().await;
        self.flush_with_disk_guard(guard).await
    }

    async fn schedule_persist(&self) {
        if !self.flusher_active.load(Ordering::Acquire) {
            if let Err(e) = self.flush_if_dirty().await {
                warn!("[RELAY-BACKUP] Failed persisting swap backups: {}", e);
            }
            return;
        }

        let leading_due = {
            let last = self.last_persist_at.lock().await;
            match *last {
                None => true,
                Some(t) => t.elapsed() >= self.debounce,
            }
        };
        if leading_due {
            if let Ok(guard) = self.disk_lock.try_lock() {
                *self.last_persist_at.lock().await = Some(Instant::now());
                if let Err(e) = self.flush_with_disk_guard(guard).await {
                    warn!("[RELAY-BACKUP] Failed persisting swap backups: {}", e);
                    self.flush_notify.notify_one();
                } else if self.is_dirty() {
                    self.flush_notify.notify_one();
                }
                return;
            }
        }
        self.flush_notify.notify_one();
    }

    /// Verifies cryptographic signature, domain, and freshness for an upsert request
    /// (safe to run before charging the per-owner rate-limit bucket).
    pub fn verify_upsert_auth(
        entry: &SwapBackupEntry,
        expected_domain: Option<&str>,
        now_secs: u64,
    ) -> Result<(), String> {
        validate_upsert_entry(entry, expected_domain, now_secs)
    }

    /// Verifies cryptographic signature, domain, and freshness for a fetch request
    /// (safe to run before charging the per-owner rate-limit bucket).
    pub fn verify_fetch_auth(
        payload: &FetchSwapBackupsPayload,
        expected_domain: Option<&str>,
        now_secs: u64,
    ) -> Result<(), String> {
        validate_fetch_payload(payload, expected_domain, now_secs).map(|_| ())
    }

    /// Returns true if `(owner, domain)` already holds a backup bucket in memory.
    pub async fn has_owner_bucket(&self, owner_address: &str, domain: &str) -> bool {
        let key = (normalize_to_tru_address(owner_address), domain.trim().to_string());
        self.state.read().await.buckets.contains_key(&key)
    }

    /// Validates, authenticates, and atomically stores an encrypted backup blob (optional expected relay domain).
    pub async fn upsert(&self, entry: SwapBackupEntry, now_secs: u64) -> Result<(), String> {
        self.upsert_for_domain(entry, None, now_secs).await
    }

    /// Validates, authenticates against `expected_domain`, and stores an encrypted backup blob.
    pub async fn upsert_for_domain(
        &self,
        entry: SwapBackupEntry,
        expected_domain: Option<&str>,
        now_secs: u64,
    ) -> Result<(), String> {
        validate_upsert_entry(&entry, expected_domain, now_secs)?;
        self.upsert_verified_for_domain(entry, now_secs).await
    }

    /// Stores a previously authenticated (`verify_upsert_auth`) encrypted backup blob without re-running secp256k1 recovery.
    pub async fn upsert_verified_for_domain(
        &self,
        entry: SwapBackupEntry,
        now_secs: u64,
    ) -> Result<(), String> {
        let owner_norm = normalize_to_tru_address(&entry.owner_address);
        let dom = entry.domain.trim().to_string();
        let rid = entry.record_id.trim().to_lowercase();
        let nonce_trimmed = entry.nonce_b64.trim().to_string();
        let sig_trimmed = entry.signature_tru.trim().to_string();
        if nonce_trimmed.len() > 32 {
            return Err("Backup nonce_b64 exceeds 32-character cap".to_string());
        }
        if sig_trimmed.len() > 256 {
            return Err("Backup signature_tru exceeds 256-character cap".to_string());
        }

        let normalized_entry = SwapBackupEntry {
            owner_address: owner_norm.clone(),
            record_id: rid.clone(),
            domain: dom.clone(),
            nonce_b64: nonce_trimmed,
            signature_tru: sig_trimmed,
            ..entry
        };

        let mutated = {
            let mut st = self.state.write().await;
            let bucket_key = (owner_norm.clone(), dom.clone());
            let is_existing_entry = st
                .buckets
                .get(&bucket_key)
                .map(|b| b.contains_key(&rid))
                .unwrap_or(false);
            let is_new_bucket = !st.buckets.contains_key(&bucket_key);

            // Evict per-owner expired/terminal entry first if this owner's bucket is at capacity
            // so total_entries stays flat when replacing a terminal entry.
            if !is_existing_entry {
                if let Some(bucket) = st.buckets.get_mut(&bucket_key) {
                    let pruned = prune_bucket_expired(bucket, now_secs);
                    if pruned > 0 {
                        self.mutation_seq.fetch_add(1, Ordering::AcqRel);
                    }
                    if bucket.len() >= MAX_BACKUPS_PER_OWNER {
                        if let Some(evict_id) = pick_evictable_terminal_id(bucket) {
                            bucket.remove(&evict_id);
                            self.mutation_seq.fetch_add(1, Ordering::AcqRel);
                        } else {
                            return Err("Per-owner active backup limit reached".to_string());
                        }
                    }
                }

                let total_entries: usize = st.buckets.values().map(HashMap::len).sum();
                if (is_new_bucket && st.buckets.len() >= MAX_BACKUP_OWNERS)
                    || total_entries >= MAX_TOTAL_BACKUP_ENTRIES
                {
                    let mut expired_removed = 0usize;
                    for b in st.buckets.values_mut() {
                        expired_removed += prune_bucket_expired(b, now_secs);
                    }
                    if expired_removed > 0 {
                        st.buckets.retain(|_, b| !b.is_empty());
                        self.mutation_seq.fetch_add(1, Ordering::AcqRel);
                    }
                }
                let total_after: usize = st.buckets.values().map(HashMap::len).sum();
                if is_new_bucket && st.buckets.len() >= MAX_BACKUP_OWNERS {
                    return Err("Relay backup owner capacity reached".to_string());
                }
                if total_after >= MAX_TOTAL_BACKUP_ENTRIES {
                    return Err("Relay global backup capacity reached".to_string());
                }
            }

            let bucket = st.buckets.entry(bucket_key).or_default();
            let did_mutate = if let Some(existing) = bucket.get(&rid) {
                if existing.updated_at > normalized_entry.updated_at {
                    return Err("Stale backup update rejected (timestamp regression)".to_string());
                }
                if existing.updated_at == normalized_entry.updated_at
                    && existing.ciphertext_b64 == normalized_entry.ciphertext_b64
                    && existing.terminal == normalized_entry.terminal
                {
                    false
                } else {
                    bucket.insert(rid, normalized_entry);
                    true
                }
            } else {
                prune_bucket_expired(bucket, now_secs);
                if bucket.len() >= MAX_BACKUPS_PER_OWNER {
                    if let Some(evict_id) = pick_evictable_terminal_id(bucket) {
                        bucket.remove(&evict_id);
                    } else {
                        return Err("Per-owner active backup limit reached".to_string());
                    }
                }
                bucket.insert(rid, normalized_entry);
                true
            };
            if did_mutate {
                self.mutation_seq.fetch_add(1, Ordering::AcqRel);
            }
            did_mutate
        };

        if mutated {
            self.schedule_persist().await;
        }

        Ok(())
    }

    /// Verifies signature & freshness and returns non-expired encrypted backup blobs for `(owner, domain)`.
    pub async fn fetch(
        &self,
        payload: &FetchSwapBackupsPayload,
        now_secs: u64,
    ) -> Result<Vec<SwapBackupEntry>, String> {
        self.fetch_for_domain(payload, None, now_secs).await
    }

    /// Verifies signature, freshness, and expected relay domain before returning non-expired backup blobs.
    pub async fn fetch_for_domain(
        &self,
        payload: &FetchSwapBackupsPayload,
        expected_domain: Option<&str>,
        now_secs: u64,
    ) -> Result<Vec<SwapBackupEntry>, String> {
        let (owner_norm, dom) = validate_fetch_payload(payload, expected_domain, now_secs)?;
        Ok(self.fetch_verified(&owner_norm, &dom, now_secs).await)
    }

    /// Returns non-expired encrypted backup blobs for a previously authenticated `(owner_norm, dom)`.
    pub async fn fetch_verified(
        &self,
        owner_address: &str,
        domain: &str,
        now_secs: u64,
    ) -> Vec<SwapBackupEntry> {
        let owner_norm = normalize_to_tru_address(owner_address);
        let dom = domain.trim().to_string();
        let st = self.state.read().await;
        let mut out: Vec<SwapBackupEntry> = st
            .buckets
            .get(&(owner_norm, dom))
            .map(|bucket| {
                bucket
                    .values()
                    .filter(|e| !is_entry_expired(e, now_secs))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        out.sort_by_key(|e| e.updated_at);
        out
    }

    pub async fn prune_expired(&self, now_secs: u64) -> usize {
        let removed = {
            let mut st = self.state.write().await;
            let mut count = 0usize;
            for bucket in st.buckets.values_mut() {
                count += prune_bucket_expired(bucket, now_secs);
            }
            st.buckets.retain(|_, bucket| !bucket.is_empty());
            if count > 0 {
                self.mutation_seq.fetch_add(1, Ordering::AcqRel);
            }
            count
        };
        if removed > 0 {
            self.schedule_persist().await;
        }
        removed
    }
}

fn validate_upsert_entry(
    entry: &SwapBackupEntry,
    expected_domain: Option<&str>,
    now_secs: u64,
) -> Result<(), String> {
    let owner_norm = normalize_to_tru_address(&entry.owner_address);
    if !owner_norm.starts_with('T') || owner_norm.len() < 26 {
        return Err("Invalid TRU owner_address for backup".to_string());
    }
    let rid = entry.record_id.trim();
    if rid.len() != 32 || !rid.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("Invalid blinded backup record_id".to_string());
    }
    let dom = entry.domain.trim();
    if dom.is_empty() || dom.len() > 256 {
        return Err("Invalid backup domain".to_string());
    }
    if let Some(exp) = expected_domain {
        if dom != exp.trim() {
            return Err(format!("Backup domain mismatch: expected {}", exp.trim()));
        }
    }
    if entry.updated_at == 0 || entry.updated_at > now_secs.saturating_add(BACKUP_MAX_CLOCK_SKEW_SECS) {
        return Err("Invalid or future-dated backup timestamp".to_string());
    }
    if is_entry_expired(entry, now_secs) {
        return Err("Expired backup entry rejected".to_string());
    }
    if entry.ciphertext_b64.trim().is_empty()
        || entry.ciphertext_b64.len() > MAX_BACKUP_CIPHERTEXT_B64_LEN
    {
        return Err("Backup ciphertext missing or exceeds maximum allowed size".to_string());
    }

    let ct_bytes = B64_STANDARD
        .decode(entry.ciphertext_b64.trim())
        .map_err(|e| format!("Invalid backup ciphertext base64: {}", e))?;
    if ct_bytes.len() < 16 {
        return Err("Backup ciphertext too short".to_string());
    }
    let nonce_bytes = B64_STANDARD
        .decode(entry.nonce_b64.trim())
        .map_err(|e| format!("Invalid backup nonce base64: {}", e))?;
    if nonce_bytes.len() != 12 {
        return Err("Invalid backup AES-GCM nonce length".to_string());
    }

    let ct_sha256_hex = hex::encode(crate::core::keys::sha256(&ct_bytes));
    let sign_msg = canonical_backup_upsert_message(
        &owner_norm,
        rid,
        entry.updated_at,
        entry.terminal,
        &ct_sha256_hex,
        entry.nonce_b64.trim(),
        dom,
    );
    let recovered = recover_tru_address(&sign_msg, &entry.signature_tru)
        .map_err(|e| format!("Backup upsert signature verification failed: {}", e))?;
    if recovered != owner_norm {
        return Err("Backup upsert signature does not match owner_address".to_string());
    }

    Ok(())
}

fn validate_fetch_payload(
    payload: &FetchSwapBackupsPayload,
    expected_domain: Option<&str>,
    now_secs: u64,
) -> Result<(String, String), String> {
    if now_secs.abs_diff(payload.timestamp) > BACKUP_MAX_CLOCK_SKEW_SECS {
        return Err("Backup fetch signature timestamp expired or skewed".to_string());
    }
    let owner_norm = normalize_to_tru_address(&payload.owner_address);
    let dom = payload.domain.trim();
    if !owner_norm.starts_with('T') || dom.is_empty() || dom.len() > 256 {
        return Err("Invalid backup fetch owner or domain".to_string());
    }
    if let Some(exp) = expected_domain {
        if dom != exp.trim() {
            return Err(format!("Backup fetch domain mismatch: expected {}", exp.trim()));
        }
    }

    let msg = canonical_backup_fetch_message(&owner_norm, payload.timestamp, dom);
    let recovered = recover_tru_address(&msg, &payload.signature_tru)
        .map_err(|e| format!("Invalid backup fetch signature: {}", e))?;
    if recovered != owner_norm {
        return Err("Backup fetch signature does not match owner_address".to_string());
    }
    Ok((owner_norm, dom.to_string()))
}

fn is_entry_expired(entry: &SwapBackupEntry, now_secs: u64) -> bool {
    let ttl = if entry.terminal {
        TERMINAL_BACKUP_TTL_SECS
    } else {
        ACTIVE_BACKUP_TTL_SECS
    };
    now_secs.saturating_sub(entry.updated_at) > ttl
}

fn prune_bucket_expired(bucket: &mut HashMap<String, SwapBackupEntry>, now_secs: u64) -> usize {
    let before = bucket.len();
    bucket.retain(|_, e| !is_entry_expired(e, now_secs));
    before.saturating_sub(bucket.len())
}

fn pick_evictable_terminal_id(bucket: &HashMap<String, SwapBackupEntry>) -> Option<String> {
    bucket
        .iter()
        .filter(|(_, e)| e.terminal)
        .min_by_key(|(_, e)| e.updated_at)
        .map(|(k, _)| k.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::keys::generate_keypair;
    use crate::wallet::keystore::backup::encrypt_swap_backup;
    use crate::wallet::keystore::SwapRecord;

    #[tokio::test]
    async fn test_debounced_backup_persistence_coalesces_and_flushes_all_entries() {
        let dir = std::env::temp_dir().join(format!("truswap_bkp_debounce_{}", rand::random::<u64>()));
        let path = dir.join("swap_backups.dat");
        let store = SwapBackupStore::new();
        let now_secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        store.attach_and_load(path.clone(), now_secs).await.unwrap();
        let handle = store.clone().start_flush_loop();

        let kp = generate_keypair();
        for idx in 0..8u8 {
            let rec = SwapRecord {
                swap_id: [idx + 1; 32],
                secret: [idx + 2; 32],
                hash160: [idx + 3; 20],
                direction: 1,
                step: 3,
                status: 0,
                tru_atoms: 100_000_000,
                usdc_atomic: 1_000_000,
                timelock: (now_secs + 3600) as u32,
                created_at: now_secs,
                beneficiary: "0x1111111111111111111111111111111111111111".to_string(),
                account_index: 0,
            };
            let entry = encrypt_swap_backup(
                &rec,
                &Default::default(),
                &kp.priv_key,
                &kp.address,
                &kp.pub_key,
                "MAINNET_V1",
                now_secs,
            )
            .unwrap();
            store.upsert(entry, now_secs).await.unwrap();
        }

        // First write wrote immediately; remaining 7 must coalesce cleanly on explicit or debounced flush
        assert!(path.exists());
        assert!(store.is_dirty());
        let flushed = store.flush_if_dirty().await.unwrap();
        assert!(flushed);
        assert!(!store.is_dirty());

        let reloaded = SwapBackupStore::new();
        let count = reloaded.attach_and_load(path.clone(), now_secs).await.unwrap();
        assert_eq!(count, 8);

        handle.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_security_h7_backup_domain_enforced_when_pinned() {
        let store = SwapBackupStore::new();
        let now_secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let kp = generate_keypair();
        let rec = SwapRecord {
            swap_id: [1u8; 32],
            secret: [2u8; 32],
            hash160: [3u8; 20],
            direction: 1,
            step: 3,
            status: 0,
            tru_atoms: 100_000_000,
            usdc_atomic: 1_000_000,
            timelock: (now_secs + 3600) as u32,
            created_at: now_secs,
            beneficiary: "0x1111111111111111111111111111111111111111".to_string(),
            account_index: 0,
        };
        let entry = encrypt_swap_backup(
            &rec,
            &Default::default(),
            &kp.priv_key,
            &kp.address,
            &kp.pub_key,
            "OTHER_DOMAIN",
            now_secs,
        )
        .unwrap();
        let err = store
            .upsert_for_domain(entry.clone(), Some("MAINNET_V1"), now_secs)
            .await
            .unwrap_err();
        assert!(err.contains("domain mismatch"));

        let good_entry = encrypt_swap_backup(
            &rec,
            &Default::default(),
            &kp.priv_key,
            &kp.address,
            &kp.pub_key,
            "MAINNET_V1",
            now_secs,
        )
        .unwrap();
        assert!(store
            .upsert_for_domain(good_entry, Some("MAINNET_V1"), now_secs)
            .await
            .is_ok());
    }
}
