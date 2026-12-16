pub mod evm;
pub mod messages;
pub mod solana;
pub mod tru;

#[cfg(test)]
mod tests;

pub use evm::{keccak256, pubkey_to_eth_address, recover_personal_sign_address, sign_personal_message};
pub use messages::{
    canonical_backup_fetch_message, canonical_backup_upsert_message, canonical_cancel_message,
    canonical_heartbeat_message, canonical_order_message, canonical_take_message,
    canonical_take_message_solana, config_relay_domain, default_relay_domain,
    format_relay_domain, normalize_to_tru_address,
};
pub use solana::{sign_solana_message, verify_solana_signature};
pub use tru::{recover_tru_address, sign_tru_message};

