use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::time::{Duration, Instant};
use tokio::sync::broadcast;
use tracing::{debug, info, warn};
use zeroize::Zeroize;

use crate::relay::crypto::normalize_to_tru_address;
use crate::relay::protocol::{ClientMessage, SwapBackupEntry};
use crate::swap::engine::SwapEngine;
use crate::wallet::keystore::backup::{
    build_signed_fetch_backups_payload, decrypt_swap_backup, encrypt_swap_backup,
    merge_backup_payload_into_records, BackupSwapHints,
};

const TERMINAL_BACKUP_WINDOW_SECS: u64 = 14 * 86_400;
/// Maximum encrypted `UpsertSwapBackup` messages sent per sync tick.
pub const MAX_BACKUPS_PER_SYNC_BATCH: usize = 8;
/// Sliding-window cap beneath Relay's per-owner rate limit (32 per 10s fixed window).
pub const MAX_BACKUPS_PER_WINDOW: usize = 24;
/// Sliding window duration (> Relay's 10s bucket to absorb minor scheduling jitter).
pub const BACKUP_RATE_WINDOW: Duration = Duration::from_secs(11);

/// Tracks sent backup fingerprints, recent send timestamps, and per-record rejection backoff.
#[derive(Default)]
pub struct BackupSyncState {
    pub sent_fingerprints: HashMap<(u32, [u8; 20]), u64>,
    pub recent_send_times: VecDeque<Instant>,
    pub last_batch_keys: Vec<(u32, [u8; 20])>,
    pub rejected_until: HashMap<(u32, [u8; 20]), Instant>,
}

impl BackupSyncState {
    /// Applies backoff to the most recent batch on rejection instead of clearing ALL sent fingerprints
    /// (prevents a single rejected record from starving records #9..N indefinitely).
    pub fn handle_upsert_rejection(&mut self, is_rate_limited: bool) {
        let backoff = if is_rate_limited {
            Duration::from_secs(12)
        } else {
            Duration::from_secs(60)
        };
        let until = Instant::now() + backoff;
        for key in self.last_batch_keys.drain(..) {
            self.sent_fingerprints.remove(&key);
            self.rejected_until.insert(key, until);
        }
    }

    /// Prunes expired send timestamps and returns how many backups can be sent right now.
    pub fn available_batch_quota(&mut self, now: Instant) -> usize {
        self.rejected_until.retain(|_, until| *until > now);
        while let Some(&front) = self.recent_send_times.front() {
            if now.saturating_duration_since(front) >= BACKUP_RATE_WINDOW {
                self.recent_send_times.pop_front();
            } else {
                break;
            }
        }
        MAX_BACKUPS_PER_WINDOW
            .saturating_sub(self.recent_send_times.len())
            .min(MAX_BACKUPS_PER_SYNC_BATCH)
    }
}

/// Classifies a decrypted backup `base_swap_id` hint as `(should_record, is_confirmed)` while
/// filtering out placeholder Relay `order_id = sha256(secret)` values before counter-chain lock confirmation.
pub(crate) fn classify_backup_base_swap_id(
    payload: &crate::wallet::keystore::backup::BackupSwapPayloadV1,
    bs_id: &str,
) -> (bool, bool) {
    let clean_bs = crate::core::strip_0x_prefix(bs_id).trim().to_lowercase();
    if clean_bs.is_empty() || clean_bs.chars().all(|c| c == '0') {
        return (false, false);
    }
    if payload.secret != [0u8; 32] {
        let placeholder = hex::encode(crate::core::keys::sha256(&payload.secret));
        if clean_bs == placeholder {
            return (false, false);
        }
    }
    let is_confirmed = payload.step >= 4
        || payload.direction == 2
        || payload
            .base_lock_tx
            .as_deref()
            .is_some_and(|tx| !tx.trim().is_empty());
    (true, is_confirmed)
}

fn current_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn fingerprint_record(r: &crate::wallet::keystore::SwapRecord, hints: &BackupSwapHints) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    r.swap_id.hash(&mut hasher);
    r.secret.hash(&mut hasher);
    r.hash160.hash(&mut hasher);
    r.direction.hash(&mut hasher);
    r.step.hash(&mut hasher);
    r.status.hash(&mut hasher);
    r.tru_atoms.hash(&mut hasher);
    r.usdc_atomic.hash(&mut hasher);
    r.timelock.hash(&mut hasher);
    r.created_at.hash(&mut hasher);
    r.beneficiary.hash(&mut hasher);
    hints.base_swap_id.hash(&mut hasher);
    hints.base_lock_tx.hash(&mut hasher);
    hints.tru_lock_tx.hash(&mut hasher);
    hints.taker_address.hash(&mut hasher);
    hints.counterparty_pubkey.hash(&mut hasher);
    hasher.finish()
}

