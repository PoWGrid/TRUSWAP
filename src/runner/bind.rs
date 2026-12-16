use crate::config::Config;
use super::server::run_node_with_listener;

pub async fn run_node(mut config: Config) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let mut listener_opt = None;
    let current_addr = config.bind_addr.clone();

    // P1-9 security guard: refuse binding the sensitive desktop Web UI / Vault API on a non-loopback
    // interface. Operators intending a public network listener must pass `--relay`.
    if !config.is_relay {
        let is_loopback = if let Ok(sa) = current_addr.parse::<std::net::SocketAddr>() {
            sa.ip().is_loopback()
        } else {
            let host = current_addr
                .rsplit_once(':')
                .map(|(h, _)| h)
                .unwrap_or(&current_addr)
                .trim_matches(|c| c == '[' || c == ']');
            host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "::1"
        };
        if !is_loopback {
            return Err(Box::new(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!(
                    "Refusing to bind TRUSWAP desktop Wallet/UI API on non-loopback address '{}'. Bind to 127.0.0.1 / [::1], or pass --relay to run the public Relay service.",
                    current_addr
                ),
            )));
        }
    }

    match tokio::net::TcpListener::bind(&current_addr).await {
        Ok(l) => {
            listener_opt = Some(l);
        }
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
            if !config.is_relay {
                if let Ok(mut socket_addr) = current_addr.parse::<std::net::SocketAddr>() {
                    let base_port = socket_addr.port();
                    for offset in 1..=10u16 {
                        let Some(next_port) = base_port.checked_add(offset) else {
                            break;
                        };
                        socket_addr.set_port(next_port);
                        if let Ok(l) = tokio::net::TcpListener::bind(socket_addr).await {
                            listener_opt = Some(l);
                            break;
                        }
                    }
                }
            }
            if listener_opt.is_none() {
                return Err(Box::new(e));
            }
        }
        Err(e) => return Err(Box::new(e)),
    }
    let listener = listener_opt.ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::AddrNotAvailable,
            "Could not bind to any available port",
        )
    })?;
    if let Ok(local_addr) = listener.local_addr() {
        if !config.is_relay && !local_addr.ip().is_loopback() {
            return Err(Box::new(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!(
                    "Refusing to serve TRUSWAP desktop Wallet/UI API on resolved non-loopback address '{}'.",
                    local_addr
                ),
            )));
        }
        config.bind_addr = local_addr.to_string();
    }
    run_node_with_listener(config, listener).await
}

