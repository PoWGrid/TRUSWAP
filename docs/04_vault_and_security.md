# 4. Vault & Key Security

## Mnemonic Generation & Deterministic Derivation

TRUSWAP derives all chain accounts from a single mnemonic (`src/core/keys/`):

- **Mnemonic Creation:** 24-word BIP-39 phrases are generated using `rand::thread_rng()`.
- **12-Word & 24-Word Standard BIP-39 Seed Derivation:** Both 12-word and 24-word BIP-39 phrases derive keys across all runtime paths (`derive_tru_wallet_from_mnemonic_index`, `derive_base_wallet_from_mnemonic_index`, `derive_solana_wallet_from_mnemonic_index`, `import_seed_phrase`, and `post_derive_preview`) via standard BIP-39 PBKDF2-HMAC-SHA512 (`mnemonic.to_seed("")`).

| Chain | Derivation Path | Curve & Scheme | Address Format |
| --- | --- | --- | --- |
| **TRU (P2PKH)** | `m/44'/5526101'/{index}'/0/0` | `secp256k1` ECDSA | Base58Check (`0x41` -> prefix `T`, TRU Core `0x00545255`) |
| **Base (EVM)** | `m/44'/60'/0'/0/{index}` | `secp256k1` Keccak-256 | Checksummed `0x...` (20 bytes) |
| **Solana (SPL)** | `m/44'/501'/{index}'/0'` | SLIP-0010 `Ed25519` | Base58 (32 bytes) |

> [!NOTE]
> Post-quantum WOTS+ (`truq1:<138 or 208 hex>:<16 hex>`) keys are **not** derived inside TRUSWAP from the BIP-39 mnemonic. `truq1:` descriptors are parsed and validated (`src/core/script/mod.rs`) exclusively for TRU block explorer display and as external withdrawal destinations (`POST /api/vault/withdraw`).

## Multi-Account Management & Seed Import (`VaultV9`)

`VaultV9` (`PAYLOAD_VERSION_V9 = 0x09`) supports multiple isolated accounts inside one encrypted container (`src/wallet/keystore/types.rs`, `src/api/handlers/accounts.rs`):

- **Per-Account State:** Each `VaultAccountData` stores `index`, `name`, TRU keys/address (`priv_key`, `address`), Base keys/address (`base_priv_key`, `base_address`), `created_at`, originating `mnemonic`, and `derivation_index` (Solana keys/addresses are derived on demand rather than stored in the binary payload). `VaultV9` also persists `active_account_index`, `accounts` (up to `64` accounts validated by `parse_v9_wallet`), `SwapRecord` entries (tagged with `account_index`), and resolved `counterparty_pubkeys` (`[u8; 20]` `hash160` -> compressed secp256k1 pubkey hex) across restarts.
- **Account APIs (`require_auth`):** Manage accounts via `GET /api/vault/accounts` and `POST /api/vault/accounts/{create,switch,rename,delete}`. Account deletion (`crud::delete_account` & `perform_delete_account`) rejects removing the sole remaining account (`<= 1`) as well as any account holding spendable TRU UTXOs, active swaps (`status == 0`), or pending withdrawals (`status == 4`).
- **External Seed Import & Preview:** `POST /api/vault/import_seed` imports any 12- or 24-word BIP-39 phrase with a chosen `derivation_index`, while `POST /api/vault/derive_preview` derives up to 10 preview `(index, base_address, tru_address, solana_address)` tuples (`offset <= 999`, `offset + count <= 1000`) without persisting keys (rate-limited to 5 requests/sec).

## Vault Binary Container (`TRUSWAP\x07`)

Wallet state and derived key metadata are persisted in an authenticated, compressed container (`src/wallet/keystore/`):

<div class="doc-formula">
<div class="doc-formula-label">Vault Storage Pipeline (MAGIC_HEADER_V7)</div>
<div class="doc-formula-math">Vault Bytes = b"TRUSWAP\x07" [8B] || salt [16B] || nonce [12B] || AES-256-GCM(key, nonce, Deflate(VaultV9), aad=header||salt)</div>
<div class="doc-formula-note">v1.3.0 uses <code>MAGIC_HEADER_V7</code> (<code>TRUSWAP\x07</code>) exclusively; on first startup, legacy v1–v6 containers (<code>TRUSWAP\x01</code>..<code>TRUSWAP\x06</code>) are preserved as <code>vault.dat.pre-v1.3.0.&lt;ts&gt;.bak</code> before initializing a fresh v1.3.0 wallet, whereas unrecognized headers or AEAD failures abort fail-closed. Decompression enforces a strict 16 MB upper bound before parsing to block decompression bombs.</div>
</div>

## Hardware Master Key Sealing Hierarchy

The 32-byte AES-256-GCM vault key is provisioned and unsealed from `data_dir/.vault.key` variants by `HardwareKeystore::load_or_seal_key` (`src/wallet/hw_keystore/mod.rs`) in strict evaluation order:

| Priority | Platform / Mechanism | Key Artifact | Notes |
| --- | --- | --- | --- |
| **1** | **Explicit Password Override** | `TRUSWAP_VAULT_PASSWORD` env | Derives key via Argon2id (`PasswordArgon2id`) using `.vault.salt`. Evaluated **first**, bypassing hardware sealing and `TRUSWAP_STRICT_HARDWARE=1`. |
| **2** | **Android (`AndroidKeyStore`)** | `.vault.keystore` (`truswap_hw_master_key`) | `TRUSWAP_ANDR_KS1` header + JNI-sealed 32B key (`src/android/keystore.rs`); key material stays in the Android TEE keystore (API 26+ hardware-backed where supported). |
| **3** | **Linux TPM 2.0** | `.vault.tpm2` via `/dev/tpmrm0` | Requires runtime user membership in group `tss`. Fails hard if `.vault.tpm2` unseal fails or if `TRUSWAP_STRICT_HARDWARE=1` cannot seal TPM 2.0. |
| **4** | **Windows DPAPI** | `.vault.dpapi` | Sealed with Win32 `CryptProtectData` (`CRYPTPROTECT_UI_FORBIDDEN`) and app entropy; legacy Argon2id host-sealed `.vault.dpapi` files remain readable on Windows. |
| **5** | **Host Fingerprint Binding** | `.vault.hwseal` (`TRUSWAP_HWSEALV1`) + `.vault.salt` | Argon2id (`m=65536, t=3, p=4`) + AES-256-GCM bound to host hardware identifiers. Creation and unsealing are refused when `TRUSWAP_STRICT_HARDWARE=1`. |

<div class="doc-alert doc-alert-warn">
<div class="doc-alert-title">No Silent Key Regeneration</div>
If an existing `.vault.keystore`, `.vault.tpm2`, `.vault.dpapi`, or `.vault.hwseal` file fails validation or cannot be unsealed on the current host, startup aborts with an explicit error instead of overwriting or regenerating vault keys.
</div>

## OS Memory Hardening (`src/core/security.rs`)

- **Dump Prevention:** Sets `PR_SET_DUMPABLE=0` on Linux and Android processes (`#[cfg(any(target_os = "linux", target_os = "android"))]`) to block `ptrace` attachment and core dump generation.
- **Memory Locking:** Sensitive key buffers are pinned in physical RAM using `mlock` + `MADV_DONTDUMP` (Linux & Android) and `VirtualLock` (Windows) so secret material is excluded from swapfiles and crash dumps.
- **Zeroization:** Transient signing secrets (such as 32-byte Ed25519 seed slices extracted in `signing_key_from_64` in `src/chains/solana/pda.rs`) are wiped immediately via `zeroize::Zeroize` after key construction.
