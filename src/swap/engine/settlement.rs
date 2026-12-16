use std::sync::Arc;
use tokio::sync::Mutex;

use crate::chains::evm::{BaseSwapOrder, EvmSigner};
use crate::chains::solana::{SolanaSwapOrder, SolanaWatcher};
use crate::swap::context::SwapContext;
use crate::swap::matching::OrderMatcher;
use crate::swap::orderbook::Orderbook;
use crate::swap::pipelines::{BasePipeline, SolanaPipeline};
use crate::swap::tru::{TruClaim, TruLock, TruRefund, TruValidator};
use crate::tru_p2p::scanner::{BlockScanner, DiscoveredTruSwap};
use crate::tui::TuiManager;
use crate::wallet::keystore::EncryptedVault;
use crate::wallet::vault::TruLiteClient;
use super::types::SwapEngine;

impl SwapEngine {
    pub fn new(
        vault: Arc<Mutex<EncryptedVault>>,
        tru_client: Arc<TruLiteClient>,
        orderbook: Arc<Orderbook>,
        tui: Arc<TuiManager>,
    ) -> Self {
        let ctx = SwapContext::new(vault.clone(), tru_client.clone(), orderbook.clone(), tui.clone());
        let base_pipeline = Arc::new(BasePipeline::new(ctx.clone()));
        let solana_pipeline = Arc::new(SolanaPipeline::new(ctx.clone()));

        Self {
            vault: ctx.vault.clone(),
            tru_client: ctx.tru_client.clone(),
            orderbook: ctx.orderbook.clone(),
            block_scanner: ctx.block_scanner.clone(),
            evm_signer: ctx.evm_signer.clone(),
            solana_watcher: ctx.solana_watcher.clone(),
            tui: ctx.tui.clone(),
            processed_preimages: ctx.processed_preimages.clone(),
            active_buyer_guards: ctx.active_buyer_guards.clone(),
            active_sweep_guards: ctx.active_sweep_guards.clone(),
            active_maker_base_guards: ctx.active_maker_base_guards.clone(),
            active_maker_solana_guards: ctx.active_maker_solana_guards.clone(),
            active_claim_guards: ctx.active_claim_guards.clone(),
            tru_lock_mutex: ctx.tru_lock_mutex.clone(),
            ctx,
            base_pipeline,
            solana_pipeline,
        }
    }

    pub async fn set_block_scanner(&self, scanner: Arc<BlockScanner>) {
        let mut lock = self.ctx.block_scanner.write().await;
        *lock = Some(scanner);
    }

    pub async fn set_evm_signer(&self, signer: Arc<EvmSigner>) {
        self.ctx.set_evm_signer(signer).await;
    }

    pub async fn invalidate_evm_signer_cache(&self) {
        self.ctx.invalidate_evm_signer_cache().await;
    }

    pub async fn get_evm_signer_for_account(&self, account_index: u32) -> Result<Arc<EvmSigner>, String> {
        self.ctx.get_evm_signer_for_account(account_index).await
    }

    pub async fn set_solana_watcher(&self, watcher: Arc<SolanaWatcher>) {
        let mut lock = self.ctx.solana_watcher.write().await;
        *lock = Some(watcher);
    }

    pub async fn set_relay_domain(&self, domain: String) {
        self.ctx.set_relay_domain(domain).await;
    }

    pub async fn handle_base_preimage_revealed(&self, swap_id_hex: &str, preimage: &[u8]) {
        self.base_pipeline.on_preimage_revealed(swap_id_hex, preimage).await;
    }

    pub async fn handle_base_swap_detected(&self, order: &BaseSwapOrder) {
        self.base_pipeline.on_swap_detected(order).await;
    }

    pub async fn handle_solana_swap_detected(&self, order: &SolanaSwapOrder) {
        self.solana_pipeline.on_swap_detected(order).await;
    }

    pub async fn wait_tru_safe_and_claim_base(&self, hash160: [u8; 20], base_swap_id: String, secret: [u8; 32]) {
        crate::swap::pipelines::base::BaseSeller::claim_usdc_on_base(&self.ctx, hash160, base_swap_id, secret).await;
    }

    pub async fn wait_tru_safe_and_claim_solana(&self, hash160: [u8; 20], swap_id: [u8; 32], secret: [u8; 32]) {
        crate::swap::pipelines::solana::SolanaSeller::claim_usdc_on_solana(&self.ctx, hash160, swap_id, secret).await;
    }

    pub async fn wait_tru_safe_and_lock_base(&self, beneficiary: String, amount_usdc: f64, hash160: [u8; 20], timelock: u32) {
        crate::swap::pipelines::base::BaseBuyer::wait_tru_safe_and_lock(&self.ctx, beneficiary, amount_usdc, hash160, timelock).await;
    }

    pub async fn wait_tru_safe_and_lock_solana(&self, beneficiary: String, amount_usdc: f64, hash160: [u8; 20], timelock: u32) {
        crate::swap::pipelines::solana::SolanaBuyer::wait_tru_safe_and_lock(&self.ctx, beneficiary, amount_usdc, hash160, timelock).await;
    }

    pub async fn lock_base_as_maker_buyer(&self, beneficiary: String, amount_usdc: f64, hash160: [u8; 20], timelock: u32, secret: [u8; 32]) {
        crate::swap::pipelines::base::BaseBuyer::lock_maker_buyer(&self.ctx, beneficiary, amount_usdc, hash160, timelock, secret).await;
    }

