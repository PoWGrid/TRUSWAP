use sha2::{Digest, Sha256};

/// Total fee buffer required for a TRU HTLC lock:
/// 250 atoms surplus in HTLC output (consumed as counterparty's claim tx fee)
/// + 250 atoms network miner fee for the lock transaction itself.
pub const HTLC_TOTAL_FEE_BUFFER_ATOMS: u64 = 500;
pub const HTLC_CLAIM_FEE_ATOMS: u64 = HTLC_TOTAL_FEE_BUFFER_ATOMS;

/// Returns true if script bytes follow canonical WOTS+ (PQ01) format:
/// <01> <seed32> <root32> CHECKWOTSVERIFY [<compressedECDSA33> CHECKSIGVERIFY] OP_1
pub fn is_canonical_wots_script(s: &[u8]) -> bool {
    if s.len() != 69 && s.len() != 104 {
        return false;
    }
    if s[0] != 0x51 || s[1] != 32 || s[34] != 32 || s[67] != 0xbb || s[s.len() - 1] != 0x51 {
        return false;
    }
    if s.len() == 104 && (s[68] != 33 || (s[69] != 2 && s[69] != 3) || s[102] != 0xad) {
        return false;
    }
    true
}

/// Derives a TRU address from a P2PKH scriptPubKey hex string or PQ01 quantum scriptPubKey
pub fn script_pubkey_to_tru_address(spk_hex: &str) -> Option<String> {
    let clean = spk_hex.trim().to_lowercase();
    if clean.starts_with("76a914") && clean.ends_with("88ac") && clean.len() == 50 {
        let pkh_hex = &clean[6..46];
        if let Ok(pkh_bytes) = hex::decode(pkh_hex) {
            if pkh_bytes.len() == 20 {
                let mut pkh = [0u8; 20];
                pkh.copy_from_slice(&pkh_bytes);
                return Some(crate::core::keys::pkh_to_tru_address(&pkh));
            }
        }
    } else if (clean.len() == 138 || clean.len() == 208) && clean.starts_with("5120") {
        let valid_suffix = if clean.len() == 138 {
            clean.ends_with("bb51")
        } else {
            clean.ends_with("ad51")
        };
        if valid_suffix {
            if let Ok(bytes) = hex::decode(&clean) {
                if is_canonical_wots_script(&bytes) {
                    let hash = Sha256::digest(&bytes);
                    let checksum = hex::encode(&hash[..8]);
                    return Some(format!("truq1:{}:{}", clean, checksum));
                }
            }
        }
    }
    None
}

