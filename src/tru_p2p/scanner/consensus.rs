use super::header::parse_tru_block_header;
use crate::tru_p2p::wire::BlockProto;

pub const TRU_POW_LIMIT_BITS: u32 = 0x1e00ffff;
pub const DIFFICULTY_RETARGET_INTERVAL: u32 = 60;
pub const DIFFICULTY_TARGET_TIMESPAN: u64 = 3600;
pub const DIFFICULTY_MIN_TIMESPAN: u64 = 1800;
pub const DIFFICULTY_MAX_TIMESPAN: u64 = 7200;
pub const COINBASE_MATURITY: u32 = 100;

/// Little-endian 256-bit unsigned integer (`[limb0, limb1, limb2, limb3]`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct U256(pub [u64; 4]);

impl Ord for U256 {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        for i in (0..4).rev() {
            match self.0[i].cmp(&other.0[i]) {
                std::cmp::Ordering::Equal => continue,
                ord => return ord,
            }
        }
        std::cmp::Ordering::Equal
    }
}

impl PartialOrd for U256 {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl U256 {
    pub const ZERO: Self = Self([0; 4]);
    pub const ONE: Self = Self([1, 0, 0, 0]);
    pub const MAX: Self = Self([u64::MAX; 4]);

    pub fn from_le_bytes(le: &[u8; 32]) -> Self {
        let mut limbs = [0u64; 4];
        for (i, limb) in limbs.iter_mut().enumerate() {
            let base = i * 8;
            *limb = u64::from_le_bytes([
                le[base],
                le[base + 1],
                le[base + 2],
                le[base + 3],
                le[base + 4],
                le[base + 5],
                le[base + 6],
                le[base + 7],
            ]);
        }
        Self(limbs)
    }

    pub fn to_le_bytes(self) -> [u8; 32] {
        let mut le = [0u8; 32];
        for i in 0..4 {
            le[i * 8..(i + 1) * 8].copy_from_slice(&self.0[i].to_le_bytes());
        }
        le
    }

    pub fn bit_not(self) -> Self {
        Self([!self.0[0], !self.0[1], !self.0[2], !self.0[3]])
    }

    pub fn checked_add(self, rhs: Self) -> Option<Self> {
        let mut out = [0u64; 4];
        let mut carry = 0u128;
        for (o, (&a, &b)) in out.iter_mut().zip(self.0.iter().zip(rhs.0.iter())) {
            let sum = a as u128 + b as u128 + carry;
            *o = sum as u64;
            carry = sum >> 64;
        }
        if carry != 0 { None } else { Some(Self(out)) }
    }

    pub fn saturating_add(self, rhs: Self) -> Self {
        self.checked_add(rhs).unwrap_or(Self::MAX)
    }

    #[allow(clippy::should_implement_trait)]
    pub fn sub(self, rhs: Self) -> Self {
        let mut out = [0u64; 4];
        let mut borrow = 0u128;
        for (o, (&lhs_limb, &rhs_limb)) in out.iter_mut().zip(self.0.iter().zip(rhs.0.iter())) {
            let a = lhs_limb as u128;
            let b = rhs_limb as u128 + borrow;
            if a >= b {
                *o = (a - b) as u64;
                borrow = 0;
            } else {
                *o = ((1u128 << 64) + a - b) as u64;
                borrow = 1;
            }
        }
        Self(out)
    }

    pub fn mul_u64(self, rhs: u64) -> Self {
        let mut out = [0u64; 4];
        let mut carry = 0u128;
        for (o, &limb) in out.iter_mut().zip(self.0.iter()) {
            let prod = limb as u128 * rhs as u128 + carry;
            *o = prod as u64;
            carry = prod >> 64;
        }
        Self(out)
    }

    pub fn div_u64(self, d: u64) -> Self {
        let mut out = [0u64; 4];
        let mut rem = 0u128;
        for i in (0..4).rev() {
            let cur = (rem << 64) | self.0[i] as u128;
            out[i] = (cur / d as u128) as u64;
            rem = cur % d as u128;
        }
        Self(out)
    }

    fn shl1(self) -> Self {
        Self([
            self.0[0] << 1,
            (self.0[1] << 1) | (self.0[0] >> 63),
            (self.0[2] << 1) | (self.0[1] >> 63),
            (self.0[3] << 1) | (self.0[2] >> 63),
        ])
    }

