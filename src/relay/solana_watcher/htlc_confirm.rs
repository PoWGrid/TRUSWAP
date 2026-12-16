use base64::Engine;
use serde_json::json;
use std::collections::HashMap;

use crate::core::keys::base58_encode;
use crate::core::strip_0x_prefix;
use crate::core::units::usdc_to_atomic;
use crate::relay::protocol::RelayOrderSide;
use crate::relay::state::HotOrderbookState;

use super::types::SolanaWatcher;

#[derive(Clone, Debug)]
pub(crate) struct PendingSolanaTarget {
    pub(crate) expected_usdc_atomic: u64,
    pub(crate) expected_buyer: String,
    pub(crate) expected_seller: String,
}

async fn collect_pending_solana_targets(
    orderbook: &HotOrderbookState,
) -> HashMap<[u8; 20], PendingSolanaTarget> {
    let onchain = orderbook.confirmed_onchain_hashes.read().await;
    let res = orderbook.matched_reservations.read().await;
    if res.is_empty() {
        return HashMap::new();
    }
    let orders = orderbook.orders.read().await;
    let mut targets = HashMap::new();
    for (order_id, (_, _, taker_sol, _)) in res.iter() {
        let Some(order) = orders.get(order_id) else {
            continue;
        };
        if !order.chain.eq_ignore_ascii_case("solana") {
            continue;
        }
        let clean = strip_0x_prefix(&order.hash160_hex).trim().to_lowercase();
        if onchain.contains(&clean) {
            continue;
        }
        let Ok(bytes) = hex::decode(&clean) else {
            continue;
        };
        let Ok(h160) = <[u8; 20]>::try_from(bytes.as_slice()) else {
            continue;
        };
        if h160 == [0u8; 20] {
            continue;
        }
        let maker_sol = order.maker_solana_address.as_deref().unwrap_or("").trim().to_string();
        let taker_s = taker_sol.as_deref().unwrap_or("").trim().to_string();
        let (buyer, seller) = match order.side {
            RelayOrderSide::BuyTru => (maker_sol, taker_s),
            RelayOrderSide::SellTru => (taker_s, maker_sol),
        };
        targets.insert(
            h160,
            PendingSolanaTarget {
                expected_usdc_atomic: usdc_to_atomic(order.amount_usdc).unwrap_or(0),
                expected_buyer: buyer,
                expected_seller: seller,
            },
        );
    }
    targets
}

pub(crate) fn verify_solana_swap_account(
    data: &[u8],
    program_id: &str,
    expected_usdc_mint: &str,
    targets: &HashMap<[u8; 20], PendingSolanaTarget>,
) -> Option<String> {
    if data.len() != 231 || data[0] != 1 || !matches!(data[1], 1 | 2 | 4) {
        return None;
    }
    let h160: [u8; 20] = data[170..190].try_into().ok()?;
    if !crate::core::keys::is_valid_swap_hash160(&h160) {
        return None;
    }
    let target = targets.get(&h160)?;
    if data[2..34] == [0u8; 32] || data[34..66] == [0u8; 32] || data[66..98] == [0u8; 32] {
        return None;
    }
    if data[34..66] == data[66..98] {
        return None;
    }
    let mint = base58_encode(&data[98..130]);
    if mint != expected_usdc_mint.trim() {
        return None;
    }
    let (swap_pda_b58, _) =
        crate::chains::solana::pda::find_program_address(&[b"htlc_swap", &data[2..34]], program_id).ok()?;
    let expected_escrow_b58 =
        crate::chains::solana::pda::find_associated_token_address(&swap_pda_b58, &mint).ok()?;
    if base58_encode(&data[130..162]) != expected_escrow_b58 {
        return None;
    }
    let sender = base58_encode(&data[34..66]);
    let receiver = base58_encode(&data[66..98]);
    if (!target.expected_buyer.is_empty() && sender != target.expected_buyer)
        || (!target.expected_seller.is_empty() && receiver != target.expected_seller)
    {
        return None;
    }
    let amount = u64::from_le_bytes(data[162..170].try_into().ok()?);
    let timelock = i64::from_le_bytes(data[190..198].try_into().ok()?);
    if timelock <= 0 || amount < target.expected_usdc_atomic.saturating_sub(1) {
        return None;
    }
    Some(hex::encode(h160))
}

impl SolanaWatcher {
    pub async fn sync_confirmed_matched_orders(&self, orderbook: &HotOrderbookState) {
        if self.rpc_url.trim().is_empty() || self.program_id.trim().is_empty() {
            return;
        }
        let targets = collect_pending_solana_targets(orderbook).await;
        if targets.is_empty() {
            return;
        }
        // Query per-target with memcmp on hash160 (offset 170) to avoid unfiltered full-program scans
        // and verify each returned account's pubkey equals the canonical Swap PDA!
        for target_h160 in targets.keys() {
            let payload = json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "getProgramAccounts",
                "params": [
                    self.program_id,
                    {
                        "encoding": "base64",
                        "commitment": "confirmed",
                        "filters": [
                            { "dataSize": 231 },
                            {
                                "memcmp": {
                                    "offset": 170,
                                    "bytes": base58_encode(target_h160)
                                }
                            }
                        ]
                    }
                ]
            });
            let Ok(val) = self.send_rpc(&payload).await else {
                continue;
            };
            let Some(accounts) = val.get("result").and_then(|v| v.as_array()) else {
                continue;
            };
            for acc in accounts {
                let Some(acc_pubkey) = acc.get("pubkey").and_then(|p| p.as_str()) else {
                    continue;
                };
                let Some(data_b64) = acc
                    .get("account")
                    .and_then(|a| a.get("data"))
                    .and_then(|d| d.as_array())
                    .and_then(|arr| arr.first())
                    .and_then(|s| s.as_str())
                else {
                    continue;
                };
                let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(data_b64) else {
                    continue;
                };
                if raw.len() == 231 {
                    let Ok((expected_pda, _)) = crate::chains::solana::pda::find_program_address(
                        &[b"htlc_swap", &raw[2..34]],
                        &self.program_id,
                    ) else {
                        continue;
                    };
                    if acc_pubkey != expected_pda {
                        continue;
                    }
                }
                if let Some(h160_hex) = verify_solana_swap_account(&raw, &self.program_id, &self.usdc_mint, &targets) {
                    orderbook.mark_onchain_confirmed(&h160_hex).await;
                }
            }
        }
    }
}

