use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::Ordering;

use crate::chains::evm::parser::parse_abi_bool_word;
use crate::chains::evm::types::TOPIC_SWAP_CREATED;
use crate::core::strip_0x_prefix;
use crate::core::units::usdc_to_atomic;
use crate::relay::protocol::RelayOrderSide;
use crate::relay::state::HotOrderbookState;

use super::types::BaseWatcher;

#[derive(Clone, Debug)]
pub(crate) struct PendingBaseTarget {
    pub(crate) expected_usdc_atomic: u64,
    pub(crate) expected_buyer: String,
    pub(crate) expected_seller: String,
}

fn normalize_evm_addr_opt(raw: &str) -> String {
    let clean = strip_0x_prefix(raw.trim()).to_lowercase();
    if clean.is_empty() {
        String::new()
    } else {
        format!("0x{}", clean)
    }
}

pub(crate) async fn collect_pending_base_targets(
    orderbook: &HotOrderbookState,
) -> HashMap<String, PendingBaseTarget> {
    let onchain = orderbook.confirmed_onchain_hashes.read().await;
    let res = orderbook.matched_reservations.read().await;
    if res.is_empty() {
        return HashMap::new();
    }
    let orders = orderbook.orders.read().await;
    let mut targets = HashMap::new();
    for (order_id, (_, taker_base, _, _)) in res.iter() {
        let Some(order) = orders.get(order_id) else {
            continue;
        };
        if order.chain.eq_ignore_ascii_case("solana") {
            continue;
        }
        let h160 = strip_0x_prefix(&order.hash160_hex).trim().to_lowercase();
        if h160.len() != 40 || onchain.contains(&h160) {
            continue;
        }
        let maker_norm = normalize_evm_addr_opt(&order.maker_base_address);
        let taker_norm = normalize_evm_addr_opt(taker_base);
        let (buyer, seller) = match order.side {
            RelayOrderSide::BuyTru => (maker_norm, taker_norm),
            RelayOrderSide::SellTru => (taker_norm, maker_norm),
        };
        targets.insert(
            h160,
            PendingBaseTarget {
                expected_usdc_atomic: usdc_to_atomic(order.amount_usdc).unwrap_or(0),
                expected_buyer: buyer,
                expected_seller: seller,
            },
        );
    }
    targets
}

pub(crate) fn extract_swap_id_for_matching_log(
    log: &Value,
    expected_htlc: &str,
    expected_usdc: &str,
    targets: &HashMap<String, PendingBaseTarget>,
) -> Option<(String, String)> {
    if log.get("removed").and_then(|r| r.as_bool()).unwrap_or(false) {
        return None;
    }
    let addr = log.get("address").and_then(|v| v.as_str())?.trim();
    if !addr.eq_ignore_ascii_case(expected_htlc.trim()) {
        return None;
    }
    let topics = log.get("topics").and_then(|v| v.as_array())?;
    if topics.len() < 4 || !topics.first()?.as_str()?.eq_ignore_ascii_case(TOPIC_SWAP_CREATED) {
        return None;
    }
    let swap_id = strip_0x_prefix(topics.get(1)?.as_str()?).to_lowercase();
    let t_sender = strip_0x_prefix(topics.get(2)?.as_str()?);
    let t_ben = strip_0x_prefix(topics.get(3)?.as_str()?);
    if swap_id.len() != 64
        || !swap_id.is_ascii()
        || t_sender.len() < 40
        || !t_sender.is_ascii()
        || t_ben.len() < 40
        || !t_ben.is_ascii()
    {
        return None;
    }
    let sender = format!("0x{}", &t_sender[t_sender.len() - 40..]).to_lowercase();
    let beneficiary = format!("0x{}", &t_ben[t_ben.len() - 40..]).to_lowercase();
    let zero_addr = "0x0000000000000000000000000000000000000000";
    if sender == zero_addr || beneficiary == zero_addr || sender == beneficiary {
        return None;
    }
    let data = strip_0x_prefix(log.get("data").and_then(|d| d.as_str())?);
    if data.len() < 256 || !data.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let token = format!("0x{}", &data[24..64]).to_lowercase();
    if !token.eq_ignore_ascii_case(expected_usdc.trim()) {
        return None;
    }
    let h160 = data[128..168].to_lowercase();
    let target = targets.get(&h160)?;
    if (!target.expected_buyer.is_empty() && sender != target.expected_buyer)
        || (!target.expected_seller.is_empty() && beneficiary != target.expected_seller)
    {
        return None;
    }
    let amt_hex = data[64..128].trim_start_matches('0');
    let amount = if amt_hex.is_empty() { 0 } else { u128::from_str_radix(amt_hex, 16).ok()? };
    let tl_hex = data[192..256].trim_start_matches('0');
    let timelock = if tl_hex.is_empty() { 0 } else { u64::from_str_radix(tl_hex, 16).ok()? };
    if timelock == 0 || amount < target.expected_usdc_atomic.saturating_sub(1) as u128 {
        return None;
    }
    Some((swap_id, h160))
}

