use zeroize::Zeroizing;

use crate::wallet::keystore::types::{VaultAccountData, VaultWalletData};

fn read_slice<'a>(buf: &'a [u8], offset: &mut usize, len: usize, field: &str) -> Result<&'a [u8], String> {
    let end = offset
        .checked_add(len)
        .filter(|&e| e <= buf.len())
        .ok_or_else(|| format!("Corrupt vault: truncated {}", field))?;
    let slice = &buf[*offset..end];
    *offset = end;
    Ok(slice)
}

fn read_key32(buf: &[u8], offset: &mut usize, field: &str) -> Result<Zeroizing<[u8; 32]>, String> {
    let slice = read_slice(buf, offset, 32, field)?;
    let mut key = Zeroizing::new([0u8; 32]);
    key.copy_from_slice(slice);
    Ok(key)
}

fn read_u32_le(buf: &[u8], offset: &mut usize, field: &str) -> Result<u32, String> {
    let mut b = [0u8; 4];
    b.copy_from_slice(read_slice(buf, offset, 4, field)?);
    Ok(u32::from_le_bytes(b))
}

fn read_u64_le(buf: &[u8], offset: &mut usize, field: &str) -> Result<u64, String> {
    let mut b = [0u8; 8];
    b.copy_from_slice(read_slice(buf, offset, 8, field)?);
    Ok(u64::from_le_bytes(b))
}

fn read_u8_str(buf: &[u8], offset: &mut usize, field: &str) -> Result<String, String> {
    let len = *read_slice(buf, offset, 1, field)?.first().unwrap_or(&0) as usize;
    let raw = read_slice(buf, offset, len, field)?;
    Ok(String::from_utf8_lossy(raw).to_string())
}

pub fn parse_v9_wallet(
    buf: &[u8],
    offset: &mut usize,
) -> Result<Option<VaultWalletData>, String> {
    let has_wallet = *read_slice(buf, offset, 1, "wallet flag")?.first().unwrap_or(&0);
    if has_wallet != 1 {
        return Ok(None);
    }

    let priv_key = read_key32(buf, offset, "TRU private key")?;
    let created_at = read_u64_le(buf, offset, "wallet created_at")?;
    let address = read_u8_str(buf, offset, "TRU wallet address")?;

    let base_priv_key = read_key32(buf, offset, "Base private key")?;
    let base_address = read_u8_str(buf, offset, "Base wallet address")?;

    let mnem_len = *read_slice(buf, offset, 1, "base mnemonic length")?.first().unwrap_or(&0) as usize;
    let raw_mnem = read_slice(buf, offset, mnem_len, "base mnemonic")?;
    let base_mnemonic = zeroize::Zeroizing::new(
        std::str::from_utf8(raw_mnem)
            .map_err(|_| "Corrupt vault: invalid UTF-8 in base mnemonic".to_string())?
            .to_string(),
    );

    let active_account_index = read_u32_le(buf, offset, "active account index")?;
    let acc_count = read_u32_le(buf, offset, "account count")? as usize;
    if acc_count > 64 {
        return Err("Corrupt vault: account count exceeds limit (64)".to_string());
    }

    let mut accounts = Vec::with_capacity(acc_count);
    for _ in 0..acc_count {
        let idx = read_u32_le(buf, offset, "account index")?;
        let name = read_u8_str(buf, offset, "account name")?;
        let pk = read_key32(buf, offset, "account TRU key")?;
        let addr = read_u8_str(buf, offset, "account TRU address")?;
        let bpk = read_key32(buf, offset, "account Base key")?;
        let baddr = read_u8_str(buf, offset, "account Base address")?;
        let c_at = read_u64_le(buf, offset, "account created_at")?;

        let mut m_len_bytes = [0u8; 2];
        m_len_bytes.copy_from_slice(read_slice(buf, offset, 2, "account mnemonic length")?);
        let m_len = u16::from_le_bytes(m_len_bytes) as usize;
        if m_len > 512 {
            return Err("Corrupt vault: account mnemonic length exceeds limit".to_string());
        }
        let raw_m = read_slice(buf, offset, m_len, "account mnemonic")?;
        let acc_mnemonic = std::str::from_utf8(raw_m)
            .map_err(|_| "Corrupt vault: invalid UTF-8 in account mnemonic".to_string())?
            .to_string();
        let acc_d_idx = read_u32_le(buf, offset, "account derivation_index")?;

        accounts.push(VaultAccountData {
            index: idx,
            name,
            priv_key: *pk,
            address: addr,
            base_priv_key: *bpk,
            base_address: baddr,
            created_at: c_at,
            mnemonic: acc_mnemonic,
            derivation_index: acc_d_idx,
        });
    }

    let final_accounts = if accounts.is_empty() {
        vec![VaultAccountData {
            index: 0,
            name: "Account 1".to_string(),
            priv_key: *priv_key,
            address: address.clone(),
            base_priv_key: *base_priv_key,
            base_address: base_address.clone(),
            created_at,
            mnemonic: base_mnemonic.as_str().to_string(),
            derivation_index: 0,
        }]
    } else {
        accounts
    };

    Ok(Some(VaultWalletData {
        priv_key: *priv_key,
        address,
        base_priv_key: *base_priv_key,
        base_address,
        base_mnemonic: base_mnemonic.as_str().to_string(),
        created_at,
        active_account_index,
        accounts: final_accounts,
    }))
}


#[cfg(test)]
mod tests {
    use super::read_slice;

    #[test]
    fn test_read_slice_prevents_overflow_and_truncation() {
        let buf = [1u8, 2, 3, 4];
        let mut off = usize::MAX - 2;
        assert!(read_slice(&buf, &mut off, 8, "overflow_field").is_err());

        let mut off_eof = 2;
        assert!(read_slice(&buf, &mut off_eof, 4, "truncated_field").is_err());

        let mut off_ok = 1;
        assert_eq!(read_slice(&buf, &mut off_ok, 2, "ok").unwrap(), &[2, 3]);
        assert_eq!(off_ok, 3);
    }
}
