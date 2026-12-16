use tokio::sync::broadcast;
use crate::chains::ChainId;
use super::htlc::{
    build_and_sign_claim_swap, build_and_sign_init_swap, build_and_sign_refund_swap,
    build_and_sign_withdraw_pending,
};
use super::pda::{find_associated_token_address, find_program_address};
use super::tx::{
    build_and_sign_sol_transfer, build_and_sign_spl_transfer,
    build_and_sign_spl_transfer_with_create_ata,
};
use super::watcher::SolanaWatcher;

#[test]
fn test_ata_derivation() {
    let wallet = "9LcYp5JB7vpUEPVhCnYjAQjznkCgYnTY42YyWAjBVaMQ";
    let mint = "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU";
    let expected_ata = "Ek3CKyUyrUd46MpiaPGiYoQogZrMWEVasJN9eFAWLVpS";
    let ata = find_associated_token_address(wallet, mint).expect("ATA derivation failed");
    assert_eq!(ata, expected_ata);
}

#[test]
fn test_solana_watcher_initialization() {
    let (tx, _rx) = broadcast::channel(100);
    let watcher = SolanaWatcher::new(
        ChainId::SolanaDevnet,
        "https://api.devnet.solana.com".to_string(),
        "3JF3sEqM796hk5WFqA6EtmEwJQ9quALszsfJyvXNQKy3".to_string(),
        "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU".to_string(),
        tx,
    );

    assert_eq!(watcher.chain_id(), ChainId::SolanaDevnet);
    assert_eq!(watcher.program_id(), "3JF3sEqM796hk5WFqA6EtmEwJQ9quALszsfJyvXNQKy3");
    assert_eq!(watcher.usdc_mint(), "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU");
    assert!(!watcher.is_running());
}

#[test]
fn test_secret_log_parsing_format() {
    let log = "Program log: TRUSWAP_CLAIM_SECRET: e103f63cc42ba6b2466bf03462a443b95a5c96f786d71e3d91f09e9b4e674b86";
    const PREFIX: &str = "TRUSWAP_CLAIM_SECRET: ";
    let pos = log.find(PREFIX).expect("prefix missing");
    let secret_hex = log[pos + PREFIX.len()..].trim();
    assert_eq!(secret_hex.len(), 64);
    let bytes = hex::decode(secret_hex).expect("invalid hex");
    assert_eq!(bytes.len(), 32);
}

#[test]
fn test_build_and_sign_sol_transfer() {
    let dummy_keypair = [7u8; 64];
    let dummy_recipient = "9LcYp5JB7vpUEPVhCnYjAQjznkCgYnTY42YyWAjBVaMQ";
    let dummy_blockhash = "9tTTSqZM29Vsx8zNUWod8jpVX69SLRcQJ5FbrWdteqy3";
    let tx = build_and_sign_sol_transfer(&dummy_keypair, dummy_recipient, 100_000_000, dummy_blockhash);
    assert!(tx.is_ok(), "Transfer tx building failed: {:?}", tx.err());
    let bytes = tx.unwrap();
    assert!(bytes.len() > 100);
    assert_eq!(bytes[0], 1);
}

#[test]
fn test_build_and_sign_spl_transfer() {
    let dummy_keypair = [7u8; 64];
    let source_ata = "Ek3CKyUyrUd46MpiaPGiYoQogZrMWEVasJN9eFAWLVpS";
    let dest_ata = "9LcYp5JB7vpUEPVhCnYjAQjznkCgYnTY42YyWAjBVaMQ";
    let dummy_blockhash = "9tTTSqZM29Vsx8zNUWod8jpVX69SLRcQJ5FbrWdteqy3";
    let tx = build_and_sign_spl_transfer(&dummy_keypair, source_ata, dest_ata, 20_000_000, dummy_blockhash);
    assert!(tx.is_ok(), "SPL transfer tx building failed: {:?}", tx.err());
    let bytes = tx.unwrap();
    assert!(bytes.len() > 100);
    assert_eq!(bytes[0], 1);
}

#[test]
fn test_build_and_sign_spl_transfer_with_create_ata() {
    let dummy_keypair = [7u8; 64];
    let source_ata = "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU";
    let dest_ata = "Ek3CKyUyrUd46MpiaPGiYoQogZrMWEVasJN9eFAWLVpS";
    let recipient_wallet = "9LcYp5JB7vpUEPVhCnYjAQjznkCgYnTY42YyWAjBVaMQ";
    let mint = "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU";
    let dummy_blockhash = "9tTTSqZM29Vsx8zNUWod8jpVX69SLRcQJ5FbrWdteqy3";
    let tx = build_and_sign_spl_transfer_with_create_ata(
        &dummy_keypair,
        source_ata,
        dest_ata,
        recipient_wallet,
        mint,
        20_000_000,
        dummy_blockhash,
    );
    assert!(tx.is_ok(), "SPL transfer with create ATA building failed: {:?}", tx.err());
    let bytes = tx.unwrap();
    assert!(bytes.len() > 100);
    assert_eq!(bytes[0], 1);
}

