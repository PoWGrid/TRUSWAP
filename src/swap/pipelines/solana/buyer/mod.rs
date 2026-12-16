pub mod beneficiary;
pub mod lock;
pub mod maker;
pub mod taker;

use crate::swap::context::SwapContext;

pub struct SolanaBuyer;

impl SolanaBuyer {
    /// Locks SPL-USDC on Solana HTLC Program as a Maker Buyer (holding preimage secret).
    pub async fn lock_maker_buyer(
        ctx: &SwapContext,
        beneficiary: String,
        amount_usdc: f64,
        hash160: [u8; 20],
        timelock: u32,
        secret: [u8; 32],
    ) {
        maker::lock_maker_buyer(ctx, beneficiary, amount_usdc, hash160, timelock, secret).await;
    }

    /// Taker Buyer: Waits for Seller TRU lock to achieve >= 6 confirmations, then locks SPL-USDC on Solana.
    pub async fn wait_tru_safe_and_lock(
        ctx: &SwapContext,
        beneficiary: String,
        amount_usdc: f64,
        hash160: [u8; 20],
        timelock: u32,
    ) {
        taker::wait_tru_safe_and_lock(ctx, beneficiary, amount_usdc, hash160, timelock).await;
    }
}
