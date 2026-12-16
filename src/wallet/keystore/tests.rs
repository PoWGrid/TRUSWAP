use super::*;
use std::fs;

#[test]
fn test_vault_compression_encryption_roundtrip() {
    let temp_dir = std::env::temp_dir().join(format!("truswap_test_{}", rand::random::<u32>()));
    let mut vault = EncryptedVault::open(&temp_dir).expect("Failed to open vault");

    // 1. Generate and test Dual-Vault in vault
    let wallet = vault.get_or_create_wallet().expect("Failed to create wallet");
    assert!(wallet.address.starts_with('T'));
    let base_addr = vault.get_base_address().expect("Failed to get base address");
    assert!(base_addr.starts_with("0x") && base_addr.len() == 42);

    let export = vault.export_wallet().expect("Failed to export wallet");
    assert_eq!(export.address, wallet.address);
    assert_eq!(export.base_address, base_addr);
    assert_eq!(export.mnemonic.split_whitespace().count(), 24);
    assert_eq!(export.base_mnemonic.split_whitespace().count(), 24);
    assert_eq!(export.mnemonic, export.base_mnemonic);
    assert_eq!(export.accounts.len(), 1);
    assert_eq!(export.active_account_index, 0);
    assert!(export.priv_key_wif.starts_with('K') || export.priv_key_wif.starts_with('L'));
    assert!(export.base_priv_key_hex.starts_with("0x"));

    // Test multi-account creation and switching
    let acc2 = vault.create_account(Some("Trading Alpha".to_string())).expect("Failed to create account 2");
    assert_eq!(acc2.index, 1);
    assert_eq!(acc2.name, "Trading Alpha");
    assert_ne!(acc2.address, wallet.address);
    assert_ne!(acc2.base_address, base_addr);

    let exp_after_create = vault.export_wallet().unwrap();
    assert_eq!(exp_after_create.accounts.len(), 2);
    assert_eq!(exp_after_create.address, wallet.address); // Still account 0 active

    // Switch to account 1
    let switched = vault.switch_account(1).expect("Failed to switch account");
    assert_eq!(switched.index, 1);
    let exp_after_switch = vault.export_wallet().unwrap();
    assert_eq!(exp_after_switch.active_account_index, 1);
    assert_eq!(exp_after_switch.address, acc2.address);
    assert_eq!(exp_after_switch.base_address, acc2.base_address);

    // Switch back to account 0
    vault.switch_account(0).expect("Failed to switch back");

    // 2. Add swap records
    let records = vec![SwapRecord {
        swap_id: [0x11u8; 32],
        secret: [0x22u8; 32],
        hash160: [0x33u8; 20],
        direction: 1,
        step: 2,
        status: 0,
        tru_atoms: 10_000_000_000,
        usdc_atomic: 100_000_000,
        timelock: 1790900000,
        created_at: 1790800000,
        beneficiary: "0x1111111111111111111111111111111111111111".to_string(),
        account_index: 0,
    }];

    vault.save_records(&records).expect("Failed to save records");

    // Verify vault.dat exists and does NOT contain plain text keys or addresses
    let raw = fs::read(&vault.file_path).unwrap();
    assert_eq!(&raw[..8], MAGIC_HEADER_V7);
    assert!(!String::from_utf8_lossy(&raw).contains(&wallet.address));
    assert!(!String::from_utf8_lossy(&raw).contains(&base_addr));
    assert!(!String::from_utf8_lossy(&raw).contains("0x1111111111111111111111111111111111111111"));

    // Reopen vault and verify all data and accounts persist
    let mut reopened = EncryptedVault::open(&temp_dir).expect("Failed to reopen vault");
    let reopened_wallet = reopened.get_or_create_wallet().expect("Failed to get wallet");
    assert_eq!(reopened_wallet.address, wallet.address);
    assert_eq!(reopened_wallet.priv_key, wallet.priv_key);
    assert_eq!(reopened.get_base_address().unwrap(), base_addr);

    let reopened_accounts = reopened.get_accounts().unwrap();
    assert_eq!(reopened_accounts.len(), 2);
    assert_eq!(reopened_accounts[1].name, "Trading Alpha");

    let loaded_records = reopened.load_records().expect("Failed to load records");
    assert_eq!(loaded_records, records);

    // 3. Test Master Mnemonic Import (24 words or 12 words): blocked while active swap exists, allowed once settled
    let phrase = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    assert!(
        reopened.set_master_mnemonic(phrase).is_err(),
        "set_master_mnemonic must fail while status=0 active swaps exist"
    );
    let mut settled = reopened.load_records().expect("load records");
    for r in &mut settled {
        r.status = 1;
        r.step = 4;
    }
    reopened.save_records(&settled).expect("save settled records");
    let (imp_tru, imp_base) = reopened.set_master_mnemonic(phrase).expect("Failed to import mnemonic");
    let exp2 = reopened.export_wallet().expect("Failed to export imported wallet");
    assert_eq!(exp2.address, imp_tru);
    assert_eq!(exp2.base_address, imp_base);
    assert_eq!(exp2.mnemonic, phrase);
    assert_eq!(exp2.base_mnemonic, phrase);
    assert_eq!(exp2.accounts.len(), 1);

    let _ = fs::remove_dir_all(&temp_dir);
}

