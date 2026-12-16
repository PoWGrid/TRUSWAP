use std::net::SocketAddr;
use std::time::Duration;
use tokio::net::{lookup_host, TcpStream};
use tokio::task::JoinSet;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::handshake::client::Response;
use tokio_tungstenite::tungstenite::Error as WsError;
use tokio_tungstenite::{client_async_tls_with_config, MaybeTlsStream, WebSocketStream};

/// RFC 8305 Happy Eyeballs connection attempt delay between address candidates.
const HAPPY_EYEBALLS_STAGGER: Duration = Duration::from_millis(250);

/// Interleaves IPv6 and IPv4 candidate addresses following RFC 8305 Section 4 so a
/// blackholed address family (e.g. broken IPv6 to Cloudflare) never starves IPv4.
pub(crate) fn interleave_addrs(addrs: Vec<SocketAddr>) -> Vec<SocketAddr> {
    let mut v6 = Vec::new();
    let mut v4 = Vec::new();
    let prefer_v6 = addrs.first().map(|a| a.is_ipv6()).unwrap_or(false);

    for addr in addrs {
        if addr.is_ipv6() {
            v6.push(addr);
        } else {
            v4.push(addr);
        }
    }

    let (mut primary, mut secondary) = if prefer_v6 {
        (v6.into_iter(), v4.into_iter())
    } else {
        (v4.into_iter(), v6.into_iter())
    };

    let mut ordered = Vec::new();
    loop {
        let mut progressed = false;
        if let Some(a) = primary.next() {
            ordered.push(a);
            progressed = true;
        }
        if let Some(b) = secondary.next() {
            ordered.push(b);
            progressed = true;
        }
        if !progressed {
            break;
        }
    }
    ordered
}

/// Connects to the first reachable candidate socket address using RFC 8305 Happy Eyeballs
/// staggered parallel racing. Immediate errors advance the queue without waiting for the
/// stagger timer; the first successful TCP stream wins and remaining attempts are aborted.
pub(crate) async fn connect_tcp_happy_eyeballs(
    addrs: Vec<SocketAddr>,
    stagger: Duration,
) -> std::io::Result<TcpStream> {
    let candidates = interleave_addrs(addrs);
    if candidates.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AddrNotAvailable,
            "DNS resolved no socket addresses",
        ));
    }

    let mut pending = candidates.into_iter();
    let mut in_flight: JoinSet<std::io::Result<TcpStream>> = JoinSet::new();
    let mut last_err: Option<std::io::Error> = None;

    if let Some(first) = pending.next() {
        in_flight.spawn(async move { TcpStream::connect(first).await });
    }

    loop {
        if in_flight.is_empty() {
            if let Some(next) = pending.next() {
                in_flight.spawn(async move { TcpStream::connect(next).await });
                continue;
            }
            return Err(last_err.unwrap_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::NotConnected,
                    "All TCP connection attempts failed",
                )
            }));
        }

        let has_more = pending.len() > 0;
        let next_event = if has_more {
            tokio::select! {
                res = in_flight.join_next() => Some(res),
                _ = tokio::time::sleep(stagger) => None,
            }
        } else {
            Some(in_flight.join_next().await)
        };

        match next_event {
            None => {
                // Stagger elapsed while previous attempts are still pending — launch next family.
                if let Some(next) = pending.next() {
                    in_flight.spawn(async move { TcpStream::connect(next).await });
                }
            }
            Some(Some(Ok(Ok(stream)))) => {
                in_flight.abort_all();
                let _ = stream.set_nodelay(true);
                return Ok(stream);
            }
            Some(Some(Ok(Err(e)))) => {
                last_err = Some(e);
                // Fast failure (e.g. ENETUNREACH / ECONNREFUSED) — launch next immediately.
                if let Some(next) = pending.next() {
                    in_flight.spawn(async move { TcpStream::connect(next).await });
                }
            }
            Some(Some(Err(join_err))) => {
                last_err = Some(std::io::Error::other(join_err.to_string()));
                if let Some(next) = pending.next() {
                    in_flight.spawn(async move { TcpStream::connect(next).await });
                }
            }
            Some(None) => {}
        }
    }
}

