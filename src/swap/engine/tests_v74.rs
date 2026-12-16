use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Mutex;

use crate::chains::evm::{signer::EvmSigner, BaseSwapOrder};
use crate::chains::solana::{SolanaSwapOrder, SolanaWatcher};
use crate::chains::ChainId;
use crate::core::keys::hash160;
use crate::swap::engine::SwapEngine;
use crate::swap::orderbook::{OrderSide, Orderbook, UnifiedOrder};
use crate::tru_p2p::client::TruP2PNode;
use crate::tui::TuiManager;
use crate::wallet::keystore::{EncryptedVault, SwapRecord};
use crate::wallet::vault::TruLiteClient;

pub(super) fn build_v74_engine(prefix: &str) -> (SwapEngine, Arc<TruP2PNode>, std::path::PathBuf) {
    let temp_dir = std::env::temp_dir().join(format!("{}_{}", prefix, rand::random::<u64>()));
    let mut vault_raw = EncryptedVault::open(&temp_dir).expect("open vault");
    vault_raw.get_or_create_wallet().expect("init wallet");
    let vault = Arc::new(Mutex::new(vault_raw));
    let p2p = Arc::new(TruP2PNode::new(vec![]));
    let tru_client = Arc::new(TruLiteClient::new(p2p.clone(), vault.clone()));
    let orderbook = Arc::new(Orderbook::new());
    let tui = Arc::new(TuiManager::new(String::new(), String::new(), String::new(), "test".into()));
    (SwapEngine::new(vault, tru_client, orderbook, tui), p2p, temp_dir)
}

pub(super) fn mk_rec(h: [u8; 20], secret: [u8; 32], dir: u8, step: u8, usdc: u64, tl: u32, ben: &str) -> SwapRecord {
    SwapRecord {
        swap_id: [0u8; 32],
        secret,
        hash160: h,
        direction: dir,
        step,
        status: 0,
        tru_atoms: 100_000_000,
        usdc_atomic: usdc,
        timelock: tl,
        created_at: 1_700_000_000,
        beneficiary: ben.to_string(),
        account_index: 0,
    }
}

async fn read_http_body(sock: &mut tokio::net::TcpStream) -> String {
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 2048];
    let (mut header_end, mut content_len) = (None, 0usize);
    loop {
        let n = sock.read(&mut chunk).await.unwrap_or(0);
        if n == 0 { break; }
        buf.extend_from_slice(&chunk[..n]);
        if header_end.is_none() {
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                for line in String::from_utf8_lossy(&buf[..pos]).to_lowercase().lines() {
                    if let Some(v) = line.strip_prefix("content-length:") {
                        content_len = v.trim().parse().unwrap_or(0);
                    }
                }
                header_end = Some(pos + 4);
            }
        }
        if let Some(h_end) = header_end {
            if buf.len() >= h_end + content_len {
                return String::from_utf8_lossy(&buf[h_end..h_end + content_len]).to_string();
            }
        }
    }
    String::new()
}

