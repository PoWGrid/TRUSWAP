const BASE58_ALPHABET: &[u8; 58] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";

/// Encodes raw bytes to Bitcoin-style Base58 string
pub fn base58_encode(data: &[u8]) -> String {
    let mut zeros = 0;
    while zeros < data.len() && data[zeros] == 0 {
        zeros += 1;
    }

    let size = (data.len() - zeros) * 138 / 100 + 1;
    let mut digits = vec![0u8; size];

    for &byte in &data[zeros..] {
        let mut carry = byte as u32;
        for digit in digits.iter_mut().rev() {
            carry += (*digit as u32) << 8;
            *digit = (carry % 58) as u8;
            carry /= 58;
        }
    }

    let mut i = 0;
    while i < digits.len() && digits[i] == 0 {
        i += 1;
    }

    let mut res = String::with_capacity(zeros + (digits.len() - i));
    for _ in 0..zeros {
        res.push('1');
    }
    for &digit in &digits[i..] {
        res.push(BASE58_ALPHABET[digit as usize] as char);
    }
    res
}

/// Decodes a Bitcoin-style Base58 string to raw bytes
pub fn base58_decode(s: &str) -> Option<Vec<u8>> {
    let mut zeros = 0;
    while zeros < s.len() && s.as_bytes()[zeros] == b'1' {
        zeros += 1;
    }

    let mut b58 = Vec::with_capacity(s.len());
    for c in s.bytes() {
        let val = match c {
            b'1'..=b'9' => c - b'1',
            b'A'..=b'H' => c - b'A' + 9,
            b'J'..=b'N' => c - b'J' + 17,
            b'P'..=b'Z' => c - b'P' + 22,
            b'a'..=b'k' => c - b'a' + 33,
            b'm'..=b'z' => c - b'm' + 44,
            _ => return None,
        };
        b58.push(val);
    }

    let mut out: Vec<u8> = Vec::with_capacity(s.len());
    for &digit in &b58[zeros..] {
        let mut carry = digit as u32;
        let mut j = 0;
        while j < out.len() || carry != 0 {
            if j >= out.len() {
                out.push(0);
            }
            carry += (out[j] as u32) * 58;
            out[j] = (carry & 0xff) as u8;
            carry >>= 8;
            j += 1;
        }
    }

    let mut result = vec![0u8; zeros];
    for &byte in out.iter().rev() {
        result.push(byte);
    }
    Some(result)
}

