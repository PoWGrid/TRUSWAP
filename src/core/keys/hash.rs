use rand::RngCore;
use ripemd::Ripemd160;
use sha2::{Digest, Sha256};

/// Canonical HASH160([0u8; 32]) = RIPEMD160(SHA256([0u8; 32])).
/// Disallowed alongside all-zero hash160 because `[0u8; 32]` serves as the unrevealed secret sentinel.
pub const HASH160_ZERO_SECRET: [u8; 20] = [
    0xb8, 0xbc, 0xb0, 0x7f, 0x63, 0x44, 0xb4, 0x2a, 0xb0, 0x42, 0x50, 0xc8, 0x6a, 0x6e, 0x8b, 0x75,
    0xd3, 0xfd, 0xbb, 0xc6,
];
pub const HASH160_ZERO_SECRET_HEX: &str = "b8bcb07f6344b42ab04250c86a6e8b75d3fdbbc6";

/// Returns true when `h` is neither all-zero nor `HASH160([0u8; 32])`.
pub fn is_valid_swap_hash160(h: &[u8; 20]) -> bool {
    *h != [0u8; 20] && *h != HASH160_ZERO_SECRET
}

/// Generates a cryptographically secure 32-byte non-zero secret preimage.
pub fn generate_secret() -> [u8; 32] {
    let mut secret = [0u8; 32];
    loop {
        rand::thread_rng().fill_bytes(&mut secret);
        if secret != [0u8; 32] {
            return secret;
        }
    }
}

/// Computes SHA256 of raw bytes.
pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hasher.finalize().into()
}

/// Computes RIPEMD160 of raw bytes.
pub fn ripemd160(data: &[u8]) -> [u8; 20] {
    let mut hasher = Ripemd160::new();
    hasher.update(data);
    hasher.finalize().into()
}

/// Computes canonical HASH160: RIPEMD160(SHA256(data)).
/// Matches TRU OP_HASH160 and BaseHTLC.sol ripemd160(abi.encodePacked(sha256(secret))).
pub fn hash160(data: &[u8]) -> [u8; 20] {
    let sha = sha256(data);
    ripemd160(&sha)
}

