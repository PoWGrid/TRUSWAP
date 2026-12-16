pub mod records;
pub mod serialize;
pub mod wallet_parser;

pub use records::{deserialize_counterparty_pubkeys_chunk, deserialize_records, deserialize_records_chunk};
pub use serialize::serialize_payload;
pub use wallet_parser::parse_v9_wallet;

use crate::wallet::keystore::types::{SwapRecord, VaultWalletData, PAYLOAD_VERSION_V9};

pub type DecryptedVaultPayload = (
    Option<VaultWalletData>,
    Vec<SwapRecord>,
    std::collections::HashMap<[u8; 20], String>,
);

pub fn deserialize_payload(buf: &[u8]) -> Result<DecryptedVaultPayload, String> {
    if buf.is_empty() {
        return Ok((None, Vec::new(), std::collections::HashMap::new()));
    }
    let mut offset = 0;
    let version = buf[offset];
    offset += 1;

    if version != PAYLOAD_VERSION_V9 {
        return Err(format!("Unsupported vault payload version: {}", version));
    }

    let wallet = parse_v9_wallet(buf, &mut offset)?;
    let records = deserialize_records_chunk(buf, &mut offset)?;
    let counterparty_pubkeys = deserialize_counterparty_pubkeys_chunk(buf, &mut offset)?;
    if offset != buf.len() {
        return Err(format!(
            "Corrupt vault payload: {} trailing unparsed byte(s)",
            buf.len().saturating_sub(offset)
        ));
    }
    Ok((wallet, records, counterparty_pubkeys))
}

