pub mod claim;
pub mod detected;
pub mod preimage;

use crate::chains::evm::BaseSwapOrder;
use crate::swap::context::SwapContext;

pub struct BaseSeller;

impl BaseSeller {
    pub async fn handle_swap_detected(ctx: &SwapContext, order: &BaseSwapOrder) {
        detected::handle_swap_detected(ctx, order).await;
    }

    pub async fn claim_usdc_on_base(
        ctx: &SwapContext,
        hash160: [u8; 20],
        base_swap_id: String,
        secret: [u8; 32],
    ) {
        claim::claim_usdc_on_base(ctx, hash160, base_swap_id, secret).await;
    }

    pub async fn handle_preimage_revealed(ctx: &SwapContext, swap_id_hex: &str, preimage: &[u8]) {
        preimage::handle_preimage_revealed(ctx, swap_id_hex, preimage).await;
    }
}