    #[allow(clippy::should_implement_trait)]
    pub fn div(self, divisor: Self) -> Self {
        if divisor == Self::ZERO || self < divisor {
            return Self::ZERO;
        }
        let mut q = Self::ZERO;
        let mut rem = Self::ZERO;
        for bit in (0..256).rev() {
            rem = rem.shl1();
            if ((self.0[bit / 64] >> (bit % 64)) & 1) != 0 {
                rem.0[0] |= 1;
            }
            if rem >= divisor {
                rem = rem.sub(divisor);
                q.0[bit / 64] |= 1u64 << (bit % 64);
            }
        }
        q
    }
}

pub fn target256_to_compact(target: U256) -> u32 {
    let le = target.to_le_bytes();
    let Some(msb) = (0..32).rev().find(|&i| le[i] != 0) else {
        return 0;
    };
    let mut size = (msb + 1) as u32;
    let mut compact = if size <= 3 {
        let mut v = 0u32;
        for (i, &byte) in le.iter().enumerate().take(msb + 1) {
            v |= (byte as u32) << (8 * i);
        }
        v << (8 * (3 - size))
    } else {
        ((le[msb] as u32) << 16) | ((le[msb - 1] as u32) << 8) | (le[msb - 2] as u32)
    };
    if (compact & 0x0080_0000) != 0 {
        compact >>= 8;
        size += 1;
    }
    (size << 24) | (compact & 0x007f_ffff)
}

pub fn pow_limit_target() -> U256 {
    let mut le = [0u8; 32];
    le[27] = 0xff;
    le[28] = 0xff;
    U256::from_le_bytes(&le)
}

/// Decodes compact nBits strictly matching TRU-Core `compactToTarget256Strict`.
pub fn compact_to_target256_strict(bits: u32) -> Option<U256> {
    let size = bits >> 24;
    let word = bits & 0x007f_ffff;
    if (bits & 0x0080_0000) != 0
        || word == 0
        || size == 0
        || size > 34
        || (word > 0xff && size > 33)
        || (word > 0xffff && size > 32)
    {
        return None;
    }
    let mut le = [0u8; 32];
    if size <= 3 {
        let v = word >> (8 * (3 - size));
        le[0] = (v & 0xff) as u8;
        le[1] = ((v >> 8) & 0xff) as u8;
        le[2] = ((v >> 16) & 0xff) as u8;
    } else {
        let shift_bytes = (size - 3) as usize;
        for j in 0..3usize {
            let b = ((word >> (8 * j)) & 0xff) as u8;
            if b != 0 && shift_bytes + j >= 32 {
                return None;
            }
            if shift_bytes + j < 32 {
                le[shift_bytes + j] = b;
            }
        }
    }
    let target = U256::from_le_bytes(&le);
    if target == U256::ZERO || target > pow_limit_target() || target256_to_compact(target) != bits {
        return None;
    }
    Some(target)
}

/// Computes TRU-Core block work `((~target) / (target + 1)) + 1`.
pub fn compute_block_work_256(bits: u32) -> Option<U256> {
    let target = compact_to_target256_strict(bits)?;
    let denom = target.checked_add(U256::ONE)?;
    Some(target.bit_not().div(denom).saturating_add(U256::ONE))
}

/// Computes cumulative 256-bit proof-of-work across a verified slice of blocks.
pub fn compute_chain_work_256(blocks: &[BlockProto]) -> Option<U256> {
    let mut total = U256::ZERO;
    for blk in blocks {
        let hdr = parse_tru_block_header(&blk.header)?;
        let w = compute_block_work_256(hdr.bits)?;
        total = total.checked_add(w)?;
    }
    Some(total)
}

/// TRU-Core exact 60-block retarget expected nBits calculation.
pub fn expected_next_bits_tru_core(
    candidate_height: u32,
    parent_bits: u32,
    parent_time: u32,
    interval_start_time: Option<u32>,
) -> Option<u32> {
    if candidate_height <= 1 {
        return Some(TRU_POW_LIMIT_BITS);
    }
    let parent_height = candidate_height - 1;
    if !candidate_height.is_multiple_of(DIFFICULTY_RETARGET_INTERVAL)
        || parent_height < DIFFICULTY_RETARGET_INTERVAL
    {
        return Some(parent_bits);
    }
    let first_time = interval_start_time?;
    let parent_target = compact_to_target256_strict(parent_bits)?;
    let actual_timespan = (parent_time as u64)
        .saturating_sub(first_time as u64)
        .clamp(DIFFICULTY_MIN_TIMESPAN, DIFFICULTY_MAX_TIMESPAN);
    let mut next_target = parent_target
        .mul_u64(actual_timespan)
        .div_u64(DIFFICULTY_TARGET_TIMESPAN);
    let limit = pow_limit_target();
    if next_target > limit {
        next_target = limit;
    }
    if next_target == U256::ZERO {
        next_target = U256::ONE;
    }
    Some(target256_to_compact(next_target))
}

pub fn validate_expected_bits<F>(h: u32, bits: u32, header_at: F) -> Result<(), String>
where
    F: Fn(u32) -> Option<(u32, u32)>,
{
    if h <= 1 {
        return (bits == TRU_POW_LIMIT_BITS).then_some(()).ok_or_else(|| {
            format!("Invalid genesis nBits {bits:#010x} (expected {TRU_POW_LIMIT_BITS:#010x})")
        });
    }
    let (parent_time, parent_bits) = header_at(h - 1)
        .ok_or_else(|| format!("Missing parent header #{} for nBits check at #{h}", h - 1))?;
    let start_time = if h.is_multiple_of(DIFFICULTY_RETARGET_INTERVAL) && h > DIFFICULTY_RETARGET_INTERVAL {
        let interval_start = h - DIFFICULTY_RETARGET_INTERVAL;
        Some(
            header_at(interval_start)
                .ok_or_else(|| format!("Missing retarget start header #{interval_start} for nBits check at #{h}"))?
                .0,
        )
    } else {
        None
    };
    let expected = expected_next_bits_tru_core(h, parent_bits, parent_time, start_time)
        .ok_or_else(|| format!("Invalid parent nBits {parent_bits:#010x} at #{}", h - 1))?;
    (bits == expected).then_some(()).ok_or_else(|| {
        format!("Invalid nBits at #{h}: got {bits:#010x}, expected {expected:#010x}")
    })
}
