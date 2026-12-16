use crate::core::keys::tru_address_to_pkh;

/// Validates and parses a TRU quantum WOTS+ descriptor:
/// Format: `truq1:<138 or 208 hex chars representing 69 or 104 bytes canonical script>:<16 hex chars checksum>`
pub fn parse_tru_quantum_descriptor(addr: &str) -> Option<Vec<u8>> {
    let trimmed = addr.trim();
    if !trimmed.starts_with("truq1:") || !trimmed.is_ascii() {
        return None;
    }
    let (script_hex, checksum_hex, expected_len) = if trimmed.len() == 161 {
        if trimmed.as_bytes()[144] != b':' {
            return None;
        }
        (&trimmed[6..144], &trimmed[145..161], 69)
    } else if trimmed.len() == 231 {
        if trimmed.as_bytes()[214] != b':' {
            return None;
        }
        (&trimmed[6..214], &trimmed[215..231], 104)
    } else {
        return None;
    };

    let script_bytes = hex::decode(script_hex).ok()?;
    if script_bytes.len() != expected_len {
        return None;
    }

    if script_bytes[0] != 0x51
        || script_bytes[1] != 32
        || script_bytes[34] != 32
        || script_bytes[67] != 0xbb
        || script_bytes[script_bytes.len() - 1] != 0x51
    {
        return None;
    }

    if expected_len == 104
        && (script_bytes[68] != 33
            || (script_bytes[69] != 2 && script_bytes[69] != 3)
            || script_bytes[102] != 0xad)
    {
        return None;
    }

    let digest = crate::core::keys::sha256(&script_bytes);
    let expected_checksum = hex::encode(&digest[..8]);
    if !expected_checksum.eq_ignore_ascii_case(checksum_hex) {
        return None;
    }
    Some(script_bytes)
}

/// Checks whether an address is a valid TRU destination (P2PKH or Quantum WOTS+ descriptor)
pub fn is_valid_tru_destination(addr: &str) -> bool {
    tru_address_to_pkh(addr).is_some() || parse_tru_quantum_descriptor(addr).is_some()
}

/// Converts a TRU mainnet address to its canonical scriptPubKey hex string
pub fn tru_address_to_spk(addr: &str) -> Option<String> {
    if let Some(quantum_spk) = parse_tru_quantum_descriptor(addr) {
        return Some(hex::encode(quantum_spk));
    }
    let pkh = tru_address_to_pkh(addr)?;
    Some(format!("76a914{}88ac", hex::encode(pkh)))
}

/// Converts a TRU P2PKH address or quantum WOTS+ descriptor into scriptPubKey bytes
pub fn address_to_script_pubkey(addr: &str) -> Result<Vec<u8>, String> {
    if let Some(quantum_spk) = parse_tru_quantum_descriptor(addr) {
        return Ok(quantum_spk);
    }
    let pkh = tru_address_to_pkh(addr)
        .ok_or_else(|| format!("Invalid TRU address: {}", addr))?;
    let mut spk = Vec::with_capacity(25);
    spk.push(0x76); // OP_DUP
    spk.push(0xa9); // OP_HASH160
    spk.push(0x14); // PUSH 20
    spk.extend_from_slice(&pkh);
    spk.push(0x88); // OP_EQUALVERIFY
    spk.push(0xac); // OP_CHECKSIG
    Ok(spk)
}

/// Constructs canonical 103-byte TRU HTLC script:
/// Format:
/// OP_IF OP_HASH160 <20-byte hash160> OP_EQUALVERIFY <33-byte claim_pubkey> OP_CHECKSIG
/// OP_ELSE <4-byte timelock> OP_CHECKLOCKTIMEVERIFY OP_DROP <33-byte refund_pubkey> OP_CHECKSIG OP_ENDIF
pub fn build_canonical_htlc_script(
    hash160: &[u8; 20],
    claim_pubkey: &[u8; 33],
    refund_pubkey: &[u8; 33],
    timelock: u32,
) -> Vec<u8> {
    let mut script = Vec::with_capacity(103);
    script.push(0x63); // OP_IF
    script.push(0xa9); // OP_HASH160
    script.push(0x14); // Push 20 bytes
    script.extend_from_slice(hash160);
    script.push(0x88); // OP_EQUALVERIFY
    script.push(0x21); // Push 33 bytes
    script.extend_from_slice(claim_pubkey);
    script.push(0xac); // OP_CHECKSIG
    script.push(0x67); // OP_ELSE
    script.push(0x04); // Push 4 bytes
    script.extend_from_slice(&timelock.to_le_bytes());
    script.push(0xb1); // OP_CHECKLOCKTIMEVERIFY
    script.push(0x75); // OP_DROP
    script.push(0x21); // Push 33 bytes
    script.extend_from_slice(refund_pubkey);
    script.push(0xac); // OP_CHECKSIG
    script.push(0x68); // OP_ENDIF
    script
}

/// Parsed HTLC Script Components
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedHtlcScript {
    pub hash160: [u8; 20],
    pub claim_pubkey: [u8; 33],
    pub refund_pubkey: [u8; 33],
    pub timelock: u32,
}

