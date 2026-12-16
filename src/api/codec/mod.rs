//! Vault snapshot data structures shared across API and WebSocket handlers.

#[derive(Clone, Debug, Default)]
pub struct RawVaultStatus {
    pub address: String,
    pub confirmed_atoms: u64,
    pub unconfirmed_atoms: u64,
    pub mempool_count: u32,
    pub utxos: Vec<RawUtxo>,
}

#[derive(Clone, Debug, Default)]
pub struct RawUtxo {
    pub txid: [u8; 32],
    pub vout: u32,
    pub amount_atoms: u64,
    pub height: u64,
}

