//! Cryptographic routines for TRUSWAP Solana HTLC: RIPEMD-160 and HASH160.

use crate::raw;

#[inline(always)]
pub(crate) fn hex_nibble(n: u8) -> u8 {
    let v = n & 0x0f;
    if v < 10 { b'0' + v } else { b'a' - 10 + v }
}

fn f_round(round: usize, x: u32, y: u32, z: u32) -> u32 {
    match round {
        0 => x ^ y ^ z,
        1 => (x & y) | (!x & z),
        2 => (x | !y) ^ z,
        3 => (x & z) | (y & !z),
        _ => x ^ (y | !z),
    }
}

const RL: [u8; 80] = [
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15,
    7, 4, 13, 1, 10, 6, 15, 3, 12, 0, 9, 5, 2, 14, 11, 8,
    3, 10, 14, 4, 9, 15, 8, 1, 2, 7, 0, 6, 13, 11, 5, 12,
    1, 9, 11, 10, 0, 8, 12, 4, 13, 3, 7, 15, 14, 5, 6, 2,
    4, 0, 5, 9, 7, 12, 2, 10, 14, 1, 3, 8, 11, 6, 15, 13,
];

const RR: [u8; 80] = [
    5, 14, 7, 0, 9, 2, 11, 4, 13, 6, 15, 8, 1, 10, 3, 12,
    6, 11, 3, 7, 0, 13, 5, 10, 14, 15, 8, 12, 4, 9, 1, 2,
    15, 5, 1, 3, 7, 14, 6, 9, 11, 8, 12, 2, 10, 0, 4, 13,
    8, 6, 4, 1, 3, 11, 15, 0, 5, 12, 2, 13, 9, 7, 10, 14,
    12, 15, 10, 4, 1, 5, 8, 7, 6, 2, 13, 14, 0, 3, 9, 11,
];

const SL: [u8; 80] = [
    11, 14, 15, 12, 5, 8, 7, 9, 11, 13, 14, 15, 6, 7, 9, 8,
    7, 6, 8, 13, 11, 9, 7, 15, 7, 12, 15, 9, 11, 7, 13, 12,
    11, 13, 6, 7, 14, 9, 13, 15, 14, 8, 13, 6, 5, 12, 7, 5,
    11, 12, 14, 15, 14, 15, 9, 8, 9, 14, 5, 6, 8, 6, 5, 12,
    9, 15, 5, 11, 6, 8, 13, 12, 5, 12, 13, 14, 11, 8, 5, 6,
];

const SR: [u8; 80] = [
    8, 9, 9, 11, 13, 15, 15, 5, 7, 7, 8, 11, 14, 14, 12, 6,
    9, 13, 15, 7, 12, 8, 9, 11, 7, 7, 12, 7, 6, 15, 13, 11,
    9, 7, 15, 11, 8, 6, 6, 14, 12, 13, 5, 14, 13, 13, 7, 5,
    15, 5, 8, 11, 14, 14, 6, 14, 6, 9, 12, 9, 12, 5, 15, 8,
    8, 5, 12, 9, 12, 5, 14, 6, 8, 13, 6, 5, 15, 13, 11, 11,
];

const KL: [u32; 5] = [0x00000000, 0x5A827999, 0x6ED9EBA1, 0x8F1BBCDC, 0xA953FD4E];
const KR: [u32; 5] = [0x50A28BE6, 0x5C4DD124, 0x6D703EF3, 0x7A6D76E9, 0x00000000];

#[inline(never)]
pub fn log_secret(secret: &[u8; 32]) {
    let mut msg = [0u8; 86];
    unsafe {
        let p = msg.as_mut_ptr();
        core::ptr::copy_nonoverlapping(b"TRUSWAP_CLAIM_SECRET: ".as_ptr(), p, 22);
        for i in 0..32 {
            let b = *secret.get_unchecked(i);
            *p.add(22 + i * 2) = hex_nibble(b >> 4);
            *p.add(22 + i * 2 + 1) = hex_nibble(b);
        }
        // Prefix and lowercase hex nibbles are strictly valid UTF-8 ASCII bytes.
        raw::log(core::str::from_utf8_unchecked(&msg));
    }
}

/// Compute Bitcoin/TRU canonical OP_HASH160: RIPEMD160(SHA256(secret))
pub fn compute_hash160(secret: &[u8; 32]) -> [u8; 20] {
    let sha_bytes = raw::sha256_syscall(secret);

    let mut x = [0u32; 16];
    unsafe {
        for i in 0..8 {
            *x.get_unchecked_mut(i) = u32::from_le(core::ptr::read_unaligned(
                sha_bytes.as_ptr().add(i * 4) as *const u32,
            ));
        }
    }
    x[8] = 0x00000080;
    x[14] = 256;

    let mut h = [0x67452301u32, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let (mut al, mut bl, mut cl, mut dl, mut el) = (h[0], h[1], h[2], h[3], h[4]);
    let (mut ar, mut br, mut cr, mut dr, mut er) = (h[0], h[1], h[2], h[3], h[4]);

    for j in 0..80 {
        let round = j >> 4;
        let (tl_idx, sl, kl, tr_idx, sr, kr) = unsafe {
            (
                *RL.get_unchecked(j) as usize,
                *SL.get_unchecked(j) as u32,
                *KL.get_unchecked(round),
                *RR.get_unchecked(j) as usize,
                *SR.get_unchecked(j) as u32,
                *KR.get_unchecked(round),
            )
        };
        let tl = al
            .wrapping_add(f_round(round, bl, cl, dl))
            .wrapping_add(unsafe { *x.get_unchecked(tl_idx) })
            .wrapping_add(kl);
        let tl = tl.rotate_left(sl).wrapping_add(el);
        al = el;
        el = dl;
        dl = cl.rotate_left(10);
        cl = bl;
        bl = tl;

        let tr = ar
            .wrapping_add(f_round(4 - round, br, cr, dr))
            .wrapping_add(unsafe { *x.get_unchecked(tr_idx) })
            .wrapping_add(kr);
        let tr = tr.rotate_left(sr).wrapping_add(er);
        ar = er;
        er = dr;
        dr = cr.rotate_left(10);
        cr = br;
        br = tr;
    }

    let t = h[1].wrapping_add(cl).wrapping_add(dr);
    h[1] = h[2].wrapping_add(dl).wrapping_add(er);
    h[2] = h[3].wrapping_add(el).wrapping_add(ar);
    h[3] = h[4].wrapping_add(al).wrapping_add(br);
    h[4] = h[0].wrapping_add(bl).wrapping_add(cr);
    h[0] = t;

    let mut out = [0u8; 20];
    unsafe {
        for i in 0..5 {
            core::ptr::write_unaligned(
                out.as_mut_ptr().add(i * 4) as *mut u32,
                h.get_unchecked(i).to_le(),
            );
        }
    }
    out
}