/// Builds signed `FetchSwapBackups` requests for all accounts currently present in the local vault.
pub async fn build_fetch_backup_messages(swap_engine: &SwapEngine) -> Vec<ClientMessage> {
    let domain = swap_engine.ctx.relay_domain().await;
    let now_secs = current_unix_secs();
    let mut out = Vec::new();

    let mut accounts_keys = Vec::new();
    {
        let mut vault = swap_engine.vault.lock().await;
        if let Ok(accounts) = vault.get_accounts() {
            for acc in accounts {
                if let Ok((priv_k, addr, _pub_k)) = vault.get_account_tru_key(acc.index) {
                    accounts_keys.push((priv_k, addr));
                }
            }
        }
    }

    for (mut priv_k, addr) in accounts_keys {
        match build_signed_fetch_backups_payload(&priv_k, &addr, &domain, now_secs) {
            Ok(payload) => out.push(ClientMessage::FetchSwapBackups(payload)),
            Err(e) => warn!("[E2EE-BACKUP] Failed signing FetchSwapBackups for {}: {}", addr, e),
        }
        priv_k.zeroize();
    }

    out
}

/// Encrypts any created/updated active or recent terminal `SwapRecord`s whose fingerprint changed
/// since `state.sent_fingerprints` was last updated, bounded by the sliding-window budget.
pub async fn collect_dirty_backup_messages(
    swap_engine: &SwapEngine,
    state: &mut BackupSyncState,
) -> Vec<ClientMessage> {
    let now_inst = Instant::now();
    let batch_limit = state.available_batch_quota(now_inst);
    if batch_limit == 0 {
        return Vec::new();
    }

    let domain = swap_engine.ctx.relay_domain().await;
    let now_secs = current_unix_secs();

    let base_swap_map = swap_engine.orderbook.get_all_base_swap_ids().await;
    let base_lock_map = swap_engine.orderbook.get_all_base_lock_txs().await;
    let tru_lock_map = swap_engine.orderbook.get_all_tru_lock_txs().await;
    let taker_map = swap_engine.orderbook.get_all_taker_base_addresses().await;

    let (mut records, account_keys, vault_cp_pubkeys) = {
        let mut vault = swap_engine.vault.lock().await;
        let recs = vault.load_records().unwrap_or_default();
        let cp_pks = vault.all_counterparty_pubkeys();
        let mut keys: HashMap<u32, ([u8; 32], String, [u8; 33])> = HashMap::new();
        if let Ok(accounts) = vault.get_accounts() {
            for acc in accounts {
                if let Ok(tuple) = vault.get_account_tru_key(acc.index) {
                    keys.insert(acc.index, tuple);
                }
            }
        }
        (recs, keys, cp_pks)
    };

    // Sync active swaps (status == 0) first, then newest records descending.
    records.sort_by_key(|r| (if r.status == 0 { 0u8 } else { 1u8 }, std::cmp::Reverse(r.created_at)));

    let mut messages = Vec::new();
    let mut batch_keys = Vec::new();
    for rec in records {
        if messages.len() >= batch_limit {
            break;
        }
        if rec.hash160 == [0u8; 20] {
            continue;
        }
        let is_terminal = rec.status == 1 || rec.status == 2;
        if is_terminal && now_secs.saturating_sub(rec.created_at) > TERMINAL_BACKUP_WINDOW_SECS {
            continue;
        }

        // Strict account binding (P1-2): never encrypt a record under another account's key!
        let Some((priv_k, tru_addr, tru_pub)) = account_keys.get(&rec.account_index) else {
            continue;
        };
        let fp_key = (rec.account_index, rec.hash160);
        if state.rejected_until.get(&fp_key).is_some_and(|&until| until > now_inst) {
            continue;
        }

        let clean_hash = hex::encode(rec.hash160).to_lowercase();
        let cp_pubkey = match vault_cp_pubkeys.get(&rec.hash160).cloned() {
            Some(pk) => Some(pk),
            None if rec.direction == 1 => {
                swap_engine
                    .orderbook
                    .get_counterparty_claim_pubkey(&clean_hash, Some(tru_pub))
                    .await
            }
            None => None,
        };
        let hints = BackupSwapHints {
            base_swap_id: base_swap_map.get(&clean_hash).cloned(),
            base_lock_tx: base_lock_map.get(&clean_hash).cloned(),
            tru_lock_tx: tru_lock_map.get(&clean_hash).cloned(),
            taker_address: taker_map.get(&clean_hash).cloned(),
            counterparty_pubkey: cp_pubkey,
        };

        let fp = fingerprint_record(&rec, &hints);
        if state.sent_fingerprints.get(&fp_key).copied() == Some(fp) {
            continue;
        }

        match encrypt_swap_backup(&rec, &hints, priv_k, tru_addr, tru_pub, &domain, now_secs) {
            Ok(entry) => {
                state.sent_fingerprints.insert(fp_key, fp);
                state.recent_send_times.push_back(now_inst);
                batch_keys.push(fp_key);
                messages.push(ClientMessage::UpsertSwapBackup(entry));
            }
            Err(e) => warn!(
                "[E2EE-BACKUP] Failed encrypting backup for {}: {}",
                clean_hash, e
            ),
        }
    }
    if !batch_keys.is_empty() {
        state.last_batch_keys = batch_keys;
    }

    for (_, (mut priv_k, _, _)) in account_keys {
        priv_k.zeroize();
    }

    messages
}