pub(crate) fn verify_base_htlc_words(
    words_hex: &str,
    expected_usdc: &str,
    expected_h160: &str,
    target: &PendingBaseTarget,
) -> bool {
    let words = strip_0x_prefix(words_hex).trim();
    if words.len() < 512 || !words.bytes().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    let sender = format!("0x{}", &words[24..64]).to_lowercase();
    let beneficiary = format!("0x{}", &words[88..128]).to_lowercase();
    let token = format!("0x{}", &words[152..192]).to_lowercase();
    let zero_addr = "0x0000000000000000000000000000000000000000";
    if sender == zero_addr || beneficiary == zero_addr || sender == beneficiary {
        return false;
    }
    if !token.eq_ignore_ascii_case(expected_usdc.trim()) {
        return false;
    }
    if (!target.expected_buyer.is_empty() && sender != target.expected_buyer)
        || (!target.expected_seller.is_empty() && beneficiary != target.expected_seller)
    {
        return false;
    }
    let amt_hex = words[192..256].trim_start_matches('0');
    let amount = if amt_hex.is_empty() { 0 } else { u128::from_str_radix(amt_hex, 16).unwrap_or(0) };
    let h160 = words[256..296].to_lowercase();
    let tl_hex = words[320..384].trim_start_matches('0');
    let timelock = if tl_hex.is_empty() { 0 } else { u64::from_str_radix(tl_hex, 16).unwrap_or(0) };
    let Ok(refunded) = parse_abi_bool_word(&words[448..512]) else {
        return false;
    };
    !refunded
        && timelock > 0
        && h160 == expected_h160
        && amount >= target.expected_usdc_atomic.saturating_sub(1) as u128
}

impl BaseWatcher {
    async fn rpc_post(&self, payload: &Value) -> Option<Value> {
        self.send_rpc(payload).await.ok()
    }

    pub async fn sync_confirmed_matched_orders(&self, orderbook: &HotOrderbookState) {
        if self.rpc_url.trim().is_empty() || self.htlc_contract.trim().is_empty() {
            return;
        }
        let targets = collect_pending_base_targets(orderbook).await;
        if targets.is_empty() {
            return;
        }
        let blk_payload = json!({ "jsonrpc": "2.0", "id": 1, "method": "eth_blockNumber", "params": [] });
        let Some(blk_val) = self.rpc_post(&blk_payload).await else {
            return;
        };
        let Some(blk_hex) = blk_val.get("result").and_then(|v| v.as_str()) else {
            return;
        };
        let Ok(latest) = u64::from_str_radix(strip_0x_prefix(blk_hex), 16) else {
            return;
        };
        let prev = self.last_htlc_scan_block.load(Ordering::Relaxed);
        let mut cursor = if prev == 0 || prev > latest {
            latest.saturating_sub(2000)
        } else {
            prev.saturating_sub(10).max(latest.saturating_sub(2000))
        };
        let mut all_ok = true;
        while cursor <= latest {
            let chunk_end = (cursor + 499).min(latest);
            let logs_payload = json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "eth_getLogs",
                "params": [{
                    "fromBlock": format!("0x{:x}", cursor),
                    "toBlock": format!("0x{:x}", chunk_end),
                    "address": self.htlc_contract,
                    "topics": [TOPIC_SWAP_CREATED]
                }]
            });
            let Some(logs_val) = self.rpc_post(&logs_payload).await else {
                all_ok = false;
                break;
            };
            let Some(logs) = logs_val.get("result").and_then(|v| v.as_array()) else {
                all_ok = false;
                break;
            };
            for log in logs {
                let Some((swap_id, h160)) =
                    extract_swap_id_for_matching_log(log, &self.htlc_contract, &self.usdc_contract, &targets)
                else {
                    continue;
                };
                let call_payload = json!({
                    "jsonrpc": "2.0",
                    "id": 3,
                    "method": "eth_call",
                    "params": [{ "to": self.htlc_contract, "data": format!("0xeb84e7f2{}", swap_id) }, "latest"]
                });
                let Some(call_val) = self.rpc_post(&call_payload).await else {
                    all_ok = false;
                    continue;
                };
                if let Some(words) = call_val.get("result").and_then(|v| v.as_str()) {
                    if let Some(target) = targets.get(&h160) {
                        if verify_base_htlc_words(words, &self.usdc_contract, &h160, target) {
                            orderbook.mark_onchain_confirmed(&h160).await;
                        }
                    }
                } else {
                    all_ok = false;
                }
            }
            if chunk_end == latest {
                break;
            }
            cursor = chunk_end + 1;
        }
        if all_ok {
            self.last_htlc_scan_block.store(latest, Ordering::Relaxed);
        }
    }
}

