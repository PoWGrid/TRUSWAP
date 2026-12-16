//! Pure RLP encoding primitives for EVM serialization (EIP-155).

pub fn rlp_encode_bytes(bytes: &[u8]) -> Vec<u8> {
    if bytes.len() == 1 && bytes[0] < 0x80 {
        vec![bytes[0]]
    } else if bytes.len() <= 55 {
        let mut out = Vec::with_capacity(1 + bytes.len());
        out.push(0x80 + bytes.len() as u8);
        out.extend_from_slice(bytes);
        out
    } else {
        let len_bytes = to_be_bytes_trimmed(bytes.len() as u64);
        let mut out = Vec::with_capacity(1 + len_bytes.len() + bytes.len());
        out.push(0xb7 + len_bytes.len() as u8);
        out.extend_from_slice(&len_bytes);
        out.extend_from_slice(bytes);
        out
    }
}

pub fn rlp_encode_u64(val: u64) -> Vec<u8> {
    if val == 0 {
        vec![0x80]
    } else {
        let bytes = to_be_bytes_trimmed(val);
        rlp_encode_bytes(&bytes)
    }
}

pub fn rlp_encode_u128(val: u128) -> Vec<u8> {
    if val == 0 {
        vec![0x80]
    } else {
        let be = val.to_be_bytes();
        let start = be.iter().position(|&b| b != 0).unwrap_or(be.len());
        rlp_encode_bytes(&be[start..])
    }
}

pub fn rlp_encode_list(items: &[Vec<u8>]) -> Vec<u8> {
    let total_len: usize = items.iter().map(|i| i.len()).sum();
    let mut payload = Vec::with_capacity(total_len);
    for item in items {
        payload.extend_from_slice(item);
    }
    if payload.len() <= 55 {
        let mut out = Vec::with_capacity(1 + payload.len());
        out.push(0xc0 + payload.len() as u8);
        out.extend_from_slice(&payload);
        out
    } else {
        let len_bytes = to_be_bytes_trimmed(payload.len() as u64);
        let mut out = Vec::with_capacity(1 + len_bytes.len() + payload.len());
        out.push(0xf7 + len_bytes.len() as u8);
        out.extend_from_slice(&len_bytes);
        out.extend_from_slice(&payload);
        out
    }
}

pub fn rlp_encode_uint_bytes(b: &[u8]) -> Vec<u8> {
    let start = b.iter().position(|&byte| byte != 0).unwrap_or(b.len());
    let trimmed = &b[start..];
    if trimmed.is_empty() {
        vec![0x80]
    } else if trimmed.len() == 1 && trimmed[0] < 0x80 {
        vec![trimmed[0]]
    } else if trimmed.len() <= 55 {
        let mut out = Vec::with_capacity(1 + trimmed.len());
        out.push(0x80 + trimmed.len() as u8);
        out.extend_from_slice(trimmed);
        out
    } else {
        let len_bytes = to_be_bytes_trimmed(trimmed.len() as u64);
        let mut out = Vec::with_capacity(1 + len_bytes.len() + trimmed.len());
        out.push(0xb7 + len_bytes.len() as u8);
        out.extend_from_slice(&len_bytes);
        out.extend_from_slice(trimmed);
        out
    }
}

pub fn to_be_bytes_trimmed(val: u64) -> Vec<u8> {
    let be = val.to_be_bytes();
    let start = be.iter().position(|&b| b != 0).unwrap_or(be.len());
    be[start..].to_vec()
}

