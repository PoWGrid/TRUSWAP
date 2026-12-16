use std::net::IpAddr;
use tracing::warn;

use crate::relay::protocol::{FetchSwapBackupsPayload, RelayBroadcastEvent, SwapBackupEntry};
use super::types::RelayServerContext;

fn current_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub async fn handle_upsert_swap_backup(
    ctx: &RelayServerContext,
    client_ip: IpAddr,
    entry: SwapBackupEntry,
) -> RelayBroadcastEvent {
    // 1. Pre-signature: enforce ONLY per-IP rate limit (blocks unauthenticated per-owner bucket poisoning)
    if let Err(reason) = ctx.guard.check_backup_upsert_ip_rate(client_ip) {
        warn!(
            "[RELAY-BACKUP] Rate-limited UpsertSwapBackup from {} ({}): {}",
            client_ip, entry.owner_address, reason
        );
        return RelayBroadcastEvent::Error {
            code: "RATE_LIMITED".to_string(),
            message: reason.to_string(),
        };
    }

    let now_secs = current_unix_secs();
    let owner = entry.owner_address.clone();
    let record_id = entry.record_id.clone();
    let updated_at = entry.updated_at;
    let domain = ctx.relay_domain();

    // 2. Cryptographic signature & freshness authentication BEFORE charging per-owner rate limit
    if let Err(e) = crate::relay::state::SwapBackupStore::verify_upsert_auth(
        &entry,
        Some(&domain),
        now_secs,
    ) {
        warn!("[RELAY-BACKUP] Rejected unauthenticated UpsertSwapBackup: {}", e);
        return RelayBroadcastEvent::Error {
            code: "BACKUP_UPSERT_REJECTED".to_string(),
            message: e,
        };
    }

    // 3. Post-signature: enforce per-owner rate limit on the authenticated wallet
    if let Err(reason) = ctx.guard.check_backup_upsert_owner_rate(&owner) {
        warn!(
            "[RELAY-BACKUP] Owner rate-limited UpsertSwapBackup from {} ({}): {}",
            client_ip, owner, reason
        );
        return RelayBroadcastEvent::Error {
            code: "RATE_LIMITED".to_string(),
            message: reason.to_string(),
        };
    }

    // 4. Sybil owner-bucket exhaustion guard (P0-3): when creating a brand-new owner bucket from
    // an unfunded/inactive TRU wallet, enforce a strict per-IP new-owner budget.
    if !ctx.orderbook.backup_store.has_owner_bucket(&owner, &domain).await {
        let owner_norm = crate::relay::crypto::normalize_to_tru_address(&owner);
        let is_active_or_funded = ctx.utxo_guard.get_spendable_balance(&owner_norm).await > 0
            || ctx.orderbook.tru_maker_index.read().await.contains_key(&owner_norm)
            || ctx.orderbook.taker_allocations_tru.read().await.contains_key(&owner_norm);
        if !is_active_or_funded {
            if let Err(reason) = ctx.guard.check_backup_new_owner_ip_rate(client_ip) {
                warn!(
                    "[RELAY-BACKUP] New unfunded owner bucket rate-limited from {} ({}): {}",
                    client_ip, owner_norm, reason
                );
                return RelayBroadcastEvent::Error {
                    code: "RATE_LIMITED".to_string(),
                    message: reason.to_string(),
                };
            }
        }
    }

    match ctx
        .orderbook
        .backup_store
        .upsert_verified_for_domain(entry, now_secs)
        .await
    {
        Ok(()) => RelayBroadcastEvent::SwapBackupAck {
            owner_address: owner,
            record_id,
            updated_at,
        },
        Err(e) => {
            warn!("[RELAY-BACKUP] Rejected UpsertSwapBackup: {}", e);
            RelayBroadcastEvent::Error {
                code: "BACKUP_UPSERT_REJECTED".to_string(),
                message: e,
            }
        }
    }
}

pub async fn handle_fetch_swap_backups(
    ctx: &RelayServerContext,
    client_ip: IpAddr,
    payload: FetchSwapBackupsPayload,
) -> RelayBroadcastEvent {
    // 1. Pre-signature: enforce ONLY per-IP rate limit (blocks unauthenticated per-owner bucket poisoning)
    if let Err(reason) = ctx.guard.check_backup_fetch_ip_rate(client_ip) {
        warn!(
            "[RELAY-BACKUP] Rate-limited FetchSwapBackups from {} ({}): {}",
            client_ip, payload.owner_address, reason
        );
        return RelayBroadcastEvent::Error {
            code: "RATE_LIMITED".to_string(),
            message: reason.to_string(),
        };
    }

    let now_secs = current_unix_secs();
    let owner = payload.owner_address.clone();
    let domain = ctx.relay_domain();

    // 2. Cryptographic signature & freshness authentication BEFORE charging per-owner rate limit
    if let Err(e) = crate::relay::state::SwapBackupStore::verify_fetch_auth(
        &payload,
        Some(&domain),
        now_secs,
    ) {
        warn!("[RELAY-BACKUP] Rejected unauthenticated FetchSwapBackups: {}", e);
        return RelayBroadcastEvent::Error {
            code: "BACKUP_FETCH_REJECTED".to_string(),
            message: e,
        };
    }

    // 3. Post-signature: enforce per-owner rate limit on the authenticated wallet
    if let Err(reason) = ctx.guard.check_backup_fetch_owner_rate(&owner) {
        warn!(
            "[RELAY-BACKUP] Owner rate-limited FetchSwapBackups from {} ({}): {}",
            client_ip, owner, reason
        );
        return RelayBroadcastEvent::Error {
            code: "RATE_LIMITED".to_string(),
            message: reason.to_string(),
        };
    }

    let entries = ctx
        .orderbook
        .backup_store
        .fetch_verified(&owner, &domain, now_secs)
        .await;
    RelayBroadcastEvent::SwapBackupsSnapshot {
        owner_address: owner,
        entries,
    }
}