#[test]
fn test_find_program_address() {
    let program_id = "3JF3sEqM796hk5WFqA6EtmEwJQ9quALszsfJyvXNQKy3";
    let swap_id = [0x55u8; 32];
    let pda = find_program_address(&[b"htlc_swap", &swap_id], program_id);
    assert!(pda.is_ok());
    let (addr, bump) = pda.unwrap();
    assert!(!addr.is_empty());
    let _ = bump;

    // SEC-59: Seed exceeding 32 bytes must be rejected
    let long_seed = [1u8; 33];
    assert!(find_program_address(&[&long_seed], program_id).is_err());

    // SEC-59: More than 16 seeds must be rejected
    let many_seeds = vec![b"seed".as_slice(); 17];
    assert!(find_program_address(&many_seeds, program_id).is_err());

    // SEC-59: ATA with invalid length address must be rejected
    assert!(find_associated_token_address("invalid", "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU").is_err());
}

#[test]
fn test_build_and_sign_init_swap() {
    let dummy_keypair = [7u8; 64];
    let recipient_wallet = "9LcYp5JB7vpUEPVhCnYjAQjznkCgYnTY42YyWAjBVaMQ";
    let mint = "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU";
    let program_id = "3JF3sEqM796hk5WFqA6EtmEwJQ9quALszsfJyvXNQKy3";
    let swap_id = [0x11u8; 32];
    let hash160 = [0x22u8; 20];
    let dummy_blockhash = "9tTTSqZM29Vsx8zNUWod8jpVX69SLRcQJ5FbrWdteqy3";

    let tx = build_and_sign_init_swap(
        &dummy_keypair,
        recipient_wallet,
        mint,
        program_id,
        &swap_id,
        &hash160,
        1_000_000,
        1793740000,
        dummy_blockhash,
    );
    assert!(tx.is_ok(), "InitSwap tx building failed: {:?}", tx.err());
    let bytes = tx.unwrap();
    assert!(bytes.len() > 200);
    assert_eq!(bytes[0], 1);
}

#[test]
fn test_build_and_sign_claim_swap() {
    let dummy_keypair = [7u8; 64];
    let mint = "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU";
    let program_id = "3JF3sEqM796hk5WFqA6EtmEwJQ9quALszsfJyvXNQKy3";
    let swap_id = [0x11u8; 32];
    let secret = [0x33u8; 32];
    let dummy_blockhash = "9tTTSqZM29Vsx8zNUWod8jpVX69SLRcQJ5FbrWdteqy3";

    let tx = build_and_sign_claim_swap(
        &dummy_keypair,
        mint,
        program_id,
        &swap_id,
        &secret,
        &[0x22u8; 32],
        dummy_blockhash,
    );
    assert!(tx.is_ok(), "ClaimSwap tx building failed: {:?}", tx.err());
    let bytes = tx.unwrap();
    assert!(bytes.len() > 180);
    assert_eq!(bytes[0], 1);
}

#[test]
fn test_build_and_sign_refund_swap() {
    let dummy_keypair = [7u8; 64];
    let mint = "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU";
    let program_id = "3JF3sEqM796hk5WFqA6EtmEwJQ9quALszsfJyvXNQKy3";
    let swap_id = [0x11u8; 32];
    let dummy_blockhash = "9tTTSqZM29Vsx8zNUWod8jpVX69SLRcQJ5FbrWdteqy3";

    let tx = build_and_sign_refund_swap(
        &dummy_keypair,
        mint,
        program_id,
        &swap_id,
        dummy_blockhash,
    );
    assert!(tx.is_ok(), "RefundSwap tx building failed: {:?}", tx.err());
    let bytes = tx.unwrap();
    assert!(bytes.len() > 140);
    assert_eq!(bytes[0], 1);
}

