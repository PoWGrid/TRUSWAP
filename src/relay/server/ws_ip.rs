use std::net::{IpAddr, SocketAddr};

use axum::http::HeaderMap;

fn normalize_peer_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(IpAddr::V6(v6)),
        v4 => v4,
    }
}

pub(super) fn is_trusted_proxy_ip(ip: IpAddr, trust_private_proxy: bool) -> bool {
    match normalize_peer_ip(ip) {
        IpAddr::V4(ipv4) => ipv4.is_loopback() || (trust_private_proxy && ipv4.is_private()),
        IpAddr::V6(ipv6) => ipv6.is_loopback(),
    }
}

fn parse_forwarded_ip(raw: &str) -> Option<IpAddr> {
    let t = raw.trim().trim_matches('"');
    if let Ok(ip) = t.parse::<IpAddr>() {
        return Some(ip);
    }
    // Handle `1.2.3.4:56789` or `[2001:db8::1]:56789` emitted by some proxies/load-balancers
    if let Ok(sa) = t.parse::<SocketAddr>() {
        return Some(sa.ip());
    }
    // Handle `[2001:db8::1]` without port
    if let Some(inner) = t.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        if let Ok(ip) = inner.parse::<IpAddr>() {
            return Some(ip);
        }
    }
    None
}

/// Extracts real client IP from reverse-proxy headers only when peer originates
/// from loopback (or explicitly opted-in private proxy via `TRUSWAP_TRUST_PRIVATE_PROXY`).
/// Security [H-8]: `cf-connecting-ip` is trusted ONLY when `trust_cf_header` (`TRUSWAP_TRUST_CF_HEADER=1`)
/// is explicitly enabled, preventing arbitrary header spoofing behind non-Cloudflare local proxies.
pub(super) fn extract_client_ip_with_policy(
    headers: &HeaderMap,
    peer_addr: SocketAddr,
    trust_private_proxy: bool,
    trust_cf_header: bool,
) -> IpAddr {
    let peer_ip = normalize_peer_ip(peer_addr.ip());
    if is_trusted_proxy_ip(peer_ip, trust_private_proxy) {
        if trust_cf_header {
            if let Some(cf_ip) = headers.get("cf-connecting-ip").and_then(|v| v.to_str().ok()) {
                if let Some(ip) = parse_forwarded_ip(cf_ip) {
                    return normalize_peer_ip(ip);
                }
            }
        }
        let xff_vals: Vec<&str> = headers
            .get_all("x-forwarded-for")
            .iter()
            .filter_map(|v| v.to_str().ok())
            .collect();
        if !xff_vals.is_empty() {
            let mut last_valid: Option<IpAddr> = None;
            // Traverse all X-Forwarded-For header instances from last (proxy-appended) to first,
            // and comma-separated hops right-to-left, so client-injected first headers cannot spoof loopback.
            for xff in xff_vals.into_iter().rev() {
                for part in xff.split(',').rev() {
                    if let Some(ip) = parse_forwarded_ip(part) {
                        let norm = normalize_peer_ip(ip);
                        if last_valid.is_none() {
                            last_valid = Some(norm);
                        }
                        if !is_trusted_proxy_ip(norm, trust_private_proxy) {
                            return norm;
                        }
                    }
                }
            }
            if let Some(ip) = last_valid {
                return ip;
            }
        }
    }
    peer_ip
}

pub(super) fn extract_client_ip(headers: &HeaderMap, peer_addr: SocketAddr) -> IpAddr {
    let trust_private_proxy = std::env::var("TRUSWAP_TRUST_PRIVATE_PROXY")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    let trust_cf_header = std::env::var("TRUSWAP_TRUST_CF_HEADER")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    extract_client_ip_with_policy(headers, peer_addr, trust_private_proxy, trust_cf_header)
}

#[cfg(test)]
mod tests {
    use super::extract_client_ip_with_policy;
    use axum::http::{HeaderMap, HeaderValue};
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

    #[test]
    fn test_extract_client_ip_blocks_private_spoof_and_leftmost_xff() {
        let mut h = HeaderMap::new();
        h.insert("cf-connecting-ip", HeaderValue::from_static("1.1.1.1"));
        h.insert("x-forwarded-for", HeaderValue::from_static("9.9.9.9, 203.0.113.5"));

        // Direct private RFC1918 peer without opt-in must NOT trust forwarded headers
        let lan_peer = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 5)), 12345);
        assert_eq!(extract_client_ip_with_policy(&h, lan_peer, false, true), IpAddr::V4(Ipv4Addr::new(10, 0, 0, 5)));

        // Trusted loopback proxy without CF opt-in MUST ignore spoofed cf-connecting-ip and use rightmost XFF
        let lo_peer = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 12345);
        assert_eq!(extract_client_ip_with_policy(&h, lo_peer, false, false), IpAddr::V4(Ipv4Addr::new(203, 0, 113, 5)));

        // Trusted loopback proxy WITH CF opt-in uses cf-connecting-ip
        assert_eq!(extract_client_ip_with_policy(&h, lo_peer, false, true), IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)));

        // IPv4-mapped IPv6 loopback unwraps cleanly and respects XFF
        let v6_lo_peer = SocketAddr::new(IpAddr::V6(Ipv6Addr::new(0, 0, 0, 0, 0, 0xffff, 0x7f00, 0x0001)), 12345);
        let mut h_xff = HeaderMap::new();
        h_xff.insert("x-forwarded-for", HeaderValue::from_static("9.9.9.9, 203.0.113.5, 127.0.0.1"));
        assert_eq!(extract_client_ip_with_policy(&h_xff, v6_lo_peer, false, false), IpAddr::V4(Ipv4Addr::new(203, 0, 113, 5)));

        // Multi-header X-Forwarded-For: client-injected first header `127.0.0.1` must NOT spoof loopback
        // when proxy appends a second `x-forwarded-for` header containing the real external IP.
        let mut h_multi = HeaderMap::new();
        h_multi.append("x-forwarded-for", HeaderValue::from_static("127.0.0.1"));
        h_multi.append("x-forwarded-for", HeaderValue::from_static("198.51.100.77"));
        assert_eq!(
            extract_client_ip_with_policy(&h_multi, lo_peer, false, false),
            IpAddr::V4(Ipv4Addr::new(198, 51, 100, 77))
        );
    }
}