/// Inspects a script to determine whether it matches the canonical TRUSWAP 103-byte HTLC structure
pub fn inspect_canonical_htlc_script(script: &[u8]) -> Option<ParsedHtlcScript> {
    if script.len() != 103 {
        return None;
    }
    if script[0] != 0x63 || script[1] != 0xa9 || script[2] != 0x14 {
        return None;
    }
    let mut hash160 = [0u8; 20];
    hash160.copy_from_slice(&script[3..23]);

    if script[23] != 0x88 || script[24] != 0x21 {
        return None;
    }
    let mut claim_pubkey = [0u8; 33];
    claim_pubkey.copy_from_slice(&script[25..58]);

    if script[58] != 0xac || script[59] != 0x67 || script[60] != 0x04 {
        return None;
    }
    let timelock = u32::from_le_bytes(script[61..65].try_into().ok()?);

    if script[65] != 0xb1 || script[66] != 0x75 || script[67] != 0x21 {
        return None;
    }
    let mut refund_pubkey = [0u8; 33];
    refund_pubkey.copy_from_slice(&script[68..101]);

    // SEC-64: Canonical compressed secp256k1 public keys must strictly start with 0x02 or 0x03
    if (claim_pubkey[0] != 0x02 && claim_pubkey[0] != 0x03)
        || (refund_pubkey[0] != 0x02 && refund_pubkey[0] != 0x03)
        || claim_pubkey == refund_pubkey
        || hash160 == [0u8; 20]
        || timelock == 0
    {
        return None;
    }

    if script[101] != 0xac || script[102] != 0x68 {
        return None;
    }

    Some(ParsedHtlcScript {
        hash160,
        claim_pubkey,
        refund_pubkey,
        timelock,
    })
}

/// Security validation errors for incoming TRU HTLC outputs
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HtlcValidationError {
    MalformedScript,
    HashlockMismatch,
    ClaimPubkeyMismatch,
    Underfunded {
        actual_atoms: u64,
        expected_atoms: u64,
    },
    TimelockExpiredOrTooShort {
        script_timelock: u32,
        min_timelock: u32,
    },
}

impl std::fmt::Display for HtlcValidationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MalformedScript => write!(f, "Malformed HTLC script"),
            Self::HashlockMismatch => write!(f, "Hashlock does not match expected secret hash"),
            Self::ClaimPubkeyMismatch => write!(f, "Claim pubkey does not match our wallet"),
            Self::Underfunded { actual_atoms, expected_atoms } => {
                write!(f, "Underfunded: actual {} atoms < expected {} atoms", actual_atoms, expected_atoms)
            }
            Self::TimelockExpiredOrTooShort { script_timelock, min_timelock } => {
                write!(f, "Timelock expired or too short: script {} < minimum {}", script_timelock, min_timelock)
            }
        }
    }
}

/// Strict validation for TRU Buyer HTLC lock
pub fn validate_buyer_tru_htlc(
    script: &[u8],
    actual_atoms: u64,
    expected_hash160: &[u8; 20],
    expected_claim_pubkey: &[u8; 33],
    min_expected_atoms: u64,
    min_timelock: u32,
) -> Result<ParsedHtlcScript, HtlcValidationError> {
    let parsed = inspect_canonical_htlc_script(script)
        .ok_or(HtlcValidationError::MalformedScript)?;

    if &parsed.hash160 != expected_hash160 {
        return Err(HtlcValidationError::HashlockMismatch);
    }

    if &parsed.claim_pubkey != expected_claim_pubkey {
        return Err(HtlcValidationError::ClaimPubkeyMismatch);
    }

    if actual_atoms < min_expected_atoms {
        return Err(HtlcValidationError::Underfunded {
            actual_atoms,
            expected_atoms: min_expected_atoms,
        });
    }

    // BIP-65: when enforcing timelock bounds (min_timelock > 0), require UNIX-timestamp
    // range (>= 500_000_000) so block-height CLTV scripts cannot bypass expiry checks.
    if min_timelock > 0 {
        let required_timelock = min_timelock.max(500_000_000);
        if parsed.timelock < required_timelock {
            return Err(HtlcValidationError::TimelockExpiredOrTooShort {
                script_timelock: parsed.timelock,
                min_timelock: required_timelock,
            });
        }
    }

    Ok(parsed)
}

pub const MIN_TIMELOCK_DELTA_SECS: u32 = 7200; // 2 hours minimum (7200s)
pub const MIN_FIRST_LOCK_REMAINING_SECS: u32 = 10800; // 3 hours minimum (10800s)
pub const MAX_HTLC_TIMELOCK_SECS: u32 = 7 * 86400 - 3600;
pub const DEFAULT_FIRST_LOCK_TIMELOCK_SECS: u32 = 14400;
/// Minimum remaining timelock buffer on counter-chain USDC HTLC before Seller reveals preimage in auto-claim.
pub const MIN_COUNTERCHAIN_CLAIM_BUFFER_SECS: u32 = 1800;
/// Minimum remaining timelock buffer enforced at low-level EVM/Solana claim signers.
pub const MIN_SIGNER_CLAIM_BUFFER_SECS: u64 = 120;