/// Connects a WebSocket (`ws://` or `wss://`) using RFC 8305 Happy Eyeballs TCP racing
/// followed by TLS (rustls + webpki-roots) and RFC 6455 handshake.
pub async fn connect_ws_happy_eyeballs(
    url: &str,
) -> Result<(WebSocketStream<MaybeTlsStream<TcpStream>>, Response), WsError> {
    let request = url.into_client_request()?;
    let uri = request.uri();

    let scheme = uri.scheme_str().unwrap_or("ws");
    let default_port = match scheme {
        "wss" | "https" => 443,
        "ws" | "http" => 80,
        _ => {
            return Err(WsError::Url(
                tokio_tungstenite::tungstenite::error::UrlError::UnsupportedUrlScheme,
            ));
        }
    };

    let raw_host = uri.host().ok_or(WsError::Url(
        tokio_tungstenite::tungstenite::error::UrlError::NoHostName,
    ))?;
    let host = raw_host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(raw_host);
    let port = uri.port_u16().unwrap_or(default_port);

    let addrs: Vec<SocketAddr> = lookup_host((host, port))
        .await
        .map_err(WsError::Io)?
        .collect();

    let stream = connect_tcp_happy_eyeballs(addrs, HAPPY_EYEBALLS_STAGGER)
        .await
        .map_err(WsError::Io)?;

    client_async_tls_with_config(request, stream, None, None).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::{SinkExt, StreamExt};
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
    use tokio::net::TcpListener;
    use tokio_tungstenite::accept_async;
    use tokio_tungstenite::tungstenite::Message;

    #[test]
    fn test_interleave_addrs_alternates_families_preserving_first_family() {
        let v6_a = SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), 443);
        let v6_b = SocketAddr::new(IpAddr::V6(Ipv6Addr::new(0x2606, 0x4700, 0, 0, 0, 0, 0, 1)), 443);
        let v4_a = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(104, 21, 22, 223)), 443);
        let v4_b = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(172, 67, 207, 137)), 443);

        let ordered = interleave_addrs(vec![v6_a, v6_b, v4_a, v4_b]);
        assert_eq!(ordered, vec![v6_a, v4_a, v6_b, v4_b]);

        let ordered_v4_first = interleave_addrs(vec![v4_a, v4_b, v6_a]);
        assert_eq!(ordered_v4_first, vec![v4_a, v6_a, v4_b]);
    }

    #[tokio::test]
    async fn test_happy_eyeballs_falls_back_from_unreachable_candidate_quickly() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let live_addr = listener.local_addr().unwrap();

        let accept_task = tokio::spawn(async move {
            let (_sock, _) = listener.accept().await.unwrap();
        });

        // Closed/unreachable IPv6 candidate first + live IPv4 listener second
        let dead_v6 = SocketAddr::new(IpAddr::V6(Ipv6Addr::new(0x2001, 0x0db8, 0, 0, 0, 0, 0, 1)), 443);
        let start = tokio::time::Instant::now();
        let stream = connect_tcp_happy_eyeballs(
            vec![dead_v6, live_addr],
            Duration::from_millis(50),
        )
        .await
        .expect("Happy Eyeballs must succeed via live IPv4 fallback");

        assert_eq!(stream.peer_addr().unwrap(), live_addr);
        assert!(start.elapsed() < Duration::from_secs(2));
        let _ = accept_task.await;
    }

    #[tokio::test]
    async fn test_connect_ws_happy_eyeballs_roundtrip() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (sock, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(sock).await.unwrap();
            if let Some(Ok(Message::Text(txt))) = ws.next().await {
                let _ = ws.send(Message::Text(format!("echo:{}", txt))).await;
            }
        });

        let url = format!("ws://{}/orderbook", addr);
        let (mut client, _) = connect_ws_happy_eyeballs(&url).await.unwrap();
        client.send(Message::Text("ping".to_string())).await.unwrap();
        let reply = client.next().await.unwrap().unwrap();
        assert_eq!(reply, Message::Text("echo:ping".to_string()));
        let _ = server.await;
    }
}
