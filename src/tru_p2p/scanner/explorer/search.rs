use crate::tru_p2p::scanner::BlockScanner;

impl BlockScanner {
    /// Performs unified search across block heights, block hashes, transaction IDs, addresses, and swaps
    pub async fn search_explorer(&self, query: &str) -> serde_json::Value {
        let clean = query.trim();

        // 1. Direct block query by numeric height
        if let Ok(height) = clean.parse::<u32>() {
            let b_cache = self.block_cache.read().await;
            if let Some(blk) = b_cache.get(&height) {
                return serde_json::json!({
                    "found": true,
                    "type": "block",
                    "target_type": "block",
                    "block": blk,
                    "data": blk,
                });
            }
        }

        // 2. Direct block query by block hash
        {
            let b_cache = self.block_cache.read().await;
            if let Some(blk) = b_cache
                .values()
                .find(|b| b.hash.eq_ignore_ascii_case(clean))
            {
                return serde_json::json!({
                    "found": true,
                    "type": "block",
                    "target_type": "block",
                    "block": blk,
                    "data": blk,
                });
            }
        }

        // 3. Direct transaction query by txid
        if let Some(tx) = self.get_tx_details(clean).await {
            return serde_json::json!({
                "found": true,
                "type": "tx",
                "target_type": "tx",
                "tx": tx,
                "data": tx,
            });
        }

        // 4. Address balance, UTXO, and transaction search with case-insensitive resolution & valid TRU address fallback
        // Acquire locks strictly in canonical hierarchy (address_utxos -> address_balances -> address_total_received -> address_total_sent -> address_tx_map)
        // by resolving metadata and dropping locks before scanning address_utxos.
        {
            let matched_meta = {
                let balances = self.address_balances.read().await;
                let total_recv = self.address_total_received.read().await;
                let total_sent = self.address_total_sent.read().await;
                let tx_map = self.address_tx_map.read().await;

                let matched_addr = if balances.contains_key(clean)
                    || total_recv.contains_key(clean)
                    || tx_map.contains_key(clean)
                {
                    Some(clean.to_string())
                } else if let Some(k) = balances.keys().find(|k| k.eq_ignore_ascii_case(clean)) {
                    Some(k.clone())
                } else if let Some(k) = total_recv.keys().find(|k| k.eq_ignore_ascii_case(clean)) {
                    Some(k.clone())
                } else if let Some(k) = tx_map.keys().find(|k| k.eq_ignore_ascii_case(clean)) {
                    Some(k.clone())
                } else if crate::core::keys::tru_address_to_pkh(clean).is_some() {
                    Some(clean.to_string())
                } else {
                    None
                };

                matched_addr.map(|target_addr| {
                    let bal_atoms = balances.get(&target_addr).copied().unwrap_or(0);
                    let rec_atoms = total_recv.get(&target_addr).copied().unwrap_or(bal_atoms);
                    let sent_atoms = total_sent.get(&target_addr).copied().unwrap_or(0);
                    let tx_list = tx_map.get(&target_addr).cloned().unwrap_or_default();
                    (target_addr, bal_atoms, rec_atoms, sent_atoms, tx_list)
                })
            };

            if let Some((target_addr, bal_atoms, rec_atoms, sent_atoms, tx_list)) = matched_meta {
                let utxos_lock = self.address_utxos.read().await;
                let mut utxos = Vec::new();
                for (id, (addr, atoms)) in utxos_lock.iter() {
                    if addr == &target_addr {
                        let parts: Vec<&str> = id.split(':').collect();
                        let txid = parts.first().unwrap_or(&"").to_string();
                        let vout: u32 = parts.get(1).and_then(|v| v.parse().ok()).unwrap_or(0);
                        utxos.push(serde_json::json!({
                            "txid": txid,
                            "vout": vout,
                            "amount_atoms": atoms,
                            "amount_tru": crate::core::units::atoms_to_tru(*atoms),
                        }));
                    }
                }
                drop(utxos_lock);

                let bal_tru = crate::core::units::atoms_to_tru(bal_atoms);
                let rec_tru = crate::core::units::atoms_to_tru(rec_atoms);
                let sent_tru = crate::core::units::atoms_to_tru(sent_atoms);

                let addr_data = serde_json::json!({
                    "address": target_addr,
                    "balance_atoms": bal_atoms,
                    "balance_tru": bal_tru,
                    "total_received_tru": rec_tru,
                    "total_sent_tru": sent_tru,
                    "tx_count": tx_list.len(),
                    "txids": tx_list,
                    "utxo_count": utxos.len(),
                    "utxos": utxos,
                });

                return serde_json::json!({
                    "found": true,
                    "type": "address",
                    "target_type": "address",
                    "address": target_addr,
                    "balance_atoms": bal_atoms,
                    "balance_tru": bal_tru,
                    "total_received_tru": rec_tru,
                    "total_sent_tru": sent_tru,
                    "utxo_count": utxos.len(),
                    "tx_count": tx_list.len(),
                    "txids": tx_list,
                    "utxos": utxos,
                    "data": addr_data,
                });
            }
        }

        // 5. Swap lookup by hash160 or outpoint
        {
            let swaps = self.all_swaps.read().await;
            if let Some(swap) = swaps
                .values()
                .find(|s| s.hash160_hex.eq_ignore_ascii_case(clean) || format!("{}:{}", s.txid, s.vout) == clean)
            {
                return serde_json::json!({
                    "found": true,
                    "type": "swap",
                    "target_type": "swap",
                    "swap": swap,
                    "data": swap,
                });
            }
        }

        serde_json::json!({
            "found": false,
            "type": "not_found",
            "target_type": "not_found",
            "query": clean,
            "error": format!("No matching block, transaction, or address observed for '{}'", clean),
        })
    }
}

