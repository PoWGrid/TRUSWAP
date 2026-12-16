fn parse_host_and_port(raw_host: &str) -> Option<(&str, Option<u16>)> {
    let trimmed = raw_host.trim();
    if trimmed.is_empty() || trimmed.contains('@') || trimmed.contains('/') {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix('[') {
        let (inner, after) = rest.split_once(']')?;
        if after.is_empty() {
            return Some((inner, None));
        }
        let port_str = after.strip_prefix(':')?;
        if port_str.is_empty() || !port_str.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let port = port_str.parse::<u16>().ok().filter(|&p| p > 0)?;
        return Some((inner, Some(port)));
    }
    if let Some((domain, port_str)) = trimmed.split_once(':') {
        if domain.is_empty() || port_str.is_empty() || port_str.contains(':') || !port_str.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let port = port_str.parse::<u16>().ok().filter(|&p| p > 0)?;
        return Some((domain, Some(port)));
    }
    Some((trimmed, None))
}

/// Returns true only when `Host` points to an explicit loopback hostname/IP.
pub fn is_loopback_host_header(host: &str) -> bool {
    parse_host_and_port(host)
        .map(|(domain, _)| matches!(domain, "127.0.0.1" | "localhost" | "::1"))
        .unwrap_or(false)
}

pub fn is_allowed_origin(origin: &str, host: &str) -> bool {
    let Some((host_domain, host_port)) = parse_host_and_port(host) else {
        return false;
    };

    let parsed = match reqwest::Url::parse(origin) {
        Ok(u) => u,
        Err(_) => return false,
    };

    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return false;
    }

    if !parsed.username().is_empty() || parsed.password().is_some() {
        return false;
    }

    let raw_origin_domain = match parsed.host_str() {
        Some(h) => h,
        None => return false,
    };
    let origin_domain = raw_origin_domain
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(raw_origin_domain);

    let ports_match = match host_port {
        Some(hp) => parsed.port_or_known_default() == Some(hp),
        None => parsed.port().is_none(),
    };
    if !ports_match {
        return false;
    }

    // Check if host itself is an authorized local address
    let is_host_local = host_domain == "localhost"
        || host_domain == "127.0.0.1"
        || host_domain == "::1"
        || host_domain
            .parse::<std::net::Ipv4Addr>()
            .map(|ip| ip.is_private() || ip.is_loopback())
            .unwrap_or(false);

    if !is_host_local {
        return false;
    }

    // Exact host match (same-origin request)
    if origin_domain == host_domain {
        return true;
    }

    // Local loopback: allow if both origin and host are loopback addresses
    let is_origin_loopback = origin_domain == "localhost"
        || origin_domain == "127.0.0.1"
        || origin_domain == "::1";
    let is_host_loopback = host_domain == "localhost"
        || host_domain == "127.0.0.1"
        || host_domain == "::1";

    if is_origin_loopback && is_host_loopback {
        return true;
    }

    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_allowed_origin_cswsh_prevention() {
        let host = "127.0.0.1:8899";

        // Allowed legitimate loopback origins
        assert!(is_allowed_origin("http://127.0.0.1:8899", host));
        assert!(is_allowed_origin("http://localhost:8899", host));

        // Allowed same-origin on private IP
        let lan_host = "192.168.1.50:8899";
        assert!(is_allowed_origin("http://192.168.1.50:8899", lan_host));

        // Blocked CSWSH attacker domains & cross-origin private IPs against loopback (VULN-05)
        assert!(!is_allowed_origin("http://evil.com", host));
        assert!(!is_allowed_origin("http://rebind.evil.com", "rebind.evil.com"));
        assert!(!is_allowed_origin("http://attacker.local", host));
        assert!(!is_allowed_origin("http://192.168.1.50", host));
        assert!(!is_allowed_origin("http://10.0.0.5:8080", host));
        assert!(!is_allowed_origin("http://172.16.0.1:8899", host));
        assert!(!is_allowed_origin("http://172.32.0.1", host)); // 172.32 is public, not RFC 1918

        // Blocked CSWSH userinfo URI bypasses (VULN-170)
        assert!(!is_allowed_origin("http://localhost:evil@attacker.com", host));
        assert!(!is_allowed_origin("http://127.0.0.1:evil@attacker.com", host));
        assert!(!is_allowed_origin("http://localhost@attacker.com", host));

        // Bracketed IPv6 host & origin checks
        assert!(is_allowed_origin("http://[::1]:8899", "[::1]:8899"));
        assert!(is_allowed_origin("http://[::1]", "[::1]"));
        assert!(is_allowed_origin("http://[::1]:8899", "127.0.0.1:8899"));
        assert!(!is_allowed_origin("http://[::1]:8899", "[::1]:abc"));
        assert!(!is_allowed_origin("http://[::1]:8899", "[::1"));
        assert!(!is_allowed_origin("http://[::1]:8899@attacker.com", "[::1]:8899"));
        assert!(!is_allowed_origin("http://[fe80::1]:8899", "[::1]:8899"));
        // Cross-port localhost origins must be rejected (VULN-361)
        assert!(!is_allowed_origin("http://localhost:5173", host));
        assert!(!is_allowed_origin("http://127.0.0.1", host));
        assert!(!is_allowed_origin("http://[::1]:5173", "[::1]:8899"));
        assert!(is_loopback_host_header("[::1]:8899"));
        assert!(!is_loopback_host_header("127.0.0.1@evil.com:8899"));
        // Invalid/zero/overflow ports in Host header must fail closed
        assert!(!is_loopback_host_header("localhost:0"));
        assert!(!is_loopback_host_header("localhost:99999"));
        assert!(!is_loopback_host_header("[::1]:0"));
        assert!(!is_loopback_host_header("[::1]:70000"));
        assert!(!is_allowed_origin("http://localhost", "localhost:0"));
        assert!(!is_allowed_origin("http://localhost", "localhost:99999"));
        assert!(!is_allowed_origin("http://[::1]", "[::1]:0"));
    }
}