#[tokio::test]
async fn test_v74_underfunded_detected_and_upsert_do_not_poison_swap_id() {
    let (engine, _p2p, temp_dir) = build_v74_engine("v74_poison");
    let (base_sk, our_base, our_sol) = {
        let mut v = engine.ctx.vault.lock().await;
        let (sk, b) = v.get_account_base_key(0).unwrap();
        let s = v.get_solana_address().unwrap();
        (sk, b, s)
    };
    let htlc = "0x1111111111111111111111111111111111111111".to_string();
    let usdc = "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913".to_string();
    engine.set_evm_signer(Arc::new(EvmSigner::new(base_sk, 8453, "http://127.0.0.1:1".into(), htlc, usdc.clone()).unwrap())).await;

    let (base_sec, sol_sec) = ([0x21u8; 32], [0x31u8; 32]);
    let (base_h160, sol_h160) = (hash160(&base_sec), hash160(&sol_sec));
    let (base_hhex, sol_hhex) = (hex::encode(base_h160), hex::encode(sol_h160));
    {
        let mut v = engine.ctx.vault.lock().await;
        v.save_records(&[
            mk_rec(base_h160, base_sec, 1, 3, 100_000_000, 0, "chain:base"),
            mk_rec(sol_h160, sol_sec, 1, 3, 100_000_000, 0, "chain:solana"),
        ]).unwrap();
    }
    engine.orderbook.upsert_unified_order(UnifiedOrder {
        id: base_hhex.clone(), side: OrderSide::SellTruForBaseUsdc, amount_tru: 10.0, amount_usdc: 100.0,
        hash160_hex: base_hhex.clone(), timelock: 1_900_000_000, source_chain: "TRU".into(),
        is_active: true, is_matched: false, maker_base_address: Some(our_base.clone()),
        maker_solana_address: None, maker_tru_pubkey: None, taker_tru_pubkey: None,
        taker_base_address: None, taker_solana_address: None, counter_chain: Some("base".into()), chain: Some("base".into()),
    }).await;

    let underfunded_base = BaseSwapOrder {
        swap_id: format!("0x{}", "dd".repeat(32)),
        sender: "0x2222222222222222222222222222222222222222".into(),
        beneficiary: our_base, token: usdc, amount_usdc: 0.000001,
        hash160: base_h160, timelock: 1_900_000_000, claimed: false, refunded: false, tx_hash: Some("0xdead".into()),
    };
    engine.orderbook.upsert_base_order(underfunded_base.clone()).await;
    engine.handle_base_swap_detected(&underfunded_base).await;
    assert!(engine.orderbook.get_base_swap_id(&base_hhex).await.is_none());
    assert!(engine.orderbook.get_order_by_hash(&base_hhex).await.unwrap().is_active);

    let underfunded_sol = SolanaSwapOrder {
        swap_id: "ee".repeat(32), sender: "11111111111111111111111111111112".into(), receiver: our_sol,
        token: "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU".into(), amount_usdc: 0.000001, amount_atomic: 1,
        hash160: sol_h160, timelock: 1_900_000_000, claimed: false, refunded: false,
        created_at: 1_700_000_000, tx_signature: Some("soltx".into()),
    };
    engine.handle_solana_swap_detected(&underfunded_sol).await;
    assert!(engine.orderbook.get_base_swap_id(&sol_hhex).await.is_none());
    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[tokio::test]
async fn test_v74_claim_usdc_blocks_underfunded_onchain_swap_and_preserves_secret() {
    let (engine, _p2p, temp_dir) = build_v74_engine("v74_claim_gate");
    let (base_sk, our_base, our_sol) = {
        let mut v = engine.ctx.vault.lock().await;
        let (sk, b) = v.get_account_base_key(0).unwrap();
        let s = v.get_solana_address().unwrap();
        (sk, b, s)
    };
    let htlc = "0x1111111111111111111111111111111111111111".to_string();
    let usdc = "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913".to_string();
    let sol_prog = crate::config::SOLANA_MAINNET_HTLC_DEFAULT.to_string();
    let sol_mint = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v".to_string();
    let (evm_secret, sol_secret) = ([0x41u8; 32], [0x51u8; 32]);
    let (evm_h160, sol_h160) = (hash160(&evm_secret), hash160(&sol_secret));
    let (evm_sid, sol_sid) = ([0xaa_u8; 32], [0xbb_u8; 32]);
    {
        let mut v = engine.ctx.vault.lock().await;
        v.save_records(&[
            mk_rec(evm_h160, evm_secret, 1, 3, 100_000_000, 1_999_999_999, "chain:base"),
            mk_rec(sol_h160, sol_secret, 1, 3, 100_000_000, 1_999_999_999, "chain:solana"),
        ]).unwrap();
    }

    let now_fut = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() + 7200;
    let evm_words = format!(
        "0x{:0>64}{:0>64}{:0>64}{:0>64}{}000000000000000000000000{:0>64}{:0>64}{:0>64}",
        "2222222222222222222222222222222222222222", crate::core::strip_0x_prefix(&our_base),
        crate::core::strip_0x_prefix(&usdc), "1", hex::encode(evm_h160), format!("{:x}", now_fut), "0", "0"
    );
    let (sol_pda_b58, _) = crate::chains::solana::pda::find_program_address(&[b"htlc_swap", &sol_sid], &sol_prog).unwrap();
    let sol_escrow_b58 = crate::chains::solana::pda::find_associated_token_address(&sol_pda_b58, &sol_mint).unwrap();
    let mut pda_data = vec![0u8; 231];
    pda_data[0] = 1;
    pda_data[1] = 1;
    pda_data[2..34].copy_from_slice(&sol_sid);
    pda_data[34..66].copy_from_slice(&[9u8; 32]);
    pda_data[66..98].copy_from_slice(&crate::core::keys::base58_decode(&our_sol).unwrap());
    pda_data[98..130].copy_from_slice(&crate::core::keys::base58_decode(&sol_mint).unwrap());
    pda_data[130..162].copy_from_slice(&crate::core::keys::base58_decode(&sol_escrow_b58).unwrap());
    pda_data[162..170].copy_from_slice(&1u64.to_le_bytes());
    pda_data[170..190].copy_from_slice(&sol_h160);
    pda_data[190..198].copy_from_slice(&(now_fut as i64).to_le_bytes());
    use base64::Engine;
    let pda_b64 = base64::engine::general_purpose::STANDARD.encode(&pda_data);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let evm_hits = Arc::new(AtomicUsize::new(0));
    let sol_hits = Arc::new(AtomicUsize::new(0));
    let (eh, sh) = (evm_hits.clone(), sol_hits.clone());
    let srv = tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let (eh, sh, ew, pb) = (eh.clone(), sh.clone(), evm_words.clone(), pda_b64.clone());
            tokio::spawn(async move {
                let body_str = read_http_body(&mut sock).await;
                let v: serde_json::Value = serde_json::from_str(&body_str).unwrap_or_default();
                let id = v.get("id").cloned().unwrap_or(serde_json::json!(1));
                let result = match v.get("method").and_then(|m| m.as_str()).unwrap_or("") {
                    "eth_call" => serde_json::json!(ew),
                    "eth_getBalance" => serde_json::json!("0x0de0b6b3a7640000"),
                    "eth_gasPrice" => serde_json::json!("0x3b9aca00"),
                    "eth_getTransactionCount" => serde_json::json!("0x1"),
                    "eth_estimateGas" => serde_json::json!("0x30d40"),
                    "eth_sendRawTransaction" => {
                        eh.fetch_add(1, Ordering::SeqCst);
                        let raw = hex::decode(v["params"][0].as_str().unwrap_or("").trim_start_matches("0x")).unwrap_or_default();
                        serde_json::json!(format!("0x{}", hex::encode(crate::relay::crypto::keccak256(&raw))))
                    }
                    "eth_getTransactionReceipt" => serde_json::json!({"status": "0x1", "logs": []}),
                    "getBalance" => serde_json::json!({"value": 1_000_000_000u64}),
                    "getAccountInfo" => serde_json::json!({"value": {"data": [pb, "base64"]}}),
                    "getLatestBlockhash" => serde_json::json!({"value": {"blockhash": "11111111111111111111111111111111", "lastValidBlockHeight": 100}}),
                    "sendTransaction" => { sh.fetch_add(1, Ordering::SeqCst); serde_json::json!("5j7s6NiJS3JAkvgkoc18WVAsiSaci2pxB2A6ueCJP4tprA2TFg9wSyTLeYouxPBJEMzJinENTkpA52YStRW5Dia7") }
                    _ => serde_json::json!(null),
                };
                let resp_body = serde_json::json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string();
                let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}", resp_body.len(), resp_body);
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });

    let rpc_url = format!("http://{}", addr);
    engine.set_evm_signer(Arc::new(EvmSigner::new(base_sk, 8453, rpc_url.clone(), htlc, usdc).unwrap())).await;
    let (tx, _) = tokio::sync::broadcast::channel(8);
    engine.set_solana_watcher(Arc::new(SolanaWatcher::new(ChainId::SolanaMainnet, rpc_url, sol_prog, sol_mint, tx))).await;

    assert!(crate::swap::pipelines::resolve_and_verify_seller_swap_id(&engine.ctx, 0, false, &evm_h160, evm_sid, true, 100_000_000).await.is_none());
    assert!(crate::swap::pipelines::resolve_and_verify_seller_swap_id(&engine.ctx, 0, true, &sol_h160, sol_sid, true, 100_000_000).await.is_none());
    engine.wait_tru_safe_and_claim_base(evm_h160, format!("0x{}", hex::encode(evm_sid)), evm_secret).await;
    engine.wait_tru_safe_and_claim_solana(sol_h160, sol_sid, sol_secret).await;
    tokio::time::sleep(std::time::Duration::from_millis(350)).await;
    srv.abort();

    assert_eq!(evm_hits.load(Ordering::SeqCst), 0);
    assert_eq!(sol_hits.load(Ordering::SeqCst), 0);
    let v = engine.ctx.vault.lock().await;
    let recs = v.load_records().unwrap();
    assert_eq!(recs[0].status, 0);
    assert_eq!(recs[0].secret, evm_secret);
    assert_eq!(recs[1].status, 0);
    assert_eq!(recs[1].secret, sol_secret);
    drop(v);
    let _ = std::fs::remove_dir_all(&temp_dir);
}