#[test]
fn test_build_and_sign_withdraw_pending() {
    let dummy_keypair = [7u8; 64];
    let mint = "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU";
    let program_id = "3JF3sEqM796hk5WFqA6EtmEwJQ9quALszsfJyvXNQKy3";
    let swap_id = [0x11u8; 32];
    let sender_pubkey = [0x22u8; 32];
    let dummy_blockhash = "9tTTSqZM29Vsx8zNUWod8jpVX69SLRcQJ5FbrWdteqy3";

    let tx = build_and_sign_withdraw_pending(
        &dummy_keypair,
        mint,
        program_id,
        &swap_id,
        &sender_pubkey,
        dummy_blockhash,
    );
    assert!(tx.is_ok(), "WithdrawPending tx building failed: {:?}", tx.err());
    let bytes = tx.unwrap();
    assert!(bytes.len() > 140);
    assert_eq!(bytes[0], 1);
    // Instruction 1 data: 33 bytes length (33), tag 4 (WithdrawPending), then swap_id
    let mut expected_ix_data = vec![33u8, 4u8];
    expected_ix_data.extend_from_slice(&swap_id);
    assert!(
        bytes.windows(expected_ix_data.len()).any(|w| w == expected_ix_data.as_slice()),
        "WithdrawPending must serialize instruction tag 4"
    );
}

#[test]
fn test_solana_active_status_and_hash_memcmp_filter() {
    let active_status_b58 = crate::core::keys::base58_encode(&[1]);
    assert_eq!(active_status_b58, "2");

    let hash_bytes = [0x5au8; 20];
    let b58_hash = crate::core::keys::base58_encode(&hash_bytes);
    assert!(!b58_hash.is_empty());
    assert_eq!(crate::core::keys::base58_decode(&b58_hash).unwrap(), hash_bytes);

    // Verify status byte matching: status 1 (Active) and status 4 (PendingWithdrawal)
    let is_resolvable_status = |status: u8| status == 1 || status == 4;
    assert!(is_resolvable_status(1));
    assert!(is_resolvable_status(4));
    assert!(!is_resolvable_status(2)); // Claimed
    assert!(!is_resolvable_status(3)); // Refunded
}

#[tokio::test]
async fn test_solana_balance_cache_keys_and_invalidation() {
    let (tx, _rx) = broadcast::channel(10);
    let watcher = SolanaWatcher::new(
        ChainId::SolanaDevnet,
        "https://api.devnet.solana.com".to_string(),
        "3JF3sEqM796hk5WFqA6EtmEwJQ9quALszsfJyvXNQKy3".to_string(),
        "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU".to_string(),
        tx,
    );

    let owner = "9LcYp5JB7vpUEPVhCnYjAQjznkCgYnTY42YyWAjBVaMQ";
    let mint = "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU";

    // Insert into cache directly simulating atomic balance query
    {
        let mut cache = watcher.cached_balances.write().await;
        cache.insert(format!("spl:{}:{}", owner, mint), 50.25);
        cache.insert(format!("sol:{}", owner), 1.5);
    }

    assert_eq!(watcher.get_cached_spl_token_balance(owner, mint).await, Some(50.25));
    assert_eq!(watcher.get_cached_sol_balance(owner).await, Some(1.5));

    // Invalidation clears owner entries
    watcher.invalidate_balance_cache(Some(owner)).await;
    assert_eq!(watcher.get_cached_spl_token_balance(owner, mint).await, None);
    assert_eq!(watcher.get_cached_sol_balance(owner).await, None);
}

#[tokio::test]
async fn test_get_swap_parties_zero_swap_id_and_transfer_program_rejection() {
    let (tx, _rx) = broadcast::channel(10);
    let watcher = SolanaWatcher::new(
        ChainId::SolanaDevnet,
        "https://api.devnet.solana.com".to_string(),
        "3JF3sEqM796hk5WFqA6EtmEwJQ9quALszsfJyvXNQKy3".to_string(),
        "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU".to_string(),
        tx,
    );
    let res = watcher.get_swap_parties([0u8; 32]).await;
    assert_eq!(res.unwrap_err(), "Invalid all-zero swap ID");

    let dummy_keypair = [1u8; 64];
    let mint = "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU";
    let res_sol = watcher.transfer_sol(&dummy_keypair, watcher.program_id(), 100).await;
    assert!(res_sol.unwrap_err().contains("Direct transfer to program address is not allowed"));
    let res_spl = watcher.transfer_spl_token(&dummy_keypair, watcher.program_id(), mint, 100).await;
    assert!(res_spl.unwrap_err().contains("Direct transfer to program address is not allowed"));
    let valid_rec = crate::core::keys::base58_encode(&[2u8; 32]);
    let res_bad_mint = watcher.transfer_spl_token(&dummy_keypair, &valid_rec, "invalid_mint", 100).await;
    assert!(res_bad_mint.unwrap_err().contains("Invalid or zero Solana token mint"));
}

