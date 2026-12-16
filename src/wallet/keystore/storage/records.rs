use crate::wallet::keystore::types::SwapRecord;

pub fn deserialize_records_chunk(
    buf: &[u8],
    offset: &mut usize,
) -> Result<Vec<SwapRecord>, String> {
    if *offset == buf.len() {
        return Ok(Vec::new());
    }
    if *offset + 4 > buf.len() {
        return Err("Malformed record count header".to_string());
    }

    let mut count_bytes = [0u8; 4];
    count_bytes.copy_from_slice(&buf[*offset..*offset + 4]);
    let count = u32::from_le_bytes(count_bytes) as usize;
    *offset += 4;
    let remaining_bytes = buf.len().saturating_sub(*offset);
    if count > remaining_bytes / 119 {
        return Err(format!(
            "Malformed record count ({}) exceeds remaining buffer capacity ({} bytes, min 119 bytes/record)",
            count, remaining_bytes
        ));
    }
    let mut records = Vec::with_capacity(count.min(10_000));

    for _ in 0..count {
        if *offset + 119 > buf.len() {
            return Err("Malformed binary record buffer".to_string());
        }

        let mut swap_id = [0u8; 32];
        swap_id.copy_from_slice(&buf[*offset..*offset + 32]);
        *offset += 32;

        let mut secret = [0u8; 32];
        secret.copy_from_slice(&buf[*offset..*offset + 32]);
        *offset += 32;

        let mut hash160 = [0u8; 20];
        hash160.copy_from_slice(&buf[*offset..*offset + 20]);
        *offset += 20;

        let direction = buf[*offset];
        *offset += 1;
        let step = buf[*offset];
        *offset += 1;
        let status = buf[*offset];
        *offset += 1;

        let mut tru_bytes = [0u8; 8];
        tru_bytes.copy_from_slice(&buf[*offset..*offset + 8]);
        let tru_atoms = u64::from_le_bytes(tru_bytes);
        *offset += 8;

        let mut usdc_bytes = [0u8; 8];
        usdc_bytes.copy_from_slice(&buf[*offset..*offset + 8]);
        let usdc_atomic = u64::from_le_bytes(usdc_bytes);
        *offset += 8;

        let mut tl_bytes = [0u8; 4];
        tl_bytes.copy_from_slice(&buf[*offset..*offset + 4]);
        let timelock = u32::from_le_bytes(tl_bytes);
        *offset += 4;

        let mut ca_bytes = [0u8; 8];
        ca_bytes.copy_from_slice(&buf[*offset..*offset + 8]);
        let created_at = u64::from_le_bytes(ca_bytes);
        *offset += 8;

        if *offset >= buf.len() {
            return Err("Malformed beneficiary length".to_string());
        }
        let b_len = buf[*offset] as usize;
        *offset += 1;

        if *offset + b_len > buf.len() {
            return Err("Malformed beneficiary string".to_string());
        }
        let beneficiary = String::from_utf8_lossy(&buf[*offset..*offset + b_len]).to_string();
        *offset += b_len;

        if *offset + 4 > buf.len() {
            return Err("Malformed record account_index".to_string());
        }
        let mut acc_bytes = [0u8; 4];
        acc_bytes.copy_from_slice(&buf[*offset..*offset + 4]);
        *offset += 4;
        let account_index = u32::from_le_bytes(acc_bytes);

        records.push(SwapRecord {
            swap_id,
            secret,
            hash160,
            direction,
            step,
            status,
            tru_atoms,
            usdc_atomic,
            timelock,
            created_at,
            beneficiary,
            account_index,
        });
    }

    Ok(records)
}

pub fn deserialize_counterparty_pubkeys_chunk(
    buf: &[u8],
    offset: &mut usize,
) -> Result<std::collections::HashMap<[u8; 20], String>, String> {
    let mut map = std::collections::HashMap::new();
    if *offset == buf.len() {
        return Ok(map);
    }
    if *offset + 4 > buf.len() {
        return Err("Malformed counterparty pubkey count header".to_string());
    }

    let mut count_bytes = [0u8; 4];
    count_bytes.copy_from_slice(&buf[*offset..*offset + 4]);
    let count = u32::from_le_bytes(count_bytes) as usize;
    *offset += 4;

    let remaining_bytes = buf.len().saturating_sub(*offset);
    if count > remaining_bytes / 21 {
        return Err(format!(
            "Malformed counterparty pubkey count ({}) exceeds remaining buffer capacity ({} bytes)",
            count, remaining_bytes
        ));
    }

    for _ in 0..count {
        if *offset + 21 > buf.len() {
            return Err("Malformed counterparty pubkey entry".to_string());
        }
        let mut h160 = [0u8; 20];
        h160.copy_from_slice(&buf[*offset..*offset + 20]);
        *offset += 20;

        let len = buf[*offset] as usize;
        *offset += 1;
        if *offset + len > buf.len() {
            return Err("Malformed counterparty pubkey string".to_string());
        }
        let pk = String::from_utf8_lossy(&buf[*offset..*offset + len]).to_string();
        *offset += len;
        map.insert(h160, pk);
    }

    Ok(map)
}

pub fn deserialize_records(buf: &[u8]) -> Result<Vec<SwapRecord>, String> {
    let (_, records, _) = super::deserialize_payload(buf)?;
    Ok(records)
}

