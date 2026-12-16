use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const MAX_WS_FRAME_BYTES: usize = 16_384;
pub const MAX_CONCURRENT_PER_IP: usize = 64;
pub const MAX_CONCURRENT_LOOPBACK_IP: usize = 256;
pub const SUBMISSION_COOLDOWN_MILLIS: u128 = 500;
pub const TAKE_COOLDOWN_MILLIS: u128 = 500;
pub const BACKUP_UPSERT_WINDOW_SECS: u64 = 10;
pub const BACKUP_UPSERT_MAX_PER_IP: u32 = 64;
pub const BACKUP_UPSERT_MAX_PER_OWNER: u32 = 32;
pub const BACKUP_NEW_OWNER_WINDOW_SECS: u64 = 3600;
pub const BACKUP_NEW_OWNER_MAX_PER_IP: u32 = 8;
pub const BACKUP_FETCH_WINDOW_SECS: u64 = 10;
pub const BACKUP_FETCH_MAX_PER_IP: u32 = 32;
pub const BACKUP_FETCH_MAX_PER_OWNER: u32 = 16;
pub const CHAIN_BATCH_WINDOW_SECS: u64 = 10;
pub const CHAIN_BATCH_MAX_PER_IP: u32 = 20;
pub const SUBMIT_IP_WINDOW_SECS: u64 = 10;
pub const SUBMIT_IP_MAX_PER_WINDOW: u32 = 20;
pub const EXPLORER_IP_WINDOW_SECS: u64 = 10;
pub const EXPLORER_IP_MAX_PER_WINDOW: u32 = 120;
pub const WS_CONTROL_WINDOW_SECS: u64 = 10;
pub const WS_CONTROL_MAX_PER_WINDOW: u32 = 60;
pub const CHAIN_BATCH_MAX_CONCURRENT: usize = 4;

/// Normalizes client IP addresses for rate limiting and grief tracking:
/// - Unwraps IPv4-mapped IPv6 (`::ffff:1.2.3.4`) into IPv4.
/// - Masks non-loopback IPv6 addresses to `/64` so rotating IIDs within a `/64` cannot bypass quotas.
pub(crate) fn normalize_rate_limit_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                IpAddr::V4(v4)
            } else if v6.is_loopback() {
                IpAddr::V6(v6)
            } else {
                let s = v6.segments();
                IpAddr::V6(Ipv6Addr::new(s[0], s[1], s[2], s[3], 0, 0, 0, 0))
            }
        }
        v4 => v4,
    }
}

/// Tunes Linux kernel file descriptor limits up to 1,048,576 for ultrablazing performance
#[cfg(target_os = "linux")]
pub fn tune_kernel_limits() {
    unsafe {
        let rlimit = libc::rlimit {
            rlim_cur: 1_048_576,
            rlim_max: 1_048_576,
        };
        if libc::setrlimit(libc::RLIMIT_NOFILE, &rlimit) != 0 {
            tracing::warn!("[RELAY-PROTECT] Could not set RLIMIT_NOFILE to 1M, running on default OS limits");
        } else {
            tracing::info!("[RELAY-PROTECT] System file descriptor limit successfully elevated to 1,048,576");
        }
    }
}

#[cfg(not(target_os = "linux"))]
pub fn tune_kernel_limits() {
    // Non-Linux platforms do not require setrlimit
}

pub struct ConnectionGuard {
    pub max_clients: usize,
    pub active_clients: AtomicUsize,
    ip_connections: Mutex<HashMap<IpAddr, usize>>,
    submission_timestamps: Mutex<HashMap<String, Instant>>,
    take_timestamps: Mutex<HashMap<String, Instant>>,
    submit_ip_windows: Mutex<HashMap<IpAddr, (Instant, u32)>>,
    backup_upsert_ip_windows: Mutex<HashMap<IpAddr, (Instant, u32)>>,
    backup_upsert_owner_windows: Mutex<HashMap<String, (Instant, u32)>>,
    backup_new_owner_ip_windows: Mutex<HashMap<IpAddr, (Instant, u32)>>,
    backup_fetch_ip_windows: Mutex<HashMap<IpAddr, (Instant, u32)>>,
    backup_fetch_owner_windows: Mutex<HashMap<String, (Instant, u32)>>,
    chain_batch_ip_windows: Mutex<HashMap<IpAddr, (Instant, u32)>>,
    explorer_ip_windows: Mutex<HashMap<IpAddr, (Instant, u32)>>,
    ws_control_ip_windows: Mutex<HashMap<IpAddr, (Instant, u32)>>,
    pub chain_batch_semaphore: Arc<tokio::sync::Semaphore>,
    last_sub_cleanup: Mutex<Instant>,
    last_take_cleanup: Mutex<Instant>,
}