    pub async fn lock_solana_as_maker_buyer(&self, beneficiary: String, amount_usdc: f64, hash160: [u8; 20], timelock: u32, secret: [u8; 32]) {
        crate::swap::pipelines::solana::SolanaBuyer::lock_maker_buyer(&self.ctx, beneficiary, amount_usdc, hash160, timelock, secret).await;
    }

    pub async fn watch_seller_tru_and_sweep(&self, hash160: [u8; 20], secret: [u8; 32]) {
        TruClaim::watch_and_sweep(
            self.ctx.vault.clone(),
            self.ctx.block_scanner.clone(),
            self.ctx.tru_client.clone(),
            self.ctx.orderbook.clone(),
            self.ctx.tui.clone(),
            self.ctx.active_sweep_guards.clone(),
            hash160,
            secret,
        ).await;
    }

    pub async fn find_and_validate_seller_tru_lock(&self, hash160: [u8; 20], expected_atoms: u64, min_timelock: u32) -> Result<DiscoveredTruSwap, String> {
        TruValidator::validate_seller_lock(&self.ctx.vault, &self.ctx.block_scanner, hash160, expected_atoms, min_timelock).await
    }

    pub async fn try_auto_lock_tru(&self, amount_tru: f64, hash160: [u8; 20], timelock: u32) -> Option<String> {
        TruLock::lock_htlc(
            &self.ctx.vault,
            &self.ctx.block_scanner,
            &self.ctx.tru_client,
            &self.ctx.orderbook,
            &self.ctx.tui,
            &self.ctx.tru_lock_mutex,
            amount_tru,
            hash160,
            timelock,
        ).await
    }

    pub async fn sweep_tru_claim_with_secret(&self, hash160_hex: &str, preimage: &[u8]) -> Result<String, String> {
        TruClaim::sweep_claim(
            &self.ctx.vault,
            &self.ctx.block_scanner,
            &self.ctx.tru_client,
            &self.ctx.orderbook,
            &self.ctx.tui,
            hash160_hex,
            preimage,
        ).await
    }

    pub async fn try_refund_tru(&self, hash160: [u8; 20], timelock: u32) -> Result<String, String> {
        self.try_refund_tru_with_min_atoms(hash160, timelock, None).await
    }

    pub async fn try_refund_tru_with_min_atoms(
        &self,
        hash160: [u8; 20],
        timelock: u32,
        min_atoms: Option<u64>,
    ) -> Result<String, String> {
        let hash_hex = hex::encode(hash160).to_lowercase();
        {
            let mut guards = self.active_sweep_guards.lock().await;
            if !guards.insert(hash_hex.clone()) {
                return Err("TRU sweep/refund already in progress for this swap".to_string());
            }
        }
        let res = TruRefund::refund_htlc_with_min_atoms(
            &self.ctx.vault,
            &self.ctx.block_scanner,
            &self.ctx.tru_client,
            &self.ctx.tui,
            hash160,
            timelock,
            min_atoms,
        )
        .await;
        self.active_sweep_guards.lock().await.remove(&hash_hex);
        res
    }

    pub async fn try_refund_base(&self, swap_id_hex: &str) -> Result<String, String> {
        self.base_pipeline.refund(swap_id_hex).await
    }

    pub async fn try_refund_solana(&self, swap_id: [u8; 32]) -> Result<String, String> {
        self.solana_pipeline.refund(swap_id).await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn on_order_matched_status(
        &self,
        order_id_or_hash: &str,
        taker_tru_address: &str,
        taker_tru_pubkey: Option<&str>,
        taker_base: &str,
        taker_solana: Option<&str>,
        signature_base: Option<&str>,
        signature_solana: Option<&str>,
        signature_tru: Option<&str>,
    ) -> crate::swap::matching::RelayMatchStatus {
        let (status, params_opt) = OrderMatcher::process_order_matched_with_status(
            &self.ctx,
            order_id_or_hash,
            taker_tru_address,
            taker_tru_pubkey,
            taker_base,
            taker_solana,
            signature_base,
            signature_solana,
            signature_tru,
        )
        .await;
        if let Some(params) = params_opt {
            if params.is_solana {
                self.solana_pipeline
                    .on_order_matched(
                        params.hash160,
                        params.direction,
                        params.secret,
                        params.timelock,
                        params.amount_tru,
                        params.amount_usdc,
                        params.target_beneficiary.clone(),
                    )
                    .await;
            } else {
                self.base_pipeline
                    .on_order_matched(
                        params.hash160,
                        params.direction,
                        params.secret,
                        params.timelock,
                        params.amount_tru,
                        params.amount_usdc,
                        params.target_beneficiary.clone(),
                    )
                    .await;
            }
        }
        status
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn on_order_matched(
        &self,
        order_id_or_hash: &str,
        taker_tru_address: &str,
        taker_tru_pubkey: Option<&str>,
        taker_base: &str,
        taker_solana: Option<&str>,
        signature_base: Option<&str>,
        signature_solana: Option<&str>,
        signature_tru: Option<&str>,
    ) -> bool {
        matches!(
            self.on_order_matched_status(
                order_id_or_hash,
                taker_tru_address,
                taker_tru_pubkey,
                taker_base,
                taker_solana,
                signature_base,
                signature_solana,
                signature_tru,
            )
            .await,
            crate::swap::matching::RelayMatchStatus::MakerStarted
        )
    }
}

