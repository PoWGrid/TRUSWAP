use std::path::PathBuf;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::config::Config;
use crate::runner::run_node_with_listener;

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "{}_{}_{}",
            prefix,
            std::process::id(),
            rand::random::<u64>()
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[tokio::test]
async fn test_run_node_with_listener_relay_reuses_prebound_listener() {
    let temp_dir = TempDirGuard::new("truswap_relay_bind_test");
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind pre-allocated ephemeral listener");
    let bound_addr = listener.local_addr().expect("listener local_addr");

    let cfg = Config {
        is_relay: true,
        bind_addr: bound_addr.to_string(),
        data_dir: temp_dir.0.clone(),
        tru_seeds: vec![],
        base_rpc_url: "http://127.0.0.1:9".to_string(),
        base_wss_url: "ws://127.0.0.1:9".to_string(),
        solana_rpc_url: "http://127.0.0.1:9".to_string(),
        ..Config::default()
    };

    let mut server_task = tokio::spawn(async move {
        run_node_with_listener(cfg, listener)
            .await
            .map_err(|e| e.to_string())
    });

    let response;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if tokio::time::Instant::now() >= deadline {
            server_task.abort();
            panic!("timed out waiting for relay HTTP listener on {}", bound_addr);
        }

        tokio::select! {
            res = &mut server_task => {
                panic!("relay server exited prematurely before serving HTTP: {:?}", res);
            }
            conn = TcpStream::connect(bound_addr) => {
                match conn {
                    Ok(mut stream) => {
                        stream
                            .write_all(
                                format!(
                                    "GET /explorer HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
                                    bound_addr
                                )
                                .as_bytes(),
                            )
                            .await
                            .expect("write HTTP request");
                        let mut buf = Vec::new();
                        stream.read_to_end(&mut buf).await.expect("read HTTP response");
                        response = String::from_utf8_lossy(&buf).into_owned();
                        break;
                    }
                    Err(_) => tokio::time::sleep(Duration::from_millis(25)).await,
                }
            }
        }
    }

    server_task.abort();

    assert!(
        response.starts_with("HTTP/1.1 200 OK"),
        "expected 200 OK from relay /explorer, got: {}",
        response.lines().next().unwrap_or("")
    );
    assert!(
        response.contains("content-security-policy: default-src 'self'; script-src 'nonce-"),
        "expected strict nonce CSP header in relay /explorer response"
    );
}