#[test]
fn test_multi_mnemonic_and_account_derivation() {
    let temp_dir = std::env::temp_dir().join(format!("truswap_test_{}", rand::random::<u32>()));
    let mut vault = EncryptedVault::open(&temp_dir).expect("Failed to open vault");
    let initial_kp = vault.get_or_create_wallet().expect("Failed to create wallet");
    let exp1 = vault.export_wallet().unwrap();
    assert_eq!(exp1.accounts.len(), 1);
    let mnem1 = exp1.mnemonic.clone();

    // 1. Create a second account: MUST have a new independent 24-word seed phrase
    let acc2 = vault.create_account(Some("Savings".to_string())).expect("Failed to create acc2");
    assert_eq!(acc2.index, 1);
    vault.switch_account(1).unwrap();
    let exp2 = vault.export_wallet().unwrap();
    assert_ne!(exp2.mnemonic, mnem1);
    assert_eq!(exp2.mnemonic.split_whitespace().count(), 24);
    assert_eq!(exp2.address, acc2.address);

    // 2. Import external 12-word BIP-39 test vector with derivation index 1
    let imported_phrase = "zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo wrong";
    let imported_acc = vault.import_seed_phrase(imported_phrase, Some(1), Some("MetaMask 2".to_string()))
        .expect("Failed to import with index 1");
    assert_eq!(imported_acc.base_address, "0xd1a7451beB6FE0326b4B78e3909310880B781d66");
    assert_eq!(imported_acc.derivation_index, 1);

    // 3. Export on imported account MUST show its own 12-word imported phrase and correct addresses
    let exp3 = vault.export_wallet().unwrap();
    assert_eq!(exp3.mnemonic, imported_phrase);
    assert_eq!(exp3.base_address, "0xd1a7451beB6FE0326b4B78e3909310880B781d66");

    // 4. Persistence check: Reopen from disk
    let mut reopened = EncryptedVault::open(&temp_dir).expect("Failed to reopen vault");
    let accounts = reopened.get_accounts().unwrap();
    assert_eq!(accounts.len(), 3);
    assert_eq!(accounts[2].base_address, "0xd1a7451beB6FE0326b4B78e3909310880B781d66");
    assert_eq!(accounts[2].derivation_index, 1);

    reopened.switch_account(0).unwrap();
    let exp_reopened_0 = reopened.export_wallet().unwrap();
    assert_eq!(exp_reopened_0.mnemonic, mnem1);
    assert_eq!(exp_reopened_0.address, initial_kp.address);

    let _ = fs::remove_dir_all(&temp_dir);
}

