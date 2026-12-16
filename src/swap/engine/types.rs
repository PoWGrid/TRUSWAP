use std::collections::HashSet;
use std::sync::Arc;
use tokio::sync::{Mutex, RwLock};

use crate::chains::evm::EvmSigner;
use crate::chains::solana::SolanaWatcher;
use crate::swap::context::SwapContext;
use crate::swap::orderbook::Orderbook;
use crate::swap::pipelines::{BasePipeline, SolanaPipeline};
use crate::tru_p2p::scanner::BlockScanner;
use crate::tui::TuiManager;
use crate::wallet::keystore::EncryptedVault;
use crate::wallet::vault::TruLiteClient;

#[derive(Clone)]
pub struct SwapEngine {
    pub ctx: SwapContext,
    pub base_pipeline: Arc<BasePipeline>,
    pub solana_pipeline: Arc<SolanaPipeline>,

    // Public field aliases to maintain backwards compatibility with existing callers
    pub vault: Arc<Mutex<EncryptedVault>>,
    pub tru_client: Arc<TruLiteClient>,
    pub orderbook: Arc<Orderbook>,
    pub block_scanner: Arc<RwLock<Option<Arc<BlockScanner>>>>,
    pub evm_signer: Arc<RwLock<Option<Arc<EvmSigner>>>>,
    pub solana_watcher: Arc<RwLock<Option<Arc<SolanaWatcher>>>>,
    pub tui: Arc<TuiManager>,
    pub processed_preimages: Arc<Mutex<HashSet<String>>>,
    pub active_buyer_guards: Arc<Mutex<HashSet<String>>>,
    pub active_sweep_guards: Arc<Mutex<HashSet<String>>>,
    pub active_maker_base_guards: Arc<Mutex<HashSet<String>>>,
    pub active_maker_solana_guards: Arc<Mutex<HashSet<String>>>,
    pub active_claim_guards: Arc<Mutex<HashSet<String>>>,
    pub tru_lock_mutex: Arc<Mutex<()>>,
}