/// Decrypts a received `SwapBackupsSnapshot`, merges any missing or newer records into the local vault,
/// and populates orderbook runtime hints so autonomous engines resume immediately after restore.
pub async fn apply_backup_snapshot_to_engine(
    owner_address: &str,
    entries: &[SwapBackupEntry],
    swap_engine: &SwapEngine,
    ui_events: &broadcast::Sender<serde_json::Value>,
) -> usize {
    if entries.is_empty() {
        return 0;
    }

    let target_owner = normalize_to_tru_address(owner_address);
    let mut matched_account: Option<(u32, [u8; 32], String, [u8; 33])> = None;
    {
        let mut vault = swap_engine.vault.lock().await;
        if let Ok(accounts) = vault.get_accounts() {
            for acc in accounts {
                if normalize_to_tru_address(&acc.address) == target_owner {
                    if let Ok((priv_k, addr, pub_k)) = vault.get_account_tru_key(acc.index) {
                        matched_account = Some((acc.index, priv_k, addr, pub_k));
                        break;
                    }
                }
            }
        }
    }

    let Some((acc_idx, mut priv_k, tru_addr, tru_pub)) = matched_account else {
        debug!(
            "[E2EE-BACKUP] Ignoring snapshot for unknown local account {}",
            target_owner
        );
        return 0;
    };

    let expected_domain = swap_engine.ctx.relay_domain().await;
    let mut decrypted = Vec::new();
    for entry in entries {
        match decrypt_swap_backup(entry, &priv_k, &tru_addr, &tru_pub, &expected_domain) {
            Ok(payload) => decrypted.push(payload),
            Err(e) => warn!(
                "[E2EE-BACKUP] Failed decrypting entry {} for {}: {}",
                entry.record_id, target_owner, e
            ),
        }
    }
    priv_k.zeroize();

    if decrypted.is_empty() {
        return 0;
    }

    let mut applied = 0usize;
    {
        let mut vault = swap_engine.vault.lock().await;
        if let Ok(mut records) = vault.load_records() {
            let mut any_changed = false;
            for payload in &decrypted {
                if merge_backup_payload_into_records(&mut records, payload, acc_idx) {
                    any_changed = true;
                    applied += 1;
                }
                if let Some(ref pk) = payload.counterparty_pubkey {
                    if let Some(valid_pk) = crate::core::keys::validate_compressed_tru_pubkey_hex(pk, None) {
                        if vault.get_counterparty_pubkey(&payload.hash160).as_deref() != Some(valid_pk.as_str()) {
                            vault.counterparty_pubkeys.insert(payload.hash160, valid_pk);
                            any_changed = true;
                        }
                    }
                }
            }
            if any_changed {
                if let Err(e) = vault.save_records(&records) {
                    warn!("[E2EE-BACKUP] Failed saving merged backup records: {}", e);
                }
            }
        }
    }

    // Restore volatile orderbook hints so Base/Solana/TRU automation and UI reflect recovered swap state right away
    for payload in &decrypted {
        let clean_hash = hex::encode(payload.hash160).to_lowercase();
        if let Some(ref pk) = payload.counterparty_pubkey {
            if let Some(valid_pk) = crate::core::keys::validate_compressed_tru_pubkey_hex(pk, None) {
                swap_engine.orderbook.register_pubkey(&valid_pk).await;
                if payload.direction == 1 && payload.secret == [0u8; 32] {
                    swap_engine.orderbook.set_maker_pubkey(&clean_hash, &valid_pk).await;
                } else {
                    swap_engine.orderbook.set_taker_pubkey(&clean_hash, &valid_pk).await;
                }
            }
        }
        // Security [H-2]: only register secrets in orderbook when this node is the Seller (direction == 1)
        // whose swap has already observed a revealed counterparty secret. Restoring a Maker Buyer's
        // unrevealed secret into orderbook.secrets would bypass safe_claim_min_timelock.
        if payload.direction == 1 && payload.secret != [0u8; 32] {
            swap_engine
                .orderbook
                .register_secret(&clean_hash, &hex::encode(payload.secret))
                .await;
        }
        if let Some(ref bs_id) = payload.base_swap_id {
            let (should_record, is_confirmed) = classify_backup_base_swap_id(payload, bs_id);
            if is_confirmed {
                swap_engine
                    .orderbook
                    .record_confirmed_base_swap_id(&clean_hash, bs_id)
                    .await;
            } else if should_record {
                swap_engine
                    .orderbook
                    .record_base_swap_id(&clean_hash, bs_id)
                    .await;
            }
        }
        if let Some(ref bl_tx) = payload.base_lock_tx {
            if !bl_tx.is_empty() {
                swap_engine
                    .orderbook
                    .record_base_lock_tx(&clean_hash, bl_tx)
                    .await;
            }
        }
        if let Some(ref tl_tx) = payload.tru_lock_tx {
            if !tl_tx.is_empty() {
                swap_engine
                    .orderbook
                    .record_tru_lock_tx(&clean_hash, tl_tx)
                    .await;
            }
        }
        if let Some(ref taker_addr) = payload.taker_address {
            if !taker_addr.is_empty() {
                swap_engine
                    .orderbook
                    .set_taker_base(&clean_hash, taker_addr)
                    .await;
            }
        }
    }

    if applied > 0 {
        info!(
            "[E2EE-BACKUP] Restored/updated {} SwapRecord(s) for {} from Relay zero-trust backup",
            applied, target_owner
        );
        let _ = ui_events.send(serde_json::json!({
            "type": "swap_backups_restored",
            "data": {
                "owner_address": target_owner,
                "restored_count": applied,
            }
        }));
    }

    applied
}

