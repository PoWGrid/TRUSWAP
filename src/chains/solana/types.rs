use serde::{Deserialize, Serialize};

pub const TOKEN_PROGRAM_ID_B58: &str = "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA";
pub const ASSOCIATED_TOKEN_PROGRAM_ID_B58: &str = "ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL";
pub const SYSTEM_PROGRAM_ID_B58: &str = "11111111111111111111111111111111";
pub const SYSVAR_CLOCK_ID_B58: &str = "SysvarC1ock11111111111111111111111111111111";
pub const COMPUTE_BUDGET_PROGRAM_ID_B58: &str = "ComputeBudget111111111111111111111111111111";

pub const DEFAULT_SOLANA_PRIORITY_FEE_MICROLAMPORTS: u64 = 10_000;
pub const MIN_SOLANA_PRIORITY_FEE_MICROLAMPORTS: u64 = 5_000;
pub const MAX_SOLANA_PRIORITY_FEE_MICROLAMPORTS: u64 = 250_000;
pub const DEFAULT_SOLANA_HTLC_CU_LIMIT: u32 = 200_000;
pub const DEFAULT_SOLANA_TRANSFER_CU_LIMIT: u32 = 100_000;

/// Computes worst-case lamports added by ComputeBudget priority fee for `cu_limit` * `micro_lamports_per_cu`.
pub fn estimate_priority_fee_lamports(cu_limit: u32, micro_lamports_per_cu: u64) -> u64 {
    if micro_lamports_per_cu == 0 || cu_limit == 0 {
        return 0;
    }
    let total_micro = (cu_limit as u128).saturating_mul(micro_lamports_per_cu as u128);
    total_micro.div_ceil(1_000_000) as u64
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SolanaSwapOrder {
    pub swap_id: String,
    pub sender: String,
    pub receiver: String,
    pub token: String,
    pub amount_usdc: f64,
    #[serde(default)]
    pub amount_atomic: u64,
    pub hash160: [u8; 20],
    pub timelock: u64,
    pub claimed: bool,
    pub refunded: bool,
    pub created_at: u64,
    pub tx_signature: Option<String>,
}

#[derive(Debug, Default)]
pub struct SignatureCache {
    pub set: std::collections::HashSet<String>,
    pub queue: std::collections::VecDeque<String>,
}

impl SignatureCache {
    pub fn contains(&self, sig: &str) -> bool {
        self.set.contains(sig)
    }

    pub fn insert(&mut self, sig: String) {
        if self.set.insert(sig.clone()) {
            self.queue.push_back(sig);
            if self.queue.len() > 1000 {
                if let Some(oldest) = self.queue.pop_front() {
                    self.set.remove(&oldest);
                }
            }
        }
    }
}

