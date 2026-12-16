use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize)]
pub struct SecretQuery {
    pub hash160: Option<String>,
    pub swap_id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct MarkClaimedRequest {
    pub hash160: Option<String>,
    pub swap_id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct AbortSwapRequest {
    pub hash160: Option<String>,
    pub swap_id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct WithdrawBaseRequest {
    pub destination: String,
    pub amount: f64,
    pub asset: String,
    pub account_index: Option<u32>,
}

#[derive(Debug, Deserialize)]
pub struct WithdrawSolanaRequest {
    pub destination: String,
    pub amount: f64,
    pub asset: String,
    pub account_index: Option<u32>,
}

#[derive(Debug, Deserialize)]
pub struct WithdrawPendingBaseRequest {
    pub account_index: Option<u32>,
}

#[derive(Debug, Deserialize)]
pub struct WithdrawPendingSolanaRequest {
    pub swap_id: String,
    pub account_index: Option<u32>,
}

#[derive(Debug, Deserialize)]
pub struct BaseGasEstimateQuery {
    pub asset: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TakeOrderRequest {
    pub hash160: Option<String>,
    pub order_id: Option<String>,
    pub account_index: Option<u32>,
}

#[derive(Debug, Deserialize)]
pub struct BlocksQuery {
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
pub struct SearchQuery {
    pub q: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct BroadcastPayload {
    pub raw_tx: Option<String>,
    pub raw_tx_hex: Option<String>,
    pub hex: Option<String>,
}
