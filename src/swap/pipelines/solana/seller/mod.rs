pub mod claim;
pub mod detected;

use crate::chains::solana::SolanaSwapOrder;
use crate::swap::context::SwapContext;

pub struct SolanaSeller;

impl SolanaSeller {
    pub async fn handle_swap_detected(ctx: &SwapContext, order: &SolanaSwapOrder) {
        detected::handle_swap_detected(ctx, order).await;
    }

    pub async fn claim_usdc_on_solana(
        ctx: &SwapContext,
        hash160: [u8; 20],
        swap_id: [u8; 32],
        secret: [u8; 32],
    ) {
        claim::claim_usdc_on_solana(ctx, hash160, swap_id, secret).await;
    }
}

