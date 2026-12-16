use tracing::info;

use super::client::TruLiteClient;

impl TruLiteClient {
    /// Claims locked funds from an on-chain HTLC output on TRU using the revealed secret preimage.
    #[allow(clippy::too_many_arguments)]
    pub async fn claim_htlc(
        &self,
        htlc_txid: &str,
        htlc_vout: u32,
        htlc_atoms: u64,
        htlc_script: &[u8],
        secret: &[u8],
        claimer_priv_key: &[u8; 32],
        destination_address: &str,
    ) -> Result<String, String> {
        let clean_txid = htlc_txid.trim().strip_prefix("0x").unwrap_or(htlc_txid.trim()).to_lowercase();
        if clean_txid.len() != 64 || clean_txid.chars().all(|c| c == '0') || hex::decode(&clean_txid).is_err() {
            return Err("Invalid or zero HTLC transaction ID".to_string());
        }
        if htlc_atoms == 0 {
            return Err("HTLC claim amount must be greater than 0".to_string());
        }
        let target_spk = crate::crypto::address_to_script_pubkey(destination_address)?;

        let signing_key = k256::ecdsa::SigningKey::from_bytes(claimer_priv_key.into())
            .map_err(|e| format!("Invalid claimer key: {}", e))?;

        let parsed = crate::core::script::inspect_canonical_htlc_script(htlc_script)
            .ok_or_else(|| "HTLC script is malformed or not canonical".to_string())?;

        if secret.is_empty() || secret.iter().all(|&b| b == 0) {
            return Err("Secret preimage cannot be empty or all zeroes".to_string());
        }

        let secret_h160 = crate::core::keys::hash160(secret);
        if secret_h160 != parsed.hash160 {
            return Err(format!(
                "Secret preimage does not match HTLC script hash160 (secret hash: {}, script hash: {})",
                hex::encode(secret_h160),
                hex::encode(parsed.hash160)
            ));
        }
        let derived_pk = signing_key.verifying_key().to_sec1_bytes();
        if derived_pk.as_ref() != parsed.claim_pubkey {
            return Err(format!(
                "Claimer private key does not match HTLC script claim_pubkey (derived: {}, script: {})",
                hex::encode(derived_pk),
                hex::encode(parsed.claim_pubkey)
            ));
        }

        // Fee is covered by surplus (min 250 atoms), dynamically sized for WOTS+ or larger outputs
        let estimated_size = (150 + target_spk.len() + secret.len()) as u64;
        let mut fee_atoms = Self::HTLC_CLAIM_FEE_SURPLUS_ATOMS.max(estimated_size + 10);
        let mut claim_atoms = htlc_atoms.saturating_sub(fee_atoms);
        if claim_atoms < Self::DUST_LIMIT_ATOMS {
            return Err(format!(
                "HTLC claim amount ({} atoms after {} atoms fee) is below network dust limit ({} atoms)",
                claim_atoms, fee_atoms, Self::DUST_LIMIT_ATOMS
            ));
        }

        let mut tx = crate::crypto::RawTransaction::new();
        tx.inputs.push(crate::crypto::TxInput {
            txid: clean_txid,
            vout: htlc_vout,
            script_sig: Vec::new(),
            sequence: 0xfffffffd, // BIP 125 Opt-In RBF enabled (< 0xffffffff - 1)
            pub_key: Vec::new(),
        });
        tx.outputs.push(crate::crypto::TxOutput {
            amount_atoms: claim_atoms,
            script_pubkey: target_spk.clone(),
        });

        use k256::ecdsa::signature::hazmat::PrehashSigner;

        let sign_tx = |tx: &crate::crypto::RawTransaction| -> Result<Vec<u8>, String> {
            let sighash = tx.get_sighash(0, htlc_script);
            let (sig, _): (k256::ecdsa::Signature, _) = signing_key
                .sign_prehash(&sighash)
                .map_err(|e| format!("Claim signing failed: {}", e))?;
            let der = sig.normalize_s().to_der();

            if secret.len() != 32 {
                return Err(format!(
                    "HTLC claim secret must be exactly 32 bytes (got {})",
                    secret.len()
                ));
            }
            // script_sig: <sig + 0x01> <secret> OP_TRUE
            let mut script_sig = Vec::with_capacity(1 + der.as_bytes().len() + 1 + 1 + secret.len() + 1);
            script_sig.push((der.as_bytes().len() + 1) as u8);
            script_sig.extend_from_slice(der.as_bytes());
            script_sig.push(0x01); // SIGHASH_ALL
            script_sig.push(secret.len() as u8);
            script_sig.extend_from_slice(secret);
            script_sig.push(0x51); // OP_TRUE (0x51)
            Ok(script_sig)
        };

        tx.inputs[0].script_sig = sign_tx(&tx)?;
        let mut final_raw = tx.serialize_binary();
        let actual_bytes = final_raw.len() as u64;

        // Ensure minimum 1 atom/byte fee rate for TRU mempool acceptance
        if fee_atoms < actual_bytes + 1 {
            fee_atoms = actual_bytes + 10;
            claim_atoms = htlc_atoms.saturating_sub(fee_atoms);
            if claim_atoms < Self::DUST_LIMIT_ATOMS {
                return Err(format!(
                    "HTLC claim amount ({} atoms after {} atoms fee) is below network dust limit ({} atoms)",
                    claim_atoms, fee_atoms, Self::DUST_LIMIT_ATOMS
                ));
            }
            tx.outputs[0].amount_atoms = claim_atoms;
            tx.inputs[0].script_sig = sign_tx(&tx)?;
            final_raw = tx.serialize_binary();
        }

        let txid = tx.compute_txid();
        let raw_hex = hex::encode(&final_raw);
        let pipe_str = tx.to_pipe_string(&txid);

        info!(
            "[TRU-HTLC] HTLC claim transaction signed! TXID: {}, claimed: {:.4} TRU (fee: {} atoms, RBF: enabled)",
            txid, crate::core::units::atoms_to_tru(claim_atoms), fee_atoms
        );

        self.broadcast_raw_tx(&txid, &raw_hex, Some(&pipe_str)).await?;

        Ok(txid)
    }

