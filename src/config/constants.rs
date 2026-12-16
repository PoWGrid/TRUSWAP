// Configuration Utility Functions and Network Re-exports

pub use super::networks::*;

/// Minimum non-dust USDC order size in atomic units (6 decimals: 10_000 = 0.01 USDC).
pub const MIN_ORDER_USDC_ATOMIC: u64 = 10_000;
/// Minimum non-dust USDC order size in human-readable USDC.
pub const MIN_ORDER_USDC: f64 = 0.01;

pub fn normalize_eth_address(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let without_prefix = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .unwrap_or(trimmed);
    if without_prefix.len() == 40 && without_prefix.bytes().all(|b| b.is_ascii_hexdigit()) {
        format!("0x{}", without_prefix.to_ascii_lowercase())
    } else {
        format!("0x{}", without_prefix)
    }
}

fn is_loopback_host_prefix(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("[::1]") {
        return rest.is_empty()
            || rest.starts_with(':')
            || rest.starts_with('/')
            || rest.starts_with('?')
            || rest.starts_with('#');
    }
    let host_end = lower.find([':', '/', '?', '#']).unwrap_or(lower.len());
    let host = &lower[..host_end];
    host == "127.0.0.1" || host == "localhost"
}

pub fn normalize_relay_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return DEFAULT_RELAY_NODE_URL.to_string();
    }
    let with_scheme = if let Some(rest) = trimmed.strip_prefix("https://") {
        format!("wss://{}", rest)
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        format!("ws://{}", rest)
    } else if trimmed.starts_with("wss://") || trimmed.starts_with("ws://") {
        trimmed.to_string()
    } else if is_loopback_host_prefix(trimmed) {
        format!("ws://{}", trimmed)
    } else {
        format!("wss://{}", trimmed)
    };

    let scheme_end = with_scheme.find("://").map(|pos| pos + 3).unwrap_or(0);
    let rest = &with_scheme[scheme_end..];
    if let Some(slash_idx) = rest.find('/') {
        let path = &rest[slash_idx..];
        if path.is_empty() || path == "/" {
            format!("{}/orderbook", with_scheme.trim_end_matches('/'))
        } else {
            with_scheme
        }
    } else {
        format!("{}/orderbook", with_scheme)
    }
}