#[test]
fn test_account_rename_validation_and_delete() {
    let temp_dir = std::env::temp_dir().join(format!("truswap_test_{}", rand::random::<u32>()));
    let mut vault = EncryptedVault::open(&temp_dir).expect("Failed to open vault");
    let _ = vault.get_or_create_wallet().expect("Failed to create wallet");

    let acc2 = vault.create_account(Some("Savings".to_string())).expect("Failed to create acc2");
    assert_eq!(acc2.index, 1);

    // Empty or whitespace names must be rejected
    assert!(vault.rename_account(1, "").is_err());
    assert!(vault.rename_account(1, "   ").is_err());
    assert!(vault.rename_account(1, &"a".repeat(65)).is_err());

    // Valid rename trims and succeeds
    let renamed = vault.rename_account(1, "  Cold Vault  ").expect("Rename failed");
    assert_eq!(renamed.name, "Cold Vault");

    // Deleting account 1 succeeds
    let active = vault.delete_account(1).expect("Failed to delete account 1");
    assert_eq!(active.index, 0);

    // Deleting the last remaining account must be rejected
    assert!(vault.delete_account(0).is_err());

    let _ = fs::remove_dir_all(&temp_dir);
}

#[test]
fn test_swap_record_account_index_and_zeroization_hygiene() {
    let temp_dir = std::env::temp_dir().join(format!("truswap_test_{}", rand::random::<u32>()));
    let mut vault = EncryptedVault::open(&temp_dir).expect("Failed to open vault");
    let _ = vault.get_or_create_wallet().expect("Failed to create wallet");

    let mut record = SwapRecord {
        hash160: [1u8; 20],
        swap_id: [2u8; 32],
        secret: [3u8; 32],
        step: 3,
        status: 0,
        direction: 0,
        tru_atoms: 100_000_000,
        usdc_atomic: 50_000_000,
        timelock: 1000,
        created_at: 1000,
        beneficiary: "0x1111111111111111111111111111111111111111".to_string(),
        account_index: 2,
    };

    vault.save_records(&[record.clone()]).expect("Failed to save record");
    let loaded = vault.load_records().expect("Failed to load records");
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].account_index, 2);
    assert_eq!(loaded[0].secret, [3u8; 32]);

    zeroize::Zeroize::zeroize(&mut record.secret);
    record.status = 3;
    vault.save_records(&[record]).expect("Failed to save updated record");
    let loaded2 = vault.load_records().expect("Failed to load records");
    assert_eq!(loaded2[0].secret, [0u8; 32]);
    assert_eq!(loaded2[0].status, 3);

    let _ = fs::remove_dir_all(&temp_dir);
}

#[test]
fn test_base_priv_key_and_regenerate_sync_active_account() {
    let temp_dir = std::env::temp_dir().join(format!("truswap_test_{}", rand::random::<u32>()));
    let mut vault = EncryptedVault::open(&temp_dir).expect("Failed to open vault");
    let _ = vault.get_or_create_wallet().expect("Failed to create wallet");
    let sol_before = vault.get_solana_address().expect("Initial Solana address");

    // All-zero Base private key must be rejected
    assert!(vault.set_base_priv_key(&"0".repeat(64)).is_err());

    // Valid imported private key must sync active account and not be overwritten on reload
    let key_hex = "1111111111111111111111111111111111111111111111111111111111111111";
    let imported_addr = vault.set_base_priv_key(key_hex).expect("Import valid Base key");
    let (_, acc_addr) = vault.get_account_base_key(0).expect("Get synced account Base key");
    assert_eq!(acc_addr, imported_addr);
    let exp = vault.export_wallet().expect("Export synced wallet");
    assert_eq!(exp.base_address, imported_addr);
    assert_eq!(vault.get_solana_address().expect("Solana address preserved"), sol_before);

    // Reopening from disk must preserve imported Base key
    let mut reopened = EncryptedVault::open(&temp_dir).expect("Reopen vault");
    let (_, reopened_addr) = reopened.get_account_base_key(0).expect("Reopened account Base key");
    assert_eq!(reopened_addr, imported_addr);

    // Regenerating Base wallet must also sync active account
    let regen_addr = reopened.regenerate_base_wallet().expect("Regenerate Base wallet");
    let (_, synced_regen) = reopened.get_account_base_key(0).expect("Get regenerated account key");
    assert_eq!(synced_regen, regen_addr);
    assert_ne!(regen_addr, imported_addr);

    let _ = fs::remove_dir_all(&temp_dir);
}