/// Normalizes an initiator (first-locker) HTLC timelock so the responder always has at least
/// MIN_FIRST_LOCK_REMAINING_SECS plus a 300s confirmation buffer before counter-locking.
pub fn normalize_first_lock_timelock(timelock: u32, now_sec: u32) -> u32 {
    let min_tl = now_sec.saturating_add(MIN_FIRST_LOCK_REMAINING_SECS + 300);
    let max_tl = now_sec.saturating_add(MAX_HTLC_TIMELOCK_SECS);
    let base_tl = if timelock >= min_tl {
        timelock
    } else {
        now_sec.saturating_add(DEFAULT_FIRST_LOCK_TIMELOCK_SECS)
    };
    base_tl.min(max_tl)
}

/// Calculates the safe asymmetric timelock for the second (responder) lock in an atomic swap.
pub fn calculate_asymmetric_timelock(
    first_lock_timelock: u32,
    now_sec: u32,
) -> Result<u32, String> {
    if first_lock_timelock <= now_sec {
        return Err("First lock timelock has already expired".to_string());
    }
    let remaining = first_lock_timelock - now_sec;
    if remaining < MIN_FIRST_LOCK_REMAINING_SECS {
        return Err(format!(
            "Insufficient timelock remaining on first lock: {}s remaining, minimum required is {}s (3 hours)",
            remaining, MIN_FIRST_LOCK_REMAINING_SECS
        ));
    }

    let delta = if remaining >= 18000 {
        10800
    } else {
        MIN_TIMELOCK_DELTA_SECS
    };

    let second_lock_timelock = first_lock_timelock.saturating_sub(delta);
    if second_lock_timelock <= now_sec.saturating_add(3600) {
        return Err(format!(
            "Computed second lock timelock is too close to expiration: {}s remaining, minimum required is 3600s (1 hour)",
            second_lock_timelock.saturating_sub(now_sec)
        ));
    }

    Ok(second_lock_timelock)
}

/// Decodes an unsigned little-endian integer (<= 8 bytes) matching TRU-Core `decodeU64LE`.
fn decode_tru_u64_le(bytes: &[u8]) -> Option<u64> {
    if bytes.len() > 8 {
        return None;
    }
    let mut val = 0u64;
    for (i, &b) in bytes.iter().enumerate() {
        val |= (b as u64) << (8 * i);
    }
    Some(val)
}

