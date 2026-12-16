use crate::wallet::keystore::types::{SwapRecord, VaultWalletData};

pub fn serialize_payload(
    wallet: Option<&VaultWalletData>,
    records: &[SwapRecord],
    counterparty_pubkeys: &std::collections::HashMap<[u8; 20], String>,
) -> Vec<u8> {
    let est_cap = 1024
        + wallet.map(|w| w.accounts.len().saturating_mul(512)).unwrap_or(0)
        + records.len().saturating_mul(256)
        + counterparty_pubkeys.len().saturating_mul(100);
    let mut buf = Vec::with_capacity(est_cap);
    buf.push(crate::wallet::keystore::types::PAYLOAD_VERSION_V9); // Strict v1.3.0 payload version 9

    if let Some(w) = wallet {
        buf.push(1);
        // TRU Keypair info
        buf.extend_from_slice(&w.priv_key);
        buf.extend_from_slice(&w.created_at.to_le_bytes());
        let addr_bytes = w.address.as_bytes();
        buf.push(addr_bytes.len().min(255) as u8);
        buf.extend_from_slice(&addr_bytes[..addr_bytes.len().min(255)]);

        // Base EVM Key info
        fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> &[u8] {
            if s.len() <= max_bytes {
                return s.as_bytes();
            }
            let mut end = max_bytes;
            while end > 0 && !s.is_char_boundary(end) {
                end -= 1;
            }
            &s.as_bytes()[..end]
        }

        buf.extend_from_slice(&w.base_priv_key);
        let base_addr_bytes = truncate_utf8_bytes(&w.base_address, 255);
        buf.push(base_addr_bytes.len() as u8);
        buf.extend_from_slice(base_addr_bytes);

        // Master 24-word Mnemonic
        let mnem_bytes = truncate_utf8_bytes(&w.base_mnemonic, 255);
        buf.push(mnem_bytes.len() as u8);
        buf.extend_from_slice(mnem_bytes);

        // Multi-account metadata
        buf.extend_from_slice(&w.active_account_index.to_le_bytes());
        buf.extend_from_slice(&(w.accounts.len() as u32).to_le_bytes());
        for acc in &w.accounts {
            buf.extend_from_slice(&acc.index.to_le_bytes());
            let name_bytes = truncate_utf8_bytes(&acc.name, 255);
            buf.push(name_bytes.len() as u8);
            buf.extend_from_slice(name_bytes);
            buf.extend_from_slice(&acc.priv_key);
            let acc_addr_bytes = truncate_utf8_bytes(&acc.address, 255);
            buf.push(acc_addr_bytes.len() as u8);
            buf.extend_from_slice(acc_addr_bytes);
            buf.extend_from_slice(&acc.base_priv_key);
            let acc_baddr_bytes = truncate_utf8_bytes(&acc.base_address, 255);
            buf.push(acc_baddr_bytes.len() as u8);
            buf.extend_from_slice(acc_baddr_bytes);
            buf.extend_from_slice(&acc.created_at.to_le_bytes());

            // Version 7: per-account mnemonic and derivation index
            let m_bytes = truncate_utf8_bytes(&acc.mnemonic, 512);
            buf.extend_from_slice(&(m_bytes.len() as u16).to_le_bytes());
            buf.extend_from_slice(m_bytes);
            buf.extend_from_slice(&acc.derivation_index.to_le_bytes());
        }
    } else {
        buf.push(0);
    }

    buf.extend_from_slice(&(records.len() as u32).to_le_bytes());
    for r in records {
        buf.extend_from_slice(&r.swap_id);
        buf.extend_from_slice(&r.secret);
        buf.extend_from_slice(&r.hash160);
        buf.push(r.direction);
        buf.push(r.step);
        buf.push(r.status);
        buf.extend_from_slice(&r.tru_atoms.to_le_bytes());
        buf.extend_from_slice(&r.usdc_atomic.to_le_bytes());
        buf.extend_from_slice(&r.timelock.to_le_bytes());
        buf.extend_from_slice(&r.created_at.to_le_bytes());

        let b_bytes = r.beneficiary.as_bytes();
        buf.push(b_bytes.len().min(255) as u8);
        buf.extend_from_slice(&b_bytes[..b_bytes.len().min(255)]);
        buf.extend_from_slice(&r.account_index.to_le_bytes());
    }

    buf.extend_from_slice(&(counterparty_pubkeys.len() as u32).to_le_bytes());
    for (h160, pk_hex) in counterparty_pubkeys {
        buf.extend_from_slice(h160);
        let pk_bytes = pk_hex.as_bytes();
        let len = pk_bytes.len().min(255);
        buf.push(len as u8);
        buf.extend_from_slice(&pk_bytes[..len]);
    }

    buf
}

