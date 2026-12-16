//! EVM transaction construction, EIP-155 / EIP-1559 signing, RBF fee bumps, and execution.

use secp256k1::ecdsa::RecoverableSignature;
use secp256k1::{Message, Secp256k1, SecretKey};
use serde_json::json;
use sha3::{Digest, Keccak256};

use super::rlp::{
    rlp_encode_bytes, rlp_encode_list, rlp_encode_u128, rlp_encode_u64, rlp_encode_uint_bytes,
};
use super::{EvmSigner, MAX_SAFE_GAS_PRICE_WEI};

/// Bumps an EVM gas fee by +25% (at least +1 wei) for RBF replacement, failing closed above `MAX_SAFE_GAS_PRICE_WEI`.
pub(crate) fn bump_fee_rbf(fee_wei: u64) -> Result<u64, String> {
    let bumped = fee_wei
        .checked_mul(125)
        .map(|v| (v / 100).max(fee_wei.saturating_add(1)))
        .ok_or_else(|| "RBF gas fee bump overflow".to_string())?;
    if bumped > MAX_SAFE_GAS_PRICE_WEI {
        return Err(format!(
            "RBF bumped gas fee {} wei exceeds safe cap {} wei",
            bumped, MAX_SAFE_GAS_PRICE_WEI
        ));
    }
    Ok(bumped)
}

fn sign_digest_secp256k1(
    priv_key: &[u8; 32],
    digest: &[u8],
) -> Result<(u64, [u8; 32], [u8; 32]), String> {
    let secp = Secp256k1::new();
    let message = Message::from_digest_slice(digest).map_err(|e| e.to_string())?;
    let mut secret_key = SecretKey::from_slice(priv_key).map_err(|e| e.to_string())?;
    let sig: RecoverableSignature = secp.sign_ecdsa_recoverable(&message, &secret_key);
    secret_key.non_secure_erase();
    let (rec_id, sig_bytes) = sig.serialize_compact();

    let mut r = [0u8; 32];
    let mut s = [0u8; 32];
    r.copy_from_slice(&sig_bytes[0..32]);
    s.copy_from_slice(&sig_bytes[32..64]);
    Ok((rec_id.to_i32() as u64, r, s))
}

/// Encodes and signs an EIP-155 legacy (type-0) transaction, returning `(raw_bytes, 0x-tx-hash)`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn encode_signed_legacy_tx(
    chain_id: u64,
    nonce: u64,
    gas_price: u64,
    gas_limit: u64,
    to_bytes: &[u8],
    value: u128,
    data: &[u8],
    priv_key: &[u8; 32],
) -> Result<(Vec<u8>, String), String> {
    let raw_items = vec![
        rlp_encode_u64(nonce),
        rlp_encode_u64(gas_price),
        rlp_encode_u64(gas_limit),
        rlp_encode_bytes(to_bytes),
        rlp_encode_u128(value),
        rlp_encode_bytes(data),
        rlp_encode_u64(chain_id),
        rlp_encode_u64(0),
        rlp_encode_u64(0),
    ];

    let signing_rlp = rlp_encode_list(&raw_items);
    let tx_hash_bytes = Keccak256::digest(&signing_rlp);
    let (rec_id, r, s) = sign_digest_secp256k1(priv_key, &tx_hash_bytes)?;
    let v = chain_id * 2 + 35 + rec_id;

    let mut signed_items = Vec::with_capacity(9);
    signed_items.extend(raw_items.into_iter().take(6));
    signed_items.push(rlp_encode_u64(v));
    signed_items.push(rlp_encode_uint_bytes(&r));
    signed_items.push(rlp_encode_uint_bytes(&s));

    let signed_rlp = rlp_encode_list(&signed_items);
    let tx_hash = format!("0x{}", hex::encode(Keccak256::digest(&signed_rlp)));
    Ok((signed_rlp, tx_hash))
}