impl ConnectionGuard {
    pub fn new(max_clients: usize) -> Arc<Self> {
        let now = Instant::now();
        Arc::new(Self {
            max_clients,
            active_clients: AtomicUsize::new(0),
            ip_connections: Mutex::new(HashMap::new()),
            submission_timestamps: Mutex::new(HashMap::new()),
            take_timestamps: Mutex::new(HashMap::new()),
            submit_ip_windows: Mutex::new(HashMap::new()),
            backup_upsert_ip_windows: Mutex::new(HashMap::new()),
            backup_upsert_owner_windows: Mutex::new(HashMap::new()),
            backup_new_owner_ip_windows: Mutex::new(HashMap::new()),
            backup_fetch_ip_windows: Mutex::new(HashMap::new()),
            backup_fetch_owner_windows: Mutex::new(HashMap::new()),
            chain_batch_ip_windows: Mutex::new(HashMap::new()),
            explorer_ip_windows: Mutex::new(HashMap::new()),
            ws_control_ip_windows: Mutex::new(HashMap::new()),
            chain_batch_semaphore: Arc::new(tokio::sync::Semaphore::new(CHAIN_BATCH_MAX_CONCURRENT)),
            last_sub_cleanup: Mutex::new(now),
            last_take_cleanup: Mutex::new(now),
        })
    }

    fn concurrent_limit_for_ip(ip: IpAddr) -> usize {
        if ip.is_loopback() {
            MAX_CONCURRENT_LOOPBACK_IP
        } else {
            MAX_CONCURRENT_PER_IP
        }
    }