    /// Refunds expired TRU HTLC coins back to local vault address using OP_CHECKLOCKTIMEVERIFY branch.
    #[allow(clippy::too_many_arguments)]
    pub async fn refund_htlc(
        &self,
        htlc_txid: &str,
        htlc_vout: u32,
        htlc_atoms: u64,
        htlc_script: &[u8],
        timelock: u32,
        refunder_priv_key: &[u8; 32],
        destination_address: &str,
    ) -> Result<String, String> {
        let clean_txid = htlc_txid.trim().strip_prefix("0x").unwrap_or(htlc_txid.trim()).to_lowercase();
        if clean_txid.len() != 64 || clean_txid.chars().all(|c| c == '0') || hex::decode(&clean_txid).is_err() {
            return Err("Invalid or zero HTLC transaction ID".to_string());
        }
        if htlc_atoms == 0 {
            return Err("HTLC refund amount must be greater than 0".to_string());
        }
        let target_spk = crate::crypto::address_to_script_pubkey(destination_address)?;

        let signing_key = k256::ecdsa::SigningKey::from_bytes(refunder_priv_key.into())
            .map_err(|e| format!("Invalid refunder key: {}", e))?;

        let parsed = crate::core::script::inspect_canonical_htlc_script(htlc_script)
            .ok_or_else(|| "HTLC script is malformed or not canonical".to_string())?;

        if timelock < parsed.timelock {
            return Err(format!(
                "Supplied timelock {} is less than script timelock {} (violates OP_CHECKLOCKTIMEVERIFY)",
                timelock, parsed.timelock
            ));
        }

        let derived_pk = signing_key.verifying_key().to_sec1_bytes();
        if derived_pk.as_ref() != parsed.refund_pubkey {
            return Err(format!(
                "Refunder private key does not match HTLC script refund_pubkey (derived: {}, script: {})",
                hex::encode(derived_pk),
                hex::encode(parsed.refund_pubkey)
            ));
        }

        // Fee is covered by surplus (min 250 atoms), dynamically sized for WOTS+ or larger outputs
        let estimated_size = (120 + target_spk.len()) as u64;
        let mut fee_atoms = Self::HTLC_CLAIM_FEE_SURPLUS_ATOMS.max(estimated_size + 10);
        let mut refund_atoms = htlc_atoms.saturating_sub(fee_atoms);
        if refund_atoms < Self::DUST_LIMIT_ATOMS {
            return Err(format!(
                "HTLC refund amount ({} atoms after {} atoms fee) is below network dust limit ({} atoms)",
                refund_atoms, fee_atoms, Self::DUST_LIMIT_ATOMS
            ));
        }

        let mut tx = crate::crypto::RawTransaction::new();
        tx.lock_time = timelock; // Must satisfy OP_CHECKLOCKTIMEVERIFY
        tx.inputs.push(crate::crypto::TxInput {
            txid: clean_txid,
            vout: htlc_vout,
            script_sig: Vec::new(),
            sequence: 0xfffffffd, // Satisfies OP_CHECKLOCKTIMEVERIFY (< 0xffffffff) AND BIP 125 Opt-In RBF (< 0xffffffff - 1)
            pub_key: Vec::new(),
        });
        tx.outputs.push(crate::crypto::TxOutput {
            amount_atoms: refund_atoms,
            script_pubkey: target_spk.clone(),
        });

        use k256::ecdsa::signature::hazmat::PrehashSigner;

        let sign_tx = |tx: &crate::crypto::RawTransaction| -> Result<Vec<u8>, String> {
            let sighash = tx.get_sighash(0, htlc_script);
            let (sig, _): (k256::ecdsa::Signature, _) = signing_key
                .sign_prehash(&sighash)
                .map_err(|e| format!("Refund signing failed: {}", e))?;
            let der = sig.normalize_s().to_der();

            // script_sig: <refund_sig + 0x01> OP_FALSE (0x00 branches to OP_ELSE)
            let mut script_sig = Vec::with_capacity(1 + der.as_bytes().len() + 1 + 1);
            script_sig.push((der.as_bytes().len() + 1) as u8);
            script_sig.extend_from_slice(der.as_bytes());
            script_sig.push(0x01); // SIGHASH_ALL
            script_sig.push(0x00); // OP_FALSE
            Ok(script_sig)
        };

        tx.inputs[0].script_sig = sign_tx(&tx)?;
        let mut final_raw = tx.serialize_binary();
        let actual_bytes = final_raw.len() as u64;

        // Ensure minimum 1 atom/byte fee rate for TRU mempool acceptance
        if fee_atoms < actual_bytes + 1 {
            fee_atoms = actual_bytes + 10;
            refund_atoms = htlc_atoms.saturating_sub(fee_atoms);
            if refund_atoms < Self::DUST_LIMIT_ATOMS {
                return Err(format!(
                    "HTLC refund amount ({} atoms after {} atoms fee) is below network dust limit ({} atoms)",
                    refund_atoms, fee_atoms, Self::DUST_LIMIT_ATOMS
                ));
            }
            tx.outputs[0].amount_atoms = refund_atoms;
            tx.inputs[0].script_sig = sign_tx(&tx)?;
            final_raw = tx.serialize_binary();
        }

        let txid = tx.compute_txid();
        let raw_hex = hex::encode(&final_raw);
        let pipe_str = tx.to_pipe_string(&txid);

        info!(
            "[TRU-HTLC] HTLC refund transaction signed! TXID: {}, refunded: {:.4} TRU",
            txid, crate::core::units::atoms_to_tru(refund_atoms)
        );

        self.broadcast_raw_tx(&txid, &raw_hex, Some(&pipe_str)).await?;

        Ok(txid)
    }
}