#[test]
fn test_parser_fails_closed_export_zeroize_and_account_name_validation() {
    // 1. Corrupt / truncated v9 binary wallet must fail closed instead of silently recovering partial accounts
    let mut off = 0usize;
    assert!(storage::wallet_parser::parse_v9_wallet(&[1u8; 40], &mut off).is_err());

    let mut oversized_count = vec![1u8];
    oversized_count.extend_from_slice(&[9u8; 32]); // priv_key
    oversized_count.extend_from_slice(&0u64.to_le_bytes()); // created_at
    oversized_count.push(1);
    oversized_count.push(b'T');
    oversized_count.extend_from_slice(&[8u8; 32]); // base_priv_key
    oversized_count.push(2);
    oversized_count.extend_from_slice(b"0x");
    oversized_count.push(0); // base_mnemonic len
    oversized_count.extend_from_slice(&0u32.to_le_bytes()); // active index
    oversized_count.extend_from_slice(&65u32.to_le_bytes()); // acc_count > 64
    let mut off2 = 0usize;
    assert!(storage::wallet_parser::parse_v9_wallet(&oversized_count, &mut off2).is_err());

    // 2. create_account name validation, WalletExport zeroize, and atomic 0o600 vault save
    let temp_dir = std::env::temp_dir().join(format!("truswap_test_{}", rand::random::<u32>()));
    let mut vault = EncryptedVault::open(&temp_dir).expect("Open vault");
    let _ = vault.get_or_create_wallet().expect("Create wallet");
    assert!(vault.create_account(Some("a".repeat(65))).is_err());
    let created = vault.create_account(Some("  Vault Ops  ".to_string())).expect("Trimmed name");
    assert_eq!(created.name, "Vault Ops");
    assert!(!temp_dir.join("vault.tmp").exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&vault.file_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    let mut exp = vault.export_wallet().expect("Export wallet");
    exp.zeroize_secrets();
    assert!(exp.priv_key_hex.is_empty() && exp.mnemonic.is_empty() && exp.solana_priv_key_base58.is_empty());
    let _ = fs::remove_dir_all(&temp_dir);
}

#[test]
fn test_normalize_seed_phrase_and_import_uppercase_mnemonic() {
    let canonical = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    let mobile_messy = "  Abandon\n  ABANDON  abandon   abandon abandon\tabandon abandon abandon abandon abandon abandon About  ";
    assert_eq!(accounts::import::normalize_seed_phrase(mobile_messy).as_str(), canonical);

    let dir_a = std::env::temp_dir().join(format!("truswap_norm_a_{}", rand::random::<u32>()));
    let dir_b = std::env::temp_dir().join(format!("truswap_norm_b_{}", rand::random::<u32>()));
    let mut vault_a = EncryptedVault::open(&dir_a).expect("Open vault A");
    let mut vault_b = EncryptedVault::open(&dir_b).expect("Open vault B");

    let summary_a = vault_a.import_seed_phrase(canonical, Some(0), Some("Canonical".to_string())).expect("Canonical import");
    let summary_b = vault_b.import_seed_phrase(mobile_messy, Some(0), Some("Mobile".to_string())).expect("Uppercase import");

    assert_eq!(summary_a.index, 0, "fresh vault import must initialize Account 0 directly");
    assert_eq!(summary_b.index, 0, "fresh vault import must initialize Account 0 directly");
    assert_eq!(summary_a.address, summary_b.address);
    assert_eq!(summary_a.base_address, summary_b.base_address);
    assert_eq!(summary_a.solana_address, summary_b.solana_address);
    assert_eq!(summary_a.name, "Canonical");
    assert_eq!(summary_b.name, "Mobile");

    // Raw private key import must NOT export mismatched base_mnemonic
    let raw_pk = "0x1111111111111111111111111111111111111111111111111111111111111111";
    let imported_base = vault_a.set_base_priv_key(raw_pk).expect("set_base_priv_key");
    let exp_after_raw = vault_a.export_wallet().expect("export_wallet");
    assert_eq!(exp_after_raw.base_address, imported_base);
    assert!(
        exp_after_raw.base_mnemonic.is_empty(),
        "export_wallet must not return mismatched base_mnemonic after raw private key import"
    );

    let _ = fs::remove_dir_all(&dir_a);
    let _ = fs::remove_dir_all(&dir_b);
}