#[cfg(test)]
mod tests {
    use super::{
        collect_dirty_backup_messages, BackupSyncState, BACKUP_RATE_WINDOW,
        MAX_BACKUPS_PER_SYNC_BATCH, MAX_BACKUPS_PER_WINDOW,
    };
    use crate::swap::engine::SwapEngine;
    use crate::swap::orderbook::Orderbook;
    use crate::tru_p2p::client::TruP2PNode;
    use crate::tui::TuiManager;
    use crate::wallet::keystore::{EncryptedVault, SwapRecord};
    use crate::wallet::vault::TruLiteClient;
    use std::sync::Arc;
    use tokio::sync::Mutex;

    #[tokio::test]
    async fn test_collect_dirty_backup_messages_batches_and_prioritizes_active() {
        assert_eq!(MAX_BACKUPS_PER_SYNC_BATCH, 8);
        assert_eq!(MAX_BACKUPS_PER_WINDOW, 24);
        let temp_dir = std::env::temp_dir().join(format!("sync_bkp_batch_{}", rand::random::<u64>()));
        let mut vault_raw = EncryptedVault::open(&temp_dir).expect("open vault");
        vault_raw.get_or_create_wallet().expect("init wallet");

        let now_secs = super::current_unix_secs();
        let mut recs = Vec::with_capacity(30);
        // 25 newer terminal records
        for i in 0..25u8 {
            let mut h = [0u8; 20];
            h[0] = 0x10;
            h[19] = i + 1;
            recs.push(SwapRecord {
                swap_id: [i + 1; 32],
                secret: [0u8; 32],
                hash160: h,
                direction: 1,
                step: 4,
                status: 1,
                tru_atoms: 10_000_000,
                usdc_atomic: 1_000_000,
                timelock: (now_secs as u32) + 3600,
                created_at: now_secs.saturating_sub(100) + i as u64,
                beneficiary: String::new(),
                account_index: 0,
            });
        }
        // 5 older active records — must still sort ahead of terminal records into batch 1
        let mut active_hashes = Vec::new();
        for i in 0..5u8 {
            let mut h = [0u8; 20];
            h[0] = 0x20;
            h[19] = i + 1;
            active_hashes.push(h);
            recs.push(SwapRecord {
                swap_id: [0x80 + i; 32],
                secret: [0u8; 32],
                hash160: h,
                direction: 2,
                step: 2,
                status: 0,
                tru_atoms: 10_000_000,
                usdc_atomic: 1_000_000,
                timelock: (now_secs as u32) + 7200,
                created_at: now_secs.saturating_sub(500) + i as u64,
                beneficiary: String::new(),
                account_index: 0,
            });
        }
        vault_raw.save_records(&recs).expect("save records");

        let vault = Arc::new(Mutex::new(vault_raw));
        let p2p = Arc::new(TruP2PNode::new(vec![]));
        let tru_client = Arc::new(TruLiteClient::new(p2p, vault.clone()));
        let orderbook = Arc::new(Orderbook::new());
        let tui = Arc::new(TuiManager::new(String::new(), String::new(), String::new(), "test".into()));
        let engine = SwapEngine::new(vault, tru_client, orderbook, tui);

        let mut state = BackupSyncState::default();
        let b1 = collect_dirty_backup_messages(&engine, &mut state).await;
        assert_eq!(b1.len(), 8);
        assert_eq!(state.sent_fingerprints.len(), 8);
        for ah in &active_hashes {
            assert!(state.sent_fingerprints.contains_key(&(0, *ah)), "active swap must be included in first backup batch");
        }

        let b2 = collect_dirty_backup_messages(&engine, &mut state).await;
        assert_eq!(b2.len(), 8);
        assert_eq!(state.sent_fingerprints.len(), 16);

        let b3 = collect_dirty_backup_messages(&engine, &mut state).await;
        assert_eq!(b3.len(), 8);
        assert_eq!(state.sent_fingerprints.len(), 24);

        // Sliding window budget (24 per 11s) blocks 4th immediate burst
        let b4_throttled = collect_dirty_backup_messages(&engine, &mut state).await;
        assert_eq!(b4_throttled.len(), 0);
        assert_eq!(state.sent_fingerprints.len(), 24);

        // Once the window expires, remaining 6 dirty backups flush cleanly
        assert_eq!(
            state.available_batch_quota(std::time::Instant::now() + BACKUP_RATE_WINDOW + std::time::Duration::from_secs(1)),
            MAX_BACKUPS_PER_SYNC_BATCH
        );
        let b5 = collect_dirty_backup_messages(&engine, &mut state).await;
        assert_eq!(b5.len(), 6);
        assert_eq!(state.sent_fingerprints.len(), 30);

        let b6 = collect_dirty_backup_messages(&engine, &mut state).await;
        assert_eq!(b6.len(), 0);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_classify_backup_base_swap_id_rejects_placeholder_order_id() {
        let secret = [0x55u8; 32];
        let hash160 = crate::core::keys::hash160(&secret);
        let placeholder_sid = format!("0x{}", hex::encode(crate::core::keys::sha256(&secret)));
        let real_sid = format!("0x{}", hex::encode([0xabu8; 32]));

        let mk_payload = |dir: u8, step: u8, sec: [u8; 32], bl_tx: Option<&str>| {
            crate::wallet::keystore::backup::BackupSwapPayloadV1 {
                version: 1,
                swap_id: [0x11u8; 32],
                secret: sec,
                hash160,
                direction: dir,
                step,
                status: 0,
                tru_atoms: 25_000_000,
                usdc_atomic: 500_000,
                timelock: 1_800_000_000,
                created_at: 1_700_000_000,
                beneficiary: String::new(),
                updated_at: 1_700_000_010,
                base_swap_id: None,
                base_lock_tx: bl_tx.map(str::to_string),
                tru_lock_tx: None,
                taker_address: None,
                counterparty_pubkey: None,
            }
        };

        let p_maker_seller = mk_payload(1, 3, secret, None);
        assert_eq!(super::classify_backup_base_swap_id(&p_maker_seller, &placeholder_sid), (false, false));
        assert_eq!(super::classify_backup_base_swap_id(&p_maker_seller, ""), (false, false));
        assert_eq!(super::classify_backup_base_swap_id(&p_maker_seller, "0x0000"), (false, false));
        assert_eq!(super::classify_backup_base_swap_id(&p_maker_seller, &real_sid), (true, false));

        let p_with_lock_tx = mk_payload(1, 3, secret, Some("0x0a1f3ef8"));
        assert_eq!(super::classify_backup_base_swap_id(&p_with_lock_tx, &real_sid), (true, true));

        let p_buyer = mk_payload(2, 3, [0u8; 32], None);
        assert_eq!(super::classify_backup_base_swap_id(&p_buyer, &real_sid), (true, true));

        let p_settled = mk_payload(1, 4, secret, None);
        assert_eq!(super::classify_backup_base_swap_id(&p_settled, &real_sid), (true, true));
    }
}