/// Encodes and signs an EIP-1559 (type-2) transaction (`0x02 || rlp(...)`), returning `(raw_bytes, 0x-tx-hash)`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn encode_signed_eip1559_tx(
    chain_id: u64,
    nonce: u64,
    max_priority_fee: u64,
    max_fee: u64,
    gas_limit: u64,
    to_bytes: &[u8],
    value: u128,
    data: &[u8],
    priv_key: &[u8; 32],
) -> Result<(Vec<u8>, String), String> {
    let empty_access_list = rlp_encode_list(&[]);

    // Signing payload: 0x02 || rlp([chainId, nonce, maxPriorityFeePerGas, maxFeePerGas, gasLimit, to, value, data, accessList])
    let base_fields = vec![
        rlp_encode_u64(chain_id),
        rlp_encode_u64(nonce),
        rlp_encode_u64(max_priority_fee),
        rlp_encode_u64(max_fee),
        rlp_encode_u64(gas_limit),
        rlp_encode_bytes(to_bytes),
        rlp_encode_u128(value),
        rlp_encode_bytes(data),
        empty_access_list,
    ];

    let mut signing_payload = Vec::with_capacity(1 + 256);
    signing_payload.push(0x02);
    signing_payload.extend_from_slice(&rlp_encode_list(&base_fields));

    let tx_hash_bytes = Keccak256::digest(&signing_payload);
    let (y_parity, r, s) = sign_digest_secp256k1(priv_key, &tx_hash_bytes)?;

    let mut signed_fields = base_fields;
    signed_fields.push(rlp_encode_u64(y_parity));
    signed_fields.push(rlp_encode_uint_bytes(&r));
    signed_fields.push(rlp_encode_uint_bytes(&s));

    let mut signed_payload = Vec::with_capacity(1 + 320);
    signed_payload.push(0x02);
    signed_payload.extend_from_slice(&rlp_encode_list(&signed_fields));

    let tx_hash = format!("0x{}", hex::encode(Keccak256::digest(&signed_payload)));
    Ok((signed_payload, tx_hash))
}