#[test]
fn test_solana_finalized_default_and_confirmation_predicate() {
    if std::env::var_os("SOLANA_COMMITMENT").is_none() {
        let (tx, _rx) = broadcast::channel(4);
        let watcher = SolanaWatcher::new(
            ChainId::SolanaDevnet,
            "https://api.devnet.solana.com".to_string(),
            "3JF3sEqM796hk5WFqA6EtmEwJQ9quALszsfJyvXNQKy3".to_string(),
            "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU".to_string(),
            tx,
        );
        assert_eq!(watcher.commitment(), "finalized");
    }

    assert!(!SolanaWatcher::is_confirmation_satisfied("confirmed", "finalized"));
    assert!(!SolanaWatcher::is_confirmation_satisfied("processed", "finalized"));
    assert!(SolanaWatcher::is_confirmation_satisfied("finalized", "finalized"));
    assert!(SolanaWatcher::is_confirmation_satisfied("confirmed", "confirmed"));
    assert!(SolanaWatcher::is_confirmation_satisfied("finalized", "confirmed"));
}

#[test]
fn test_solana_compute_budget_priority_fee_and_wire_encoding() {
    use super::types::{
        estimate_priority_fee_lamports, COMPUTE_BUDGET_PROGRAM_ID_B58,
        DEFAULT_SOLANA_PRIORITY_FEE_MICROLAMPORTS, MAX_SOLANA_PRIORITY_FEE_MICROLAMPORTS,
        MIN_SOLANA_PRIORITY_FEE_MICROLAMPORTS,
    };

    assert_eq!(estimate_priority_fee_lamports(200_000, 10_000), 2_000);
    assert_eq!(estimate_priority_fee_lamports(100_000, 10_001), 1_001);
    assert_eq!(estimate_priority_fee_lamports(100_000, 0), 0);

    let samples = serde_json::json!([
        {"prioritizationFee": 0},
        {"prioritizationFee": 100},
        {"prioritizationFee": 15_000},
        {"prioritizationFee": 25_000},
        {"prioritizationFee": 900_000}
    ]);
    assert_eq!(
        SolanaWatcher::parse_priority_fee_from_samples(&samples),
        MAX_SOLANA_PRIORITY_FEE_MICROLAMPORTS
    );
    let low_samples = serde_json::json!([{"prioritizationFee": 100}]);
    assert_eq!(
        SolanaWatcher::parse_priority_fee_from_samples(&low_samples),
        MIN_SOLANA_PRIORITY_FEE_MICROLAMPORTS
    );
    assert_eq!(
        SolanaWatcher::parse_priority_fee_from_samples(&serde_json::json!([])),
        DEFAULT_SOLANA_PRIORITY_FEE_MICROLAMPORTS
    );

    let cb_bytes = crate::core::keys::base58_decode(COMPUTE_BUDGET_PROGRAM_ID_B58).unwrap();
    assert_eq!(cb_bytes.len(), 32);

    let kp = [7u8; 64];
    let mint = "4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU";
    let prog = "3JF3sEqM796hk5WFqA6EtmEwJQ9quALszsfJyvXNQKy3";
    let bh = "9tTTSqZM29Vsx8zNUWod8jpVX69SLRcQJ5FbrWdteqy3";
    let tx = build_and_sign_init_swap(
        &kp,
        "9LcYp5JB7vpUEPVhCnYjAQjznkCgYnTY42YyWAjBVaMQ",
        mint,
        prog,
        &[0x11u8; 32],
        &[0x22u8; 20],
        1_000_000,
        1793740000,
        bh,
    )
    .unwrap();
    assert!(
        tx.windows(32).any(|w| w == cb_bytes.as_slice()),
        "Solana InitSwap tx must include ComputeBudgetProgram account"
    );
    // SetComputeUnitLimit(200_000): len=5, disc=2, 200_000_u32.to_le_bytes()
    let mut expected_cu_limit = vec![5u8, 2u8];
    expected_cu_limit.extend_from_slice(&200_000u32.to_le_bytes());
    assert!(
        tx.windows(expected_cu_limit.len()).any(|w| w == expected_cu_limit.as_slice()),
        "Solana InitSwap tx must encode SetComputeUnitLimit instruction"
    );
    // SetComputeUnitPrice(10_000): len=9, disc=3, 10_000_u64.to_le_bytes()
    let mut expected_cu_price = vec![9u8, 3u8];
    expected_cu_price.extend_from_slice(&DEFAULT_SOLANA_PRIORITY_FEE_MICROLAMPORTS.to_le_bytes());
    assert!(
        tx.windows(expected_cu_price.len()).any(|w| w == expected_cu_price.as_slice()),
        "Solana InitSwap tx must encode SetComputeUnitPrice instruction"
    );
}


