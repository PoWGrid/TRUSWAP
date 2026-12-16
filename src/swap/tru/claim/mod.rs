pub mod sweep;
pub mod watch;

use std::sync::Arc;
use tokio::sync::{Mutex, RwLock};
use crate::swap::orderbook::Orderbook;
use crate::tru_p2p::scanner::BlockScanner;
use crate::tui::TuiManager;
use crate::wallet::keystore::EncryptedVault;
use crate::wallet::vault::TruLiteClient;

pub struct TruClaim;

impl TruClaim {
    pub async fn sweep_claim(
        vault: &Arc<Mutex<EncryptedVault>>,
        block_scanner: &Arc<RwLock<Option<Arc<BlockScanner>>>>,
        tru_client: &Arc<TruLiteClient>,
        orderbook: &Arc<Orderbook>,
        tui: &Arc<TuiManager>,
        hash160_hex: &str,
        preimage: &[u8],
    ) -> Result<String, String> {
        sweep::sweep_claim(
            vault,
            block_scanner,
            tru_client,
            orderbook,
            tui,
            hash160_hex,
            preimage,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn watch_and_sweep(
        vault: Arc<Mutex<EncryptedVault>>,
        block_scanner: Arc<RwLock<Option<Arc<BlockScanner>>>>,
        tru_client: Arc<TruLiteClient>,
        orderbook: Arc<Orderbook>,
        tui: Arc<TuiManager>,
        active_sweep_guards: Arc<Mutex<std::collections::HashSet<String>>>,
        hash160: [u8; 20],
        secret: [u8; 32],
    ) {
        watch::watch_and_sweep(
            vault,
            block_scanner,
            tru_client,
            orderbook,
            tui,
            active_sweep_guards,
            hash160,
            secret,
        )
        .await;
    }
}


/// Minimum remaining TRU HTLC timelock safety margin required before Maker Buyer
/// sweeps TRU and publicly reveals the preimage on the TRU blockchain.
pub const MIN_MAKER_BUYER_CLAIM_SAFETY_SECS: u32 = 1800;

/// Returns `0` only if the counterparty has already revealed the preimage
/// on-chain (`orderbook.get_secret`), otherwise requires at least
/// `MIN_MAKER_BUYER_CLAIM_SAFETY_SECS` before TRU refund timelock expiry.
pub async fn safe_claim_min_timelock(
    orderbook: &crate::swap::orderbook::Orderbook,
    hash160_hex: &str,
) -> u32 {
    if orderbook.get_secret(hash160_hex).await.is_some() {
        return 0;
    }
    let now_sec = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as u32;
    now_sec.saturating_add(MIN_MAKER_BUYER_CLAIM_SAFETY_SECS)
}
