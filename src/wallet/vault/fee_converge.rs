use crate::wallet::vault::TruLiteClient;

impl TruLiteClient {
    /// Iteratively converges TX signatures, fee, and optional change/sweep outputs until stable.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn converge_tx_fee_and_change(
        tx: &mut crate::crypto::RawTransaction,
        accumulated_atoms: u64,
        reserved_atoms: u64,
        fixed_outputs: usize,
        is_sweep: bool,
        min_fee_atoms: u64,
        vault_spk: &[u8],
        priv_key: &[u8; 32],
        pub_key: &[u8; 33],
    ) -> Result<(u64, u64), String> {
        let vin_count = tx.inputs.len();
        let mut allow_change = !is_sweep;
        let mut final_change = 0u64;
        // Keep required fee monotonically non-decreasing across re-sign iterations so random
        // low-S DER length jitter on large multi-input TXs cannot oscillate without converging.
        let mut max_req_fee = min_fee_atoms;

        for _ in 0..6 {
            for i in 0..vin_count {
                tx.sign_p2pkh_input(i, vault_spk, priv_key, pub_key)?;
            }
            let actual_bytes = tx.serialize_binary().len();
            let iter_fee = ((actual_bytes as u64).saturating_add(10)).max(min_fee_atoms);
            max_req_fee = max_req_fee.max(iter_fee);
            let req_fee = max_req_fee;
            let mut changed = false;

            if is_sweep {
                let sweep_net = accumulated_atoms.saturating_sub(req_fee);
                if sweep_net < Self::DUST_LIMIT_ATOMS {
                    return Err(format!(
                        "Net sweep withdrawal amount ({} atoms after {} atoms fee) is below network dust limit ({} atoms)",
                        sweep_net, req_fee, Self::DUST_LIMIT_ATOMS
                    ));
                }
                if tx.outputs[0].amount_atoms != sweep_net {
                    tx.outputs[0].amount_atoms = sweep_net;
                    changed = true;
                }
            } else {
                let avail = accumulated_atoms
                    .checked_sub(reserved_atoms.saturating_add(req_fee))
                    .ok_or_else(|| {
                        format!(
                            "Insufficient spendable balance after exact fee calculation (have {} atoms, need {} + {} fee)",
                            accumulated_atoms, reserved_atoms, req_fee
                        )
                    })?;
                if allow_change && avail >= Self::DUST_LIMIT_ATOMS {
                    if tx.outputs.len() == fixed_outputs {
                        tx.outputs.push(crate::crypto::TxOutput {
                            amount_atoms: avail,
                            script_pubkey: vault_spk.to_vec(),
                        });
                        changed = true;
                    } else if tx.outputs[fixed_outputs].amount_atoms != avail {
                        tx.outputs[fixed_outputs].amount_atoms = avail;
                        changed = true;
                    }
                    final_change = avail;
                } else {
                    if tx.outputs.len() > fixed_outputs {
                        tx.outputs.truncate(fixed_outputs);
                        allow_change = false;
                        changed = true;
                    }
                    final_change = 0;
                }
            }

            if !changed {
                let total_out: u64 = tx.outputs.iter().map(|o| o.amount_atoms).sum();
                let paid_fee = accumulated_atoms.saturating_sub(total_out);
                if paid_fee >= (actual_bytes as u64).max(min_fee_atoms) {
                    return Ok((paid_fee, final_change));
                }
            }
        }

        for i in 0..vin_count {
            tx.sign_p2pkh_input(i, vault_spk, priv_key, pub_key)?;
        }
        let final_bytes = tx.serialize_binary().len();
        let total_out: u64 = tx.outputs.iter().map(|o| o.amount_atoms).sum();
        let paid_fee = accumulated_atoms
            .checked_sub(total_out)
            .ok_or_else(|| "Transaction outputs exceed accumulated input atoms".to_string())?;
        let min_req = (final_bytes as u64).max(min_fee_atoms);
        if paid_fee < min_req {
            return Err(format!(
                "Transaction fee convergence failed: paid {} atoms < required {} atoms",
                paid_fee, min_req
            ));
        }
        Ok((paid_fee, final_change))
    }
}