    /// Checks whether connection capacity and IP quotas allow a new connection without incrementing.
    pub fn check_capacity(&self, ip: IpAddr) -> Result<(), &'static str> {
        let norm_ip = normalize_rate_limit_ip(ip);
        let current_total = self.active_clients.load(Ordering::Relaxed);
        if current_total >= self.max_clients {
            return Err("Relay connection capacity reached (503 Service Unavailable)");
        }
        let ips = self.ip_connections.lock().unwrap_or_else(|e| e.into_inner());
        let limit = Self::concurrent_limit_for_ip(norm_ip);
        if let Some(&count) = ips.get(&norm_ip) {
            if count >= limit {
                return Err("Too many active connections from this IP address");
            }
        }
        Ok(())
    }

    /// Attempts to register a new incoming connection.
    /// Returns Ok(()) if within limits, or Err with reason if quota exceeded.
    pub fn acquire_connection(&self, ip: IpAddr) -> Result<(), &'static str> {
        let norm_ip = normalize_rate_limit_ip(ip);
        let current_total = self.active_clients.load(Ordering::Relaxed);
        if current_total >= self.max_clients {
            return Err("Relay connection capacity reached (503 Service Unavailable)");
        }

        let mut ips = self.ip_connections.lock().unwrap_or_else(|e| e.into_inner());
        let limit = Self::concurrent_limit_for_ip(norm_ip);
        let ip_count = ips.entry(norm_ip).or_insert(0);
        if *ip_count >= limit {
            return Err("Too many active connections from this IP address");
        }

        *ip_count += 1;
        self.active_clients.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    /// Releases a closed connection and decrements IP and total counters
    pub fn release_connection(&self, ip: IpAddr) {
        let norm_ip = normalize_rate_limit_ip(ip);
        let mut ips = self.ip_connections.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(count) = ips.get_mut(&norm_ip) {
            if *count > 1 {
                *count -= 1;
            } else {
                ips.remove(&norm_ip);
            }
            let mut curr = self.active_clients.load(Ordering::Relaxed);
            while curr > 0
                && self
                    .active_clients
                    .compare_exchange_weak(
                        curr,
                        curr - 1,
                        Ordering::Relaxed,
                        Ordering::Relaxed,
                    )
                    .is_err()
            {
                curr = self.active_clients.load(Ordering::Relaxed);
            }
        }
    }

    /// Validates submission rate limit per wallet address (anti-spam cooldown)
    pub fn check_submission_rate(&self, wallet_address: &str) -> Result<(), &'static str> {
        let clean_address = crate::relay::crypto::normalize_to_tru_address(wallet_address.trim()).to_lowercase();
        let mut subs = self.submission_timestamps.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();

        // Memory leak prevention: Evict stale entries older than 60 seconds at most once every 10s
        let mut last_clean = self.last_sub_cleanup.lock().unwrap_or_else(|e| e.into_inner());
        if now.duration_since(*last_clean).as_secs() >= 10 {
            *last_clean = now;
            subs.retain(|_, last_time| now.duration_since(*last_time).as_secs() < 60);
            if subs.len() > 8192 {
                let mut entries: Vec<(String, Instant)> = subs.iter().map(|(k, v)| (k.clone(), *v)).collect();
                entries.sort_by_key(|(_, ts)| *ts);
                for (k, _) in entries.into_iter().take(4096) {
                    subs.remove(&k);
                }
            }
        }

        if let Some(last_time) = subs.get(&clean_address) {
            if now.duration_since(*last_time).as_millis() < SUBMISSION_COOLDOWN_MILLIS {
                return Err("Order submission rate limit exceeded. Please wait a moment.");
            }
        }
        subs.insert(clean_address, now);
        Ok(())
    }

    /// Validates take order rate limit per taker address/identity (anti-spam / DOS cooldown)
    pub fn check_take_rate(&self, taker_identity: &str) -> Result<(), &'static str> {
        let clean_id = taker_identity.trim().to_lowercase();
        if clean_id.is_empty() {
            return Ok(());
        }
        let mut takes = self.take_timestamps.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();

        // Memory leak prevention: Evict stale entries older than 60 seconds at most once every 10s
        let mut last_clean = self.last_take_cleanup.lock().unwrap_or_else(|e| e.into_inner());
        if now.duration_since(*last_clean).as_secs() >= 10 {
            *last_clean = now;
            takes.retain(|_, last_time| now.duration_since(*last_time).as_secs() < 60);
            if takes.len() > 8192 {
                let mut entries: Vec<(String, Instant)> = takes.iter().map(|(k, v)| (k.clone(), *v)).collect();
                entries.sort_by_key(|(_, ts)| *ts);
                for (k, _) in entries.into_iter().take(4096) {
                    takes.remove(&k);
                }
            }
        }

        if let Some(last_time) = takes.get(&clean_id) {
            if now.duration_since(*last_time).as_millis() < TAKE_COOLDOWN_MILLIS {
                return Err("Take order rate limit exceeded. Please wait a moment.");
            }
        }
        takes.insert(clean_id, now);
        Ok(())
    }

    fn check_fixed_window<K: Eq + std::hash::Hash + Clone>(
        windows: &Mutex<HashMap<K, (Instant, u32)>>,
        key: K,
        window_secs: u64,
        max_per_window: u32,
        err_msg: &'static str,
    ) -> Result<(), &'static str> {
        let now = Instant::now();
        let window = Duration::from_secs(window_secs);
        let mut map = windows.lock().unwrap_or_else(|e| e.into_inner());
        if map.len() > 8192 {
            map.retain(|_, (started, _)| now.saturating_duration_since(*started) < window);
            if map.len() > 8192 {
                let mut entries: Vec<(K, Instant)> = map.iter().map(|(k, (ts, _))| (k.clone(), *ts)).collect();
                entries.sort_by_key(|(_, ts)| *ts);
                for (k, _) in entries.into_iter().take(4096) {
                    map.remove(&k);
                }
            }
        }
        let entry = map.entry(key).or_insert((now, 0));
        if now.saturating_duration_since(entry.0) >= window {
            *entry = (now, 1);
            return Ok(());
        }
        if entry.1 >= max_per_window {
            return Err(err_msg);
        }
        entry.1 = entry.1.saturating_add(1);
        Ok(())
    }

    /// Enforces fixed-window per-IP rate limits on `SubmitOrder` to prevent RPC semaphore exhaustion
    /// via freshly generated unfunded Sybil keypairs.
    pub fn check_submit_ip_rate(&self, client_ip: IpAddr) -> Result<(), &'static str> {
        let norm_ip = normalize_rate_limit_ip(client_ip);
        if norm_ip.is_loopback() {
            return Ok(());
        }
        Self::check_fixed_window(
            &self.submit_ip_windows,
            norm_ip,
            SUBMIT_IP_WINDOW_SECS,
            SUBMIT_IP_MAX_PER_WINDOW,
            "Order submission rate limit exceeded for IP. Please wait a moment.",
        )
    }

    /// Enforces fixed-window per-IP rate limits on signed WS control frames (`Heartbeat` / `CancelOrder`).
    pub fn check_ws_control_ip_rate(&self, client_ip: IpAddr) -> Result<(), &'static str> {
        let norm_ip = normalize_rate_limit_ip(client_ip);
        if norm_ip.is_loopback() {
            return Ok(());
        }
        Self::check_fixed_window(
            &self.ws_control_ip_windows,
            norm_ip,
            WS_CONTROL_WINDOW_SECS,
            WS_CONTROL_MAX_PER_WINDOW,
            "Control message rate limit exceeded for IP. Please slow down.",
        )
    }

    /// Enforces fixed-window per-IP rate limits for encrypted backup uploads (pre-signature check).
    pub fn check_backup_upsert_ip_rate(&self, client_ip: IpAddr) -> Result<(), &'static str> {
        let norm_ip = normalize_rate_limit_ip(client_ip);
        Self::check_fixed_window(
            &self.backup_upsert_ip_windows,
            norm_ip,
            BACKUP_UPSERT_WINDOW_SECS,
            BACKUP_UPSERT_MAX_PER_IP,
            "Backup upload rate limit exceeded for IP. Please slow down.",
        )
    }

    /// Enforces hourly per-IP quota on creating brand-new backup owner buckets for unfunded/inactive wallets.
    pub fn check_backup_new_owner_ip_rate(&self, client_ip: IpAddr) -> Result<(), &'static str> {
        let norm_ip = normalize_rate_limit_ip(client_ip);
        if norm_ip.is_loopback() {
            return Ok(());
        }
        Self::check_fixed_window(
            &self.backup_new_owner_ip_windows,
            norm_ip,
            BACKUP_NEW_OWNER_WINDOW_SECS,
            BACKUP_NEW_OWNER_MAX_PER_IP,
            "Too many new unfunded backup wallets created from this IP. Please try again later.",
        )
    }

    /// Enforces fixed-window per-owner rate limits for encrypted backup uploads (STRICTLY post-signature).
    pub fn check_backup_upsert_owner_rate(&self, owner_address: &str) -> Result<(), &'static str> {
        let owner_norm = crate::relay::crypto::normalize_to_tru_address(owner_address.trim());
        if !owner_norm.is_empty() {
            Self::check_fixed_window(
                &self.backup_upsert_owner_windows,
                owner_norm,
                BACKUP_UPSERT_WINDOW_SECS,
                BACKUP_UPSERT_MAX_PER_OWNER,
                "Backup upload rate limit exceeded for wallet. Please slow down.",
            )?;
        }
        Ok(())
    }

    /// Enforces fixed-window per-IP and per-owner rate limits for encrypted backup uploads.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn check_backup_upsert_rate(
        &self,
        client_ip: IpAddr,
        owner_address: &str,
    ) -> Result<(), &'static str> {
        self.check_backup_upsert_ip_rate(client_ip)?;
        self.check_backup_upsert_owner_rate(owner_address)
    }

    /// Enforces fixed-window per-IP rate limits for encrypted backup fetches (pre-signature check).
    pub fn check_backup_fetch_ip_rate(&self, client_ip: IpAddr) -> Result<(), &'static str> {
        let norm_ip = normalize_rate_limit_ip(client_ip);
        Self::check_fixed_window(
            &self.backup_fetch_ip_windows,
            norm_ip,
            BACKUP_FETCH_WINDOW_SECS,
            BACKUP_FETCH_MAX_PER_IP,
            "Backup fetch rate limit exceeded for IP. Please slow down.",
        )
    }

    /// Enforces fixed-window per-owner rate limits for encrypted backup fetches (STRICTLY post-signature).
    pub fn check_backup_fetch_owner_rate(&self, owner_address: &str) -> Result<(), &'static str> {
        let owner_norm = crate::relay::crypto::normalize_to_tru_address(owner_address.trim());
        if !owner_norm.is_empty() {
            Self::check_fixed_window(
                &self.backup_fetch_owner_windows,
                owner_norm,
                BACKUP_FETCH_WINDOW_SECS,
                BACKUP_FETCH_MAX_PER_OWNER,
                "Backup fetch rate limit exceeded for wallet. Please slow down.",
            )?;
        }
        Ok(())
    }

    /// Enforces fixed-window per-IP and per-owner rate limits for encrypted backup fetches.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn check_backup_fetch_rate(
        &self,
        client_ip: IpAddr,
        owner_address: &str,
    ) -> Result<(), &'static str> {
        self.check_backup_fetch_ip_rate(client_ip)?;
        self.check_backup_fetch_owner_rate(owner_address)
    }

    /// Enforces fixed-window per-IP rate limits for public Relay explorer HTTP endpoints.
    pub fn check_explorer_rate(&self, client_ip: IpAddr) -> Result<(), &'static str> {
        let norm_ip = normalize_rate_limit_ip(client_ip);
        if norm_ip.is_loopback() {
            return Ok(());
        }
        Self::check_fixed_window(
            &self.explorer_ip_windows,
            norm_ip,
            EXPLORER_IP_WINDOW_SECS,
            EXPLORER_IP_MAX_PER_WINDOW,
            "Explorer API rate limit exceeded. Please wait a moment.",
        )
    }

    /// Enforces fixed-window per-IP rate limits for expensive gzipped `/explorer/api/chain/blocks` exports.
    pub fn check_chain_batch_rate(&self, client_ip: IpAddr) -> Result<(), &'static str> {
        let norm_ip = normalize_rate_limit_ip(client_ip);
        if norm_ip.is_loopback() {
            return Ok(());
        }
        Self::check_fixed_window(
            &self.chain_batch_ip_windows,
            norm_ip,
            CHAIN_BATCH_WINDOW_SECS,
            CHAIN_BATCH_MAX_PER_IP,
            "Chain batch export rate limit exceeded. Please wait a few seconds.",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn test_connection_guard_release_underflow_prevention() {
        let guard = ConnectionGuard::new(10);
        let ip = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 100));
        let untracked_ip = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1));

        // Releasing on an empty guard should not underflow active_clients
        guard.release_connection(untracked_ip);
        assert_eq!(guard.active_clients.load(Ordering::Relaxed), 0);

        // Acquire 1 connection
        assert!(guard.acquire_connection(ip).is_ok());
        assert_eq!(guard.active_clients.load(Ordering::Relaxed), 1);

        // Release untracked IP should not decrement active_clients
        guard.release_connection(untracked_ip);
        assert_eq!(guard.active_clients.load(Ordering::Relaxed), 1);

        // Release tracked IP
        guard.release_connection(ip);
        assert_eq!(guard.active_clients.load(Ordering::Relaxed), 0);

        // Release again should not underflow to usize::MAX
        guard.release_connection(ip);
        assert_eq!(guard.active_clients.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn test_backup_rate_limits_throttle_ip_and_sybil_owners() {
        let guard = ConnectionGuard::new(100);
        let ip = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 7));

        for i in 0..BACKUP_UPSERT_MAX_PER_OWNER {
            let owner = format!("T_owner_{}", i % 2);
            assert!(guard.check_backup_upsert_rate(ip, &owner).is_ok());
        }
        assert!(guard.check_backup_upsert_rate(ip, "T_owner_2").is_ok());
        for i in BACKUP_UPSERT_MAX_PER_OWNER + 1..BACKUP_UPSERT_MAX_PER_IP {
            let sybil_owner = format!("T_sybil_{}", i);
            assert!(guard.check_backup_upsert_rate(ip, &sybil_owner).is_ok());
        }
        assert!(guard.check_backup_upsert_rate(ip, "T_sybil_overflow").is_err());

        let fetch_ip = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 8));
        for _ in 0..BACKUP_FETCH_MAX_PER_OWNER {
            assert!(guard.check_backup_fetch_rate(fetch_ip, "T_single_owner").is_ok());
        }
        assert!(guard.check_backup_fetch_rate(fetch_ip, "T_single_owner").is_err());
        assert!(guard.check_backup_fetch_rate(fetch_ip, "T_other_owner").is_ok());
    }

    #[test]
    fn test_connection_guard_per_ip_limits_non_loopback_vs_loopback() {
        let guard = ConnectionGuard::new(1024);
        let ext_ip = IpAddr::V4(Ipv4Addr::new(198, 51, 100, 99));
        let loop_ip = IpAddr::V4(Ipv4Addr::LOCALHOST);

        for _ in 0..MAX_CONCURRENT_PER_IP {
            assert!(guard.acquire_connection(ext_ip).is_ok());
        }
        assert!(guard.acquire_connection(ext_ip).is_err());

        for _ in 0..(MAX_CONCURRENT_PER_IP + 10) {
            assert!(guard.acquire_connection(loop_ip).is_ok());
        }
    }

    #[test]
    fn test_security_h8_ipv6_slash64_quota_normalization() {
        let guard = ConnectionGuard::new(1024);
        let ip_a = IpAddr::V6("2001:db8:1234:5678::1".parse().unwrap());
        let ip_b = IpAddr::V6("2001:db8:1234:5678:aaaa:bbbb:cccc:dddd".parse().unwrap());
        for _ in 0..MAX_CONCURRENT_PER_IP {
            assert!(guard.acquire_connection(ip_a).is_ok());
        }
        assert!(
            guard.acquire_connection(ip_b).is_err(),
            "Rotating /128 inside the same /64 must share connection quota"
        );
    }
}