/// Pure RFC 7693 BLAKE2b-256 (unkeyed, 32-byte digest), matching TRU-Core `crypto_generichash_blake2b(..., 32, ...)`.
fn blake2b_256(input: &[u8]) -> [u8; 32] {
    const IV: [u64; 8] = [
        0x6a09e667f3bcc908, 0xbb67ae8584caa73b, 0x3c6ef372fe94f82b, 0xa54ff53a5f1d36f1,
        0x510e527fade682d1, 0x9b05688c2b3e6c1f, 0x1f83d9abfb41bd6b, 0x5be0cd19137e2179,
    ];
    const SIGMA: [[usize; 16]; 12] = [
        [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
        [14, 10, 4, 8, 9, 15, 13, 6, 1, 12, 0, 2, 11, 7, 5, 3],
        [11, 8, 12, 0, 5, 2, 15, 13, 10, 14, 3, 6, 7, 1, 9, 4],
        [7, 9, 3, 1, 13, 12, 11, 14, 2, 6, 5, 10, 4, 0, 15, 8],
        [9, 0, 5, 7, 2, 4, 10, 15, 14, 1, 11, 12, 6, 8, 3, 13],
        [2, 12, 6, 10, 0, 11, 8, 3, 4, 13, 7, 5, 15, 14, 1, 9],
        [12, 5, 1, 15, 14, 13, 4, 10, 0, 7, 6, 3, 9, 2, 8, 11],
        [13, 11, 7, 14, 12, 1, 3, 9, 5, 0, 15, 4, 8, 6, 2, 10],
        [6, 15, 14, 9, 11, 3, 0, 8, 12, 2, 13, 7, 1, 4, 10, 5],
        [10, 2, 8, 4, 7, 6, 1, 5, 15, 11, 9, 14, 3, 12, 13, 0],
        [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
        [14, 10, 4, 8, 9, 15, 13, 6, 1, 12, 0, 2, 11, 7, 5, 3],
    ];
    #[inline(always)]
    fn g(v: &mut [u64; 16], a: usize, b: usize, c: usize, d: usize, x: u64, y: u64) {
        v[a] = v[a].wrapping_add(v[b]).wrapping_add(x);
        v[d] = (v[d] ^ v[a]).rotate_right(32);
        v[c] = v[c].wrapping_add(v[d]);
        v[b] = (v[b] ^ v[c]).rotate_right(24);
        v[a] = v[a].wrapping_add(v[b]).wrapping_add(y);
        v[d] = (v[d] ^ v[a]).rotate_right(16);
        v[c] = v[c].wrapping_add(v[d]);
        v[b] = (v[b] ^ v[c]).rotate_right(63);
    }
    fn compress(h: &mut [u64; 8], block: &[u8; 128], t: u128, last: bool) {
        let mut m = [0u64; 16];
        for (i, chunk) in block.chunks_exact(8).enumerate() {
            m[i] = u64::from_le_bytes([
                chunk[0], chunk[1], chunk[2], chunk[3], chunk[4], chunk[5], chunk[6], chunk[7],
            ]);
        }
        let mut v = [0u64; 16];
        v[..8].copy_from_slice(h);
        v[8..].copy_from_slice(&IV);
        v[12] ^= t as u64;
        v[13] ^= (t >> 64) as u64;
        if last {
            v[14] = !v[14];
        }
        for s in &SIGMA {
            g(&mut v, 0, 4, 8, 12, m[s[0]], m[s[1]]);
            g(&mut v, 1, 5, 9, 13, m[s[2]], m[s[3]]);
            g(&mut v, 2, 6, 10, 14, m[s[4]], m[s[5]]);
            g(&mut v, 3, 7, 11, 15, m[s[6]], m[s[7]]);
            g(&mut v, 0, 5, 10, 15, m[s[8]], m[s[9]]);
            g(&mut v, 1, 6, 11, 12, m[s[10]], m[s[11]]);
            g(&mut v, 2, 7, 8, 13, m[s[12]], m[s[13]]);
            g(&mut v, 3, 4, 9, 14, m[s[14]], m[s[15]]);
        }
        for i in 0..8 {
            h[i] ^= v[i] ^ v[i + 8];
        }
    }

    let mut h = IV;
    h[0] ^= 0x0101_0000 ^ 32u64; // fanout=1, depth=1, keylen=0, outlen=32
    let mut offset = 0usize;
    let mut t = 0u128;
    while input.len().saturating_sub(offset) > 128 {
        let mut block = [0u8; 128];
        block.copy_from_slice(&input[offset..offset + 128]);
        t += 128;
        compress(&mut h, &block, t, false);
        offset += 128;
    }
    let rem = &input[offset..];
    let mut last_block = [0u8; 128];
    last_block[..rem.len()].copy_from_slice(rem);
    t += rem.len() as u128;
    compress(&mut h, &last_block, t, true);

    let mut out = [0u8; 32];
    for (i, word) in h.iter().take(4).enumerate() {
        out[i * 8..(i + 1) * 8].copy_from_slice(&word.to_le_bytes());
    }
    out
}

/// Encodes a `u64` into minimal little-endian bytes (0 -> empty), matching TRU-Core post-50k `OP_SIZE` output.
fn encode_tru_u64_le_minimal(mut val: u64) -> Vec<u8> {
    let mut out = Vec::new();
    while val > 0 {
        out.push((val & 0xff) as u8);
        val >>= 8;
    }
    out
}

/// Result of evaluating a TRU-Core `scriptSig`.
struct ScriptEvalOutcome {
    stack: Vec<Vec<u8>>,
    completed: bool,
    context_tainted: bool,
}

/// Evaluates `scriptSig` using TRU-Core consensus VM semantics.
/// `ctx_bool_placeholder` controls placeholder truthiness for context-dependent opcodes
/// (`OP_CHECKSIG`, `OP_CHECKMULTISIG`, `OP_DELEGATECHECK`, `OP_CHAINSTATECHECK`) when
/// exploring both branch directions of tainted `OP_IF`/`OP_NOTIF` constructs.
fn eval_scriptsig_stack_inner(script_bytes: &[u8], ctx_bool_placeholder: bool) -> ScriptEvalOutcome {
    // Match TRU-Core tru_limits.h consensus limits
    const MAX_STACK_ITEMS: usize = 1000;
    const MAX_ITEM_BYTES: usize = 65_536;
    const MAX_SCRIPT_OPS: usize = 1000;

    let mut items: Vec<Vec<u8>> = Vec::new();
    let mut exec_stack: Vec<bool> = Vec::new();
    let mut cursor = 0;
    let mut op_count: usize = 0;
    let mut context_tainted = false;
    let ctx_bool_byte = u8::from(ctx_bool_placeholder);

    let fail = |stack: Vec<Vec<u8>>, tainted: bool| ScriptEvalOutcome {
        stack,
        completed: false,
        context_tainted: tainted,
    };

    while cursor < script_bytes.len() {
        let op = script_bytes[cursor];
        cursor += 1;
        let executing = exec_stack.iter().all(|&b| b);

        // Push-data opcodes must advance `cursor` even inside non-executing IF branches;
        // enforce MAX_ITEM_BYTES only when executing (matching TRU-Core).
        match op {
            0x01..=0x4b => {
                let len = op as usize;
                if len > script_bytes.len().saturating_sub(cursor) {
                    return fail(items, context_tainted);
                }
                if executing {
                    if len > MAX_ITEM_BYTES {
                        return fail(items, context_tainted);
                    }
                    items.push(script_bytes[cursor..cursor + len].to_vec());
                }
                cursor += len;
                if items.len() > MAX_STACK_ITEMS {
                    return fail(items, context_tainted);
                }
                continue;
            }
            0x4c => {
                if cursor >= script_bytes.len() {
                    return fail(items, context_tainted);
                }
                let len = script_bytes[cursor] as usize;
                cursor += 1;
                if len > script_bytes.len().saturating_sub(cursor) {
                    return fail(items, context_tainted);
                }
                if executing {
                    if len > MAX_ITEM_BYTES {
                        return fail(items, context_tainted);
                    }
                    items.push(script_bytes[cursor..cursor + len].to_vec());
                }
                cursor += len;
                if items.len() > MAX_STACK_ITEMS {
                    return fail(items, context_tainted);
                }
                continue;
            }
            0x4d => {
                if script_bytes.len().saturating_sub(cursor) < 2 {
                    return fail(items, context_tainted);
                }
                let len = u16::from_le_bytes([script_bytes[cursor], script_bytes[cursor + 1]]) as usize;
                cursor += 2;
                if len > script_bytes.len().saturating_sub(cursor) {
                    return fail(items, context_tainted);
                }
                if executing {
                    if len > MAX_ITEM_BYTES {
                        return fail(items, context_tainted);
                    }
                    items.push(script_bytes[cursor..cursor + len].to_vec());
                }
                cursor += len;
                if items.len() > MAX_STACK_ITEMS {
                    return fail(items, context_tainted);
                }
                continue;
            }
            0x4e => {
                if script_bytes.len().saturating_sub(cursor) < 4 {
                    return fail(items, context_tainted);
                }
                let len = u32::from_le_bytes([
                    script_bytes[cursor],
                    script_bytes[cursor + 1],
                    script_bytes[cursor + 2],
                    script_bytes[cursor + 3],
                ]) as usize;
                cursor += 4;
                if len > script_bytes.len().saturating_sub(cursor) {
                    return fail(items, context_tainted);
                }
                if executing {
                    if len > MAX_ITEM_BYTES {
                        return fail(items, context_tainted);
                    }
                    items.push(script_bytes[cursor..cursor + len].to_vec());
                }
                cursor += len;
                if items.len() > MAX_STACK_ITEMS {
                    return fail(items, context_tainted);
                }
                continue;
            }
            _ => {}
        }

        // Count non-push opcodes (matching TRU-Core AnalyzeScriptResources MAX_SCRIPT_OPS = 1000)
        if op > 0x60 {
            op_count += 1;
            if op_count > MAX_SCRIPT_OPS {
                return fail(items, context_tainted);
            }
        }

        // Control flow opcodes are tracked even inside non-executing branches
        match op {
            0x63 | 0x64 => {
                // OP_IF / OP_NOTIF
                if !executing {
                    exec_stack.push(false);
                } else {
                    let Some(cond_item) = items.pop() else {
                        return fail(items, context_tainted);
                    };
                    let truthy = is_script_stack_item_truthy(&cond_item);
                    exec_stack.push(if op == 0x63 { truthy } else { !truthy });
                }
                continue;
            }
            0x67 => {
                // OP_ELSE
                let Some(last) = exec_stack.last_mut() else {
                    return fail(items, context_tainted);
                };
                *last = !*last;
                continue;
            }
            0x68 => {
                // OP_ENDIF
                if exec_stack.pop().is_none() {
                    return fail(items, context_tainted);
                }
                continue;
            }
            _ => {}
        }

        if !executing {
            continue;
        }

        match op {
            0x00 => items.push(Vec::new()),
            // Note: OP_1NEGATE (0x4f) is rejected by TRU-Core unsigned-only VM
            0x51..=0x60 => {
                let num = op - 0x50;
                items.push(vec![num]);
            }
            // OP_NOP and post-50k reserved upgrade NOPs (0xbd..=0xc2; 0xbb/0xbc are active WOTS/Market ops)
            0x61 | 0xbd..=0xc2 => {}
            // OP_VERIFY
            0x69 => {
                let Some(val) = items.pop() else {
                    return fail(items, context_tainted);
                };
                if !is_script_stack_item_truthy(&val) {
                    return fail(items, context_tainted);
                }
            }
            // OP_RETURN (0x6a) and OP_HALT (0xfc) terminate EvaluateScript(scriptSig) returning true
            0x6a | 0xfc => {
                return ScriptEvalOutcome {
                    stack: items,
                    completed: true,
                    context_tainted,
                };
            }
            // OP_2DUP
            0x6e => {
                if items.len() < 2 {
                    return fail(items, context_tainted);
                }
                let a = items[items.len() - 2].clone();
                let b = items[items.len() - 1].clone();
                items.push(a);
                items.push(b);
            }
            // OP_DROP
            0x75 => {
                if items.pop().is_none() {
                    return fail(items, context_tainted);
                }
            }
            // OP_DUP
            0x76 => {
                let Some(top) = items.last().cloned() else {
                    return fail(items, context_tainted);
                };
                items.push(top);
            }
            // OP_NIP
            0x77 => {
                if items.len() < 2 {
                    return fail(items, context_tainted);
                }
                let idx = items.len() - 2;
                items.remove(idx);
            }
            // OP_OVER
            0x78 => {
                if items.len() < 2 {
                    return fail(items, context_tainted);
                }
                let second = items[items.len() - 2].clone();
                items.push(second);
            }
            // OP_SWAP
            0x7c => {
                let n = items.len();
                if n < 2 {
                    return fail(items, context_tainted);
                }
                items.swap(n - 1, n - 2);
            }
            // OP_CAT: concatenate second-from-top || top
            0x7e => {
                let Some(b) = items.pop() else {
                    return fail(items, context_tainted);
                };
                let Some(mut a) = items.pop() else {
                    return fail(items, context_tainted);
                };
                if a.len().saturating_add(b.len()) > MAX_ITEM_BYTES {
                    return fail(items, context_tainted);
                }
                a.extend_from_slice(&b);
                items.push(a);
            }
            // OP_LEFT: TRU-Core parses <= 4-byte LE int and requires 1 <= size <= data.len()
            0x80 => {
                let Some(n_bytes) = items.pop() else {
                    return fail(items, context_tainted);
                };
                if n_bytes.is_empty() || n_bytes.len() > 4 {
                    return fail(items, context_tainted);
                }
                let mut n_i32 = 0i32;
                for (i, &b) in n_bytes.iter().enumerate() {
                    n_i32 |= (b as i32) << (8 * i);
                }
                let Some(src) = items.pop() else {
                    return fail(items, context_tainted);
                };
                if n_i32 <= 0 || (n_i32 as usize) > src.len() {
                    return fail(items, context_tainted);
                }
                items.push(src[..(n_i32 as usize)].to_vec());
            }
            // OP_SIZE: minimal LE byte length (matching TRU-Core post-50k tru09::sizeValue)
            0x82 => {
                let Some(top) = items.last() else {
                    return fail(items, context_tainted);
                };
                items.push(encode_tru_u64_le_minimal(top.len() as u64));
            }
            // OP_EQUAL / OP_EQUALVERIFY
            0x87 | 0x88 => {
                let Some(b) = items.pop() else {
                    return fail(items, context_tainted);
                };
                let Some(a) = items.pop() else {
                    return fail(items, context_tainted);
                };
                let eq = a == b;
                if op == 0x87 {
                    items.push(vec![u8::from(eq)]);
                } else if !eq {
                    return fail(items, context_tainted);
                }
            }
            // OP_ADD / OP_MUL (unsigned <= 8-byte LE u64)
            0x93 | 0x95 => {
                let Some(rhs_bytes) = items.pop() else {
                    return fail(items, context_tainted);
                };
                let Some(lhs_bytes) = items.pop() else {
                    return fail(items, context_tainted);
                };
                let (Some(lhs), Some(rhs)) = (decode_tru_u64_le(&lhs_bytes), decode_tru_u64_le(&rhs_bytes)) else {
                    return fail(items, context_tainted);
                };
                let res = if op == 0x93 {
                    lhs.checked_add(rhs)
                } else {
                    lhs.checked_mul(rhs)
                };
                let Some(val) = res else {
                    return fail(items, context_tainted);
                };
                // TRU-Core OP_ADD / OP_MUL always push fixed 8-byte little-endian u64le(val)
                items.push(val.to_le_bytes().to_vec());
            }
            // Unsigned comparisons: OP_LESSTHAN / OP_GREATERTHAN / OP_LESSTHANOREQUAL / OP_GREATERTHANOREQUAL
            0x9f..=0xa2 => {
                let Some(rhs_bytes) = items.pop() else {
                    return fail(items, context_tainted);
                };
                let Some(lhs_bytes) = items.pop() else {
                    return fail(items, context_tainted);
                };
                let (Some(lhs), Some(rhs)) = (decode_tru_u64_le(&lhs_bytes), decode_tru_u64_le(&rhs_bytes)) else {
                    return fail(items, context_tainted);
                };
                let cond = match op {
                    0x9f => lhs < rhs,
                    0xa0 => lhs > rhs,
                    0xa1 => lhs <= rhs,
                    _ => lhs >= rhs,
                };
                items.push(vec![u8::from(cond)]);
            }
            // OP_HASH160
            0xa9 => {
                let Some(top) = items.pop() else {
                    return fail(items, context_tainted);
                };
                items.push(crate::core::keys::hash160(&top).to_vec());
            }
            // OP_HASH256 (double SHA-256)
            0xaa => {
                let Some(top) = items.pop() else {
                    return fail(items, context_tainted);
                };
                let first = crate::core::keys::sha256(&top);
                items.push(crate::core::keys::sha256(&first).to_vec());
            }
            // OP_HASHBLAKE2B (32-byte BLAKE2b-256 matching TRU-Core computeBlake2b)
            0xf5 => {
                let Some(top) = items.pop() else {
                    return fail(items, context_tainted);
                };
                items.push(blake2b_256(&top).to_vec());
            }
            // OP_SHA3 (NIST FIPS-202 SHA3-256 matching TRU-Core EVP_sha3_256)
            0xf6 => {
                use sha3::Digest;
                let Some(top) = items.pop() else {
                    return fail(items, context_tainted);
                };
                items.push(sha3::Sha3_256::digest(&top).to_vec());
            }
            // Context-dependent TRU-Core opcodes: model exact TRU-Core stack arity and mark
            // `context_tainted = true` so subsequent OP_IF branches cannot falsely classify a
            // claim script as a proven refund branch.
            0xb1 => {
                // OP_CHECKLOCKTIMEVERIFY leaves top item on stack
                if items.is_empty() {
                    return fail(items, context_tainted);
                }
            }
            0xac | 0xad => {
                // OP_CHECKSIG / OP_CHECKSIGVERIFY: pops pubkey + sig
                if items.len() < 2 {
                    return fail(items, context_tainted);
                }
                items.pop();
                items.pop();
                context_tainted = true;
                if op == 0xac {
                    items.push(vec![ctx_bool_byte]);
                }
            }
            0xae | 0xaf => {
                // OP_CHECKMULTISIG / OP_CHECKMULTISIGVERIFY:
                // Stack layout (top -> bottom): <n> <pub_1..pub_n> <m> <sig_1..sig_m> <dummy>
                let Some(n_bytes) = items.pop() else {
                    return fail(items, context_tainted);
                };
                let Some(n) = decode_tru_u64_le(&n_bytes).and_then(|v| usize::try_from(v).ok()) else {
                    return fail(items, context_tainted);
                };
                if n > MAX_STACK_ITEMS || items.len() < n + 1 {
                    return fail(items, context_tainted);
                }
                for _ in 0..n {
                    items.pop();
                }
                let Some(m_bytes) = items.pop() else {
                    return fail(items, context_tainted);
                };
                let Some(m) = decode_tru_u64_le(&m_bytes).and_then(|v| usize::try_from(v).ok()) else {
                    return fail(items, context_tainted);
                };
                if m > MAX_STACK_ITEMS || items.len() < m {
                    return fail(items, context_tainted);
                }
                for _ in 0..m {
                    items.pop();
                }
                // Match TRU-Core script_interpreter.cpp:1823: pop legacy Bitcoin dummy element if present
                if !items.is_empty() {
                    items.pop();
                }
                context_tainted = true;
                if op == 0xae {
                    items.push(vec![ctx_bool_byte]);
                }
            }
            0xbb => {
                // OP_CHECKWOTSVERIFY (OP_UPGRADE_NOP1): pops 4 stack items (root, seed, version, signature)
                if items.len() < 4 {
                    return fail(items, context_tainted);
                }
                for _ in 0..4 {
                    items.pop();
                }
                context_tainted = true;
            }
            0xbc => {
                // OP_MARKETVERIFY (OP_UPGRADE_NOP2): requires and pops 4 stack items
                if items.len() != 4 {
                    return fail(items, context_tainted);
                }
                for _ in 0..4 {
                    items.pop();
                }
                context_tainted = true;
            }
            0xf0 => {
                // OP_BLOCKTIME: pushes 4-byte LE timestamp
                context_tainted = true;
                items.push(if ctx_bool_placeholder {
                    1u32.to_le_bytes().to_vec()
                } else {
                    vec![0u8; 4]
                });
            }
            0xf2 => {
                // OP_DATAFEED: pops 1 key, pushes 8-byte LE uint64 oracle value
                if items.pop().is_none() {
                    return fail(items, context_tainted);
                }
                context_tainted = true;
                items.push(if ctx_bool_placeholder {
                    1u64.to_le_bytes().to_vec()
                } else {
                    vec![0u8; 8]
                });
            }
            0xf3 => {
                // OP_DELEGATECHECK: pops 1 sig, pushes 1-byte bool
                if items.pop().is_none() {
                    return fail(items, context_tainted);
                }
                context_tainted = true;
                items.push(vec![ctx_bool_byte]);
            }
            0xf4 => {
                // OP_CHAINSTATECHECK: pops 1 key, pushes 8-byte LE uint64 chain state value
                if items.pop().is_none() {
                    return fail(items, context_tainted);
                }
                context_tainted = true;
                items.push(if ctx_bool_placeholder {
                    1u64.to_le_bytes().to_vec()
                } else {
                    vec![0u8; 8]
                });
            }
            0xf8 => {
                // OP_LOAD: pops 1 key, pushes stored bytes
                if items.pop().is_none() {
                    return fail(items, context_tainted);
                }
                context_tainted = true;
                items.push(if ctx_bool_placeholder { vec![1] } else { Vec::new() });
            }
            0xf7 => {
                // OP_STORE: pops 2 (key, val)
                if items.len() < 2 {
                    return fail(items, context_tainted);
                }
                items.pop();
                items.pop();
                context_tainted = true;
            }
            0xf9 | 0xfa => {
                // OP_CALLER / OP_CONTRACT_ADDR: pushes ASCII address/outpoint string
                context_tainted = true;
                items.push(if ctx_bool_placeholder {
                    vec![b'T'; 34]
                } else {
                    Vec::new()
                });
            }
            0xfb | 0xfe => {
                // OP_GAS / OP_OUTPUTAMOUNT: pushes 8-byte LE uint64
                context_tainted = true;
                items.push(if ctx_bool_placeholder {
                    1u64.to_le_bytes().to_vec()
                } else {
                    vec![0u8; 8]
                });
            }
            _ => return fail(items, context_tainted),
        }
        if items.len() > MAX_STACK_ITEMS {
            return fail(items, context_tainted);
        }
    }
    if !exec_stack.is_empty() {
        return fail(items, context_tainted);
    }
    ScriptEvalOutcome {
        stack: items,
        completed: true,
        context_tainted,
    }
}

/// Parses/evaluates `scriptSig` into the resulting TRU-Core stack items.
/// Supports push opcodes, control flow (`OP_IF`/`OP_NOTIF`/`OP_ELSE`/`OP_ENDIF`, `OP_VERIFY`,
/// `OP_RETURN`, `OP_HALT`), consensus NOPs (`OP_NOP`, `OP_UPGRADE_NOP3..8`), stack/splice,
/// equality/unsigned arithmetic, and hash opcodes permitted by TRU-Core `VerifyScripts`.
pub fn parse_scriptsig_stack_items(script_bytes: &[u8]) -> Option<Vec<Vec<u8>>> {
    let outcome = eval_scriptsig_stack_inner(script_bytes, true);
    outcome.completed.then_some(outcome.stack)
}

/// Evaluates whether a script stack item represents a truthy boolean value in TRU-Core Script.
/// Matches `TRU-Core` `EvaluateScript` (`OP_IF` / `VerifyScripts`): `!item.empty() && item[0] != 0`.
pub fn is_script_stack_item_truthy(item: &[u8]) -> bool {
    !item.is_empty() && item[0] != 0
}

/// Robustly extracts HTLC preimage secret from script_sig hex string.
/// Evaluates TRU-Core stack/push/control/splice/arithmetic/hash opcodes, checks TRU-Core `OP_IF`
/// truthiness on the branch selector, and matches the candidate 32-byte secret against `expected_hash160_hex`.
pub fn extract_htlc_secret_from_scriptsig(
    script_sig_hex: &str,
    expected_hash160_hex: &str,
) -> Option<String> {
    let clean_exp = expected_hash160_hex.trim().to_lowercase();
    if clean_exp.is_empty() {
        return None;
    }
    let sig_bytes = hex::decode(script_sig_hex.trim()).ok()?;

    let find_in_stack = |stack: &[Vec<u8>]| -> Option<String> {
        for item in stack.iter().rev() {
            if item.len() == 32 {
                let computed = crate::core::keys::hash160(item);
                if hex::encode(computed).to_lowercase() == clean_exp {
                    return Some(hex::encode(item));
                }
            }
        }
        None
    };

    // 1. Structured TRU-Core scriptSig stack evaluation
    let primary = eval_scriptsig_stack_inner(&sig_bytes, true);
    if primary.completed && !primary.context_tainted {
        if let Some((branch, prior_items)) = primary.stack.split_last() {
            if !is_script_stack_item_truthy(branch) {
                // Deterministically proven pure refund branch (no context-dependent opcodes)
                return None;
            }
            if let Some(sec) = find_in_stack(prior_items) {
                return Some(sec);
            }
        }
        return None;
    }

    // Check stack from primary evaluation (even if top looks falsy, because tainted context opcodes
    // may have inverted OP_IF/OP_ELSE branches compared to live chain execution).
    if let Some(sec) = find_in_stack(&primary.stack) {
        return Some(sec);
    }

    // If a context-dependent opcode executed, also explore the alternate placeholder truthiness
    // so both `OP_CHECKSIG OP_IF <claim> OP_ELSE OP_0` and `OP_CHECKSIG OP_NOTIF <claim> OP_ELSE OP_0`
    // assemble the 32-byte secret on the stack.
    if primary.context_tainted {
        let alt = eval_scriptsig_stack_inner(&sig_bytes, false);
        if let Some(sec) = find_in_stack(&alt.stack) {
            return Some(sec);
        }
    }

    // 2. Fallback raw byte scan for exotic/context-dependent opcodes:
    // cryptographic preimage resistance guarantees any 32-byte match reveals the real secret
    // (deterministic OP_0 refund scripts already exited cleanly in branch 1 above).
    if sig_bytes.len() >= 32 {
        for w in sig_bytes.windows(32) {
            let computed = crate::core::keys::hash160(w);
            if hex::encode(computed).to_lowercase() == clean_exp {
                return Some(hex::encode(w));
            }
        }
    }

    None
}

/// Evaluates `script_sig_hex` once and returns all candidate `(hash160_hex_lower, secret_hex_lower)` pairs
/// from 32-byte stack items so callers can match against a set of known swaps in `O(1)` without
/// O(N_swaps * script_len) sliding-window CPU amplification.
pub fn extract_htlc_secret_candidates_from_scriptsig(
    script_sig_hex: &str,
) -> Vec<(String, String)> {
    let Ok(sig_bytes) = hex::decode(script_sig_hex.trim()) else {
        return Vec::new();
    };
    let mut out: Vec<(String, String)> = Vec::new();
    let mut push_candidates = |items: &[Vec<u8>]| {
        for item in items.iter().rev() {
            if item.len() == 32 && !item.iter().all(|&b| b == 0) {
                let h = hex::encode(crate::core::keys::hash160(item));
                let s = hex::encode(item);
                if !out.iter().any(|(eh, _)| eh == &h) {
                    out.push((h, s));
                }
            }
        }
    };

    let primary = eval_scriptsig_stack_inner(&sig_bytes, true);
    if primary.completed && !primary.context_tainted {
        if let Some((branch, prior_items)) = primary.stack.split_last() {
            if !is_script_stack_item_truthy(branch) {
                return out;
            }
            push_candidates(prior_items);
        }
        return out;
    }

    push_candidates(&primary.stack);
    if primary.context_tainted {
        let alt = eval_scriptsig_stack_inner(&sig_bytes, false);
        push_candidates(&alt.stack);
    }
    out
}

#[cfg(test)]
mod tests;