impl EvmSigner {
    async fn broadcast_raw_tx(
        &self,
        signed_bytes: &[u8],
        expected_tx_hash: &str,
    ) -> Result<String, String> {
        let raw_hex = format!("0x{}", hex::encode(signed_bytes));
        let payload = json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "eth_sendRawTransaction",
            "params": [raw_hex]
        });

        let res = self.send_rpc(&payload).await?;
        tracing::info!("[EVM-SIGNER] eth_sendRawTransaction response: {:?}", res);
        if let Some(err) = res.get("error").filter(|e| !e.is_null()) {
            let err_str = err.to_string();
            let err_low = err_str.to_ascii_lowercase();
            if err_low.contains("already known") {
                tracing::info!(
                    "[EVM-SIGNER] Transaction already known in network mempool: {}",
                    expected_tx_hash
                );
                return Ok(expected_tx_hash.to_string());
            }
            if err_low.contains("nonce too low") {
                // P1-1 / P1-2 defense: query across ALL fallback RPCs (defeating lagging primary RPC)
                // to check whether this exact signed tx was already mined or accepted before allowing
                // any nonce bump retry. If mined with status=0x0 (reverted), return a distinct error
                // (without "nonce too low") so the caller learns of the revert instead of Ok(tx_hash).
                if let Ok(Some(receipt)) = self
                    .send_rpc_find_non_null(&json!({
                        "jsonrpc": "2.0",
                        "id": 13,
                        "method": "eth_getTransactionReceipt",
                        "params": [expected_tx_hash]
                    }))
                    .await
                {
                    let is_rev = receipt
                        .get("status")
                        .map(|s| s == "0x0" || s == "0" || s == 0)
                        .unwrap_or(false);
                    if is_rev {
                        return Err(format!(
                            "Transaction {} already mined and reverted on-chain",
                            expected_tx_hash
                        ));
                    }
                    tracing::info!(
                        "[EVM-SIGNER] Transaction {} already mined (receipt ok) despite 'nonce too low'; suppressing duplicate retry.",
                        expected_tx_hash
                    );
                    return Ok(expected_tx_hash.to_string());
                }
                if matches!(
                    self.send_rpc_find_non_null(&json!({
                        "jsonrpc": "2.0",
                        "id": 14,
                        "method": "eth_getTransactionByHash",
                        "params": [expected_tx_hash]
                    }))
                    .await,
                    Ok(Some(_))
                ) {
                    tracing::info!(
                        "[EVM-SIGNER] Transaction {} already pending/mined despite 'nonce too low'; suppressing duplicate retry.",
                        expected_tx_hash
                    );
                    return Ok(expected_tx_hash.to_string());
                }
            }
            return Err(format!("RPC error on eth_sendRawTransaction: {}", err));
        }

        let rpc_hash =
            crate::chains::evm::signer::rpc::extract_clean_hex(&res, "eth_sendRawTransaction")?;
        if rpc_hash.len() != 64 || !rpc_hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!(
                "eth_sendRawTransaction returned malformed tx hash: 0x{}",
                rpc_hash
            ));
        }
        let expected_clean = expected_tx_hash.strip_prefix("0x").unwrap_or(expected_tx_hash);
        if !rpc_hash.eq_ignore_ascii_case(expected_clean) {
            return Err(format!(
                "eth_sendRawTransaction returned mismatched tx hash (got 0x{}, expected 0x{})",
                rpc_hash, expected_clean
            ));
        }
        Ok(format!("0x{}", rpc_hash.to_ascii_lowercase()))
    }

    /// Executes an EVM transaction with serialized nonce allocation, EIP-1559 type-2 signing (or legacy fallback),
    /// dynamic gas estimation, and automatic RBF fee-bump retries on replacement/underpriced errors.
    pub async fn execute_transaction(
        &self,
        to: &str,
        value: u128,
        data: &[u8],
        fallback_gas_limit: u64,
    ) -> Result<String, String> {
        self.execute_transaction_inner(to, value, data, fallback_gas_limit, false)
            .await
    }

    /// Strict variant that refuses to broadcast if `eth_estimateGas` fails for any reason (e.g. claim preimage protection).
    pub(crate) async fn execute_transaction_strict(
        &self,
        to: &str,
        value: u128,
        data: &[u8],
        fallback_gas_limit: u64,
    ) -> Result<String, String> {
        self.execute_transaction_inner(to, value, data, fallback_gas_limit, true)
            .await
    }

    async fn execute_transaction_inner(
        &self,
        to: &str,
        value: u128,
        data: &[u8],
        fallback_gas_limit: u64,
        require_simulation: bool,
    ) -> Result<String, String> {
        let mut lock = self.tx_lock.lock().await;

        let rpc_pending = self.get_nonce().await?;
        let rpc_latest = self.get_mined_nonce().await.unwrap_or(rpc_pending);

        let mut nonce = match *lock {
            Some(tracked) => {
                if rpc_pending > tracked || rpc_latest > tracked {
                    let advanced = rpc_pending.max(rpc_latest);
                    *lock = Some(advanced);
                    advanced
                } else {
                    tracked
                }
            }
            None => {
                let initial = rpc_pending.max(rpc_latest);
                *lock = Some(initial);
                initial
            }
        };

        let eip1559_fees = self.get_eip1559_fees().await?;
        let mut legacy_gas_price = if eip1559_fees.is_none() {
            Some(self.get_gas_price().await?)
        } else {
            None
        };

        let gas_limit = match self.estimate_tx_gas(to, value, data).await {
            Ok(estimated) => estimated.max(fallback_gas_limit),
            Err(e) => {
                let low = e.to_ascii_lowercase();
                if require_simulation
                    || low.contains("revert")
                    || low.contains("invalid evm address")
                    || low.contains("insufficient funds")
                    || low.contains("exceeds balance")
                    || low.contains("exceeds allowance")
                    || low.contains("execution")
                    || low.contains("evm simulation")
                {
                    tracing::warn!("[EVM-SIGNER] Refusing to broadcast transaction: {}", e);
                    return Err(e);
                }
                tracing::debug!(
                    "[EVM-SIGNER] Gas estimation failed ({}), falling back to limit {}",
                    e,
                    fallback_gas_limit
                );
                fallback_gas_limit
            }
        };

        let mut curr_1559 = eip1559_fees;
        for attempt in 0..3u8 {
            let send_res = match curr_1559 {
                Some((prio, max_fee)) => {
                    self.sign_and_send_tx_eip1559(
                        nonce, prio, max_fee, gas_limit, to, value, data,
                    )
                    .await
                }
                None => {
                    let gp = legacy_gas_price.unwrap_or(1_000_000);
                    self.sign_and_send_tx(nonce, gp, gas_limit, to, value, data)
                        .await
                }
            };

            match send_res {
                Ok(tx_hash) => {
                    *lock = Some(nonce.checked_add(1).ok_or_else(|| "EVM nonce overflow".to_string())?);
                    return Ok(tx_hash);
                }
                Err(e) => {
                    let low = e.to_ascii_lowercase();
                    if attempt < 2
                        && (low.contains("replacement transaction underpriced")
                            || low.contains("underpriced")
                            || low.contains("fee too low")
                            || low.contains("max fee per gas less than block base fee"))
                    {
                        if let Some((prio, max_fee)) = curr_1559 {
                            let (fresh_prio, fresh_max) = self
                                .get_eip1559_fees()
                                .await
                                .ok()
                                .flatten()
                                .unwrap_or((prio, max_fee));
                            let next_prio = bump_fee_rbf(prio)?.max(fresh_prio);
                            let next_max = bump_fee_rbf(max_fee)?.max(fresh_max).max(next_prio);
                            tracing::warn!(
                                "[EVM-SIGNER] RBF bump attempt {} for nonce {}: maxFee {} -> {}",
                                attempt + 1,
                                nonce,
                                max_fee,
                                next_max
                            );
                            curr_1559 = Some((next_prio, next_max));
                            continue;
                        } else if let Some(gp) = legacy_gas_price {
                            let fresh_gp = self.get_gas_price().await.unwrap_or(gp);
                            let next_gp = bump_fee_rbf(gp)?.max(fresh_gp);
                            tracing::warn!(
                                "[EVM-SIGNER] RBF legacy bump attempt {} for nonce {}: gasPrice {} -> {}",
                                attempt + 1,
                                nonce,
                                gp,
                                next_gp
                            );
                            legacy_gas_price = Some(next_gp);
                            continue;
                        }
                    }
                    if attempt == 0 && low.contains("nonce too low") {
                        let fresh = self.get_nonce().await.unwrap_or(nonce);
                        if fresh > nonce {
                            nonce = fresh;
                            *lock = Some(fresh);
                            continue;
                        }
                    }
                    *lock = None;
                    return Err(e);
                }
            }
        }

        *lock = None;
        Err("EVM transaction broadcast exhausted retries".to_string())
    }

    /// Signs an EIP-155 legacy transaction and sends it to the RPC via `eth_sendRawTransaction`.
    pub(crate) async fn sign_and_send_tx(
        &self,
        nonce: u64,
        gas_price: u64,
        gas_limit: u64,
        to: &str,
        value: u128,
        data: &[u8],
    ) -> Result<String, String> {
        let clean_to = Self::validate_evm_addr_hex(to, true)?;
        let to_bytes =
            hex::decode(&clean_to).map_err(|e| format!("Invalid 'to' address hex: {}", e))?;

        let (signed_rlp, expected_tx_hash) = encode_signed_legacy_tx(
            self.chain_id,
            nonce,
            gas_price,
            gas_limit,
            &to_bytes,
            value,
            data,
            &self.priv_key,
        )?;

        tracing::info!(
            "[EVM-SIGNER] Broadcast legacy tx expected_hash: {} (nonce={}, gas_price={}, gas_limit={}, to={}, value={})",
            expected_tx_hash, nonce, gas_price, gas_limit, to, value
        );
        self.broadcast_raw_tx(&signed_rlp, &expected_tx_hash).await
    }

    /// Signs an EIP-1559 (type-2) transaction and sends it to the RPC via `eth_sendRawTransaction`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn sign_and_send_tx_eip1559(
        &self,
        nonce: u64,
        max_priority_fee: u64,
        max_fee: u64,
        gas_limit: u64,
        to: &str,
        value: u128,
        data: &[u8],
    ) -> Result<String, String> {
        let clean_to = Self::validate_evm_addr_hex(to, true)?;
        let to_bytes =
            hex::decode(&clean_to).map_err(|e| format!("Invalid 'to' address hex: {}", e))?;

        let (signed_payload, expected_tx_hash) = encode_signed_eip1559_tx(
            self.chain_id,
            nonce,
            max_priority_fee,
            max_fee,
            gas_limit,
            &to_bytes,
            value,
            data,
            &self.priv_key,
        )?;

        tracing::info!(
            "[EVM-SIGNER] Broadcast EIP-1559 tx expected_hash: {} (nonce={}, prio={}, max_fee={}, gas_limit={}, to={}, value={})",
            expected_tx_hash, nonce, max_priority_fee, max_fee, gas_limit, to, value
        );
        self.broadcast_raw_tx(&signed_payload, &expected_tx_hash).await
    }
}

