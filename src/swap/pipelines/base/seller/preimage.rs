use tracing::{info, warn};
use crate::swap::context::SwapContext;
use crate::swap::tru::claim::TruClaim;

/// Handles revealed preimage on Base Sepolia (`SwapClaimed` event).
pub async fn handle_preimage_revealed(ctx: &SwapContext, _swap_id_hex: &str, preimage: &[u8]) {
    if preimage.len() != 32 || preimage.iter().all(|&b| b == 0) {
        warn!("Ignored invalid or all-zero preimage");
        return;
    }

    let hash160 = crate::core::keys::hash160(preimage);
    if hash160 == [0u8; 20] {
        warn!("Ignored all-zero hash160");
        return;
    }
    let hash160_hex = hex::encode(hash160);

    let preimage_hex = zeroize::Zeroizing::new(hex::encode(preimage));
    ctx.orderbook
        .register_secret(&hash160_hex, &preimage_hex)
        .await;

    let mut is_our_buyer_swap = false;
    let mut already_settled = false;
    {
        let mut vault_lock = ctx.vault.lock().await;
        if let Ok(mut records) = vault_lock.load_records() {
            for r in &mut records {
                if r.hash160 == hash160 {
                    if r.secret == [0u8; 32] {
                        let mut arr = [0u8; 32];
                        arr.copy_from_slice(preimage);
                        r.secret = arr;
                    }
                    if r.direction == 2 {
                        if r.status == 1 && r.step >= 4 {
                            already_settled = true;
                        } else if r.status == 0 {
                            // Counter-chain claim revealing the preimage proves the Buyer's USDC HTLC
                            // was already locked and claimed; never leave step < 3 (prevents Maker lock re-trigger).
                            if r.step < 3 {
                                r.step = 3;
                            }
                            is_our_buyer_swap = true;
                        }
                    }
                }
            }
            let _ = vault_lock.save_records(&records);
        }
    }

    if already_settled || !is_our_buyer_swap {
        return;
    }

    {
        let mut processed = ctx.processed_preimages.lock().await;
        if processed.contains(&hash160_hex) {
            return;
        }
        processed.insert(hash160_hex.clone());
    }

    let ctx_clone = ctx.clone();
    let pre_vec = zeroize::Zeroizing::new(preimage.to_vec());
    tokio::spawn(async move {
        info!(
            "Preimage revealed for 0x{}! Sweeping TRU from HTLC...",
            &hash160_hex[..8]
        );
        ctx_clone
            .tui
            .log(format!(
                "Preimage revealed (0x{}...)! Sweeping TRU to vault...",
                &hash160_hex[..8]
            ))
            .await;
        match TruClaim::sweep_claim(
            &ctx_clone.vault,
            &ctx_clone.block_scanner,
            &ctx_clone.tru_client,
            &ctx_clone.orderbook,
            &ctx_clone.tui,
            &hash160_hex,
            &pre_vec,
        )
        .await
        {
            Ok(claim_txid) => {
                info!(
                    "Broadcast TRU claim with revealed preimage (awaiting confirmation): TXID {}",
                    claim_txid
                );
                // Release processed_preimages after 30s so rebroadcast can proceed if unconfirmed.
                tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                ctx_clone.processed_preimages.lock().await.remove(&hash160_hex);
            }
            Err(e) => {
                ctx_clone.processed_preimages.lock().await.remove(&hash160_hex);
                warn!(
                    "Failed to sweep TRU with revealed preimage for 0x{}: {}",
                    &hash160_hex[..8],
                    e
                );
                ctx_clone
                    .tui
                    .log(format!("Sweep TRU error (0x{}...): {}", &hash160_hex[..8], e))
                    .await;
            }
        }
    });
}
