# TRUSWAP (`v1.3.0`)

TRUSWAP is a local, non-custodial Rust daemon and web/Android application for peer-to-peer cross-chain atomic swaps between **TRU (UTXO)** and **USDC** on **Base (EVM Layer-2)** or **Solana (SPL Layer-1)** using Hashed Timelock Contracts (HTLCs).

> See [`docs/README.md`](docs/README.md) (or `http://127.0.0.1:8899/docs` while running) for the full 11-chapter technical reference.

## Overview

- **Local Execution Model:** Runs a loopback HTTP/WebSocket daemon (`127.0.0.1:8899` by default) on Desktop (Linux x86_64/ARM64, Windows x64; source builds on unsupported hosts require `TRUSWAP_VAULT_PASSWORD`) or inside Android (`com.powgrid.truswap` via `libtruswap.so`), keeping private keys and signing operations local.
- **Swap Settlement Pairs:**
  - **TRU <-> Base USDC** (`BaseHTLC.sol`, EVM `HASH160` + `block.timestamp` timelock)
  - **TRU <-> Solana USDC** (`solana_htlc` SBF/BPF program, PDA escrow + SPL Token transfer)
  - **TRU HTLC Script:** Canonical 103-byte `OP_IF` / `OP_HASH160` / `OP_ELSE` / `OP_CHECKLOCKTIMEVERIFY` script.
- **Key Management & Vault:** Multi-account BIP-39 / BIP-32 (`m/44'/5526101'/{index}'/0/0` for TRU matching TRU Core `0x00545255`, `m/44'/60'/0'/0/{index}` for Base) and SLIP-0010 Ed25519 (`m/44'/501'/{index}'/0'` for Solana), stored in an AES-256-GCM `TRUSWAP\x07` vault with Linux TPM 2.0 (`.vault.tpm2`), Windows DPAPI `CryptProtectData` (`.vault.dpapi`), `AndroidKeyStore` (`.vault.keystore`, Android 8.0+ / API 26+), or host-bound Argon2id (`.vault.hwseal`) master key sealing.
- **Interfaces:**
  - `/` — Multi-chain Wallet, Swap Order Entry, Live Orderbook, and Autonomous Swap Tracker
  - `/explorer` — Built-in TRU Blockchain Explorer & Relay Monitor (`--relay`)
  - `/docs` — Embedded Technical Manual

## Supported Networks & Contracts

| Chain / Network | Chain ID | Asset / USDC Contract or Mint | HTLC Contract / Program |
| --- | --- | --- | --- |
| **TRU Mainnet** | UTXO | Native coin (prefix `T`) | 103-byte `OP_CLTV` script |
| **Base Mainnet** | `8453` | `0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913` | `0x4D493a165A1d002a521BD1FC77c4088C785Daf8e` |
| **Base Sepolia (Testnet)** | `84532` | `0x036CbD53842c5426634e7929541eC2318f3dCF7e` | `0xdEfC528f26aD607ed65CcF24149CA72FA074b6a4` |
| **Solana Mainnet-Beta** | `101` | `EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v` | `Ei25k7xHyc21E5XffxvHpiJHNdwaiXF4TEpnVZv6EjKt` |
| **Solana Devnet (Testnet)** | `103` | `4zMMC9srt5Ri5X14GAgXhaHii3GnPAEERYPJgZJDncDU` | `Ei25k7xHyc21E5XffxvHpiJHNdwaiXF4TEpnVZv6EjKt` |

## Quick Start (Prebuilt Release or Source)

**From a Prebuilt Release Archive:**

```bash
# Linux (x86_64 / ARM64): extract archive, then launch
./run.sh          # or ./truswap --mainnet
```

```bat
:: Windows x64: extract archive, then double-click run.bat or run from CMD/PowerShell
run.bat           :: forwards CLI args (e.g. run.bat --testnet)
truswap.exe --help
```

**From Source:**

```bash
# Build release binary
cargo build --release --locked --bin truswap

# Run local wallet & swap node (Mainnet)
./target/release/truswap

# Run on testnets (Base Sepolia + Solana Devnet using ./data-testnet; TRU stays on Mainnet)
./target/release/truswap --testnet

# Run standalone public orderbook relay & explorer node
./target/release/truswap --relay --highload --relay-bind 127.0.0.1:8899
```

> **First-Time Browser Login (`?init_token=`):** Spoofable `Sec-Fetch` auto-login is disabled. Always open the single-use `http://127.0.0.1:8899/?init_token=<launch_token>` URL printed in the TUI header / stdout when launching Desktop TRUSWAP so the browser receives its scoped `HttpOnly` `truswap_auth` session cookie. (Note: `truswap` does not read `.env` automatically — run `set -a; source .env; set +a` before starting if using custom env overrides.)

### Key CLI Flags & Environment Variables

| Option / Env | Description |
| --- | --- |
| `--mainnet` / `--testnet` (`TRUSWAP_TESTNET`) | Select mainnet (`8453`/`101`, `./data`) or testnet (`84532`/`103`, `./data-testnet`). |
| `--relay` / `--truswap-relay` (`TRUSWAP_RELAY`) | Run stateless WSS orderbook relay + read-only `/explorer` UI and raise Linux `RLIMIT_NOFILE` to `1,048,576`. |
| `--standard` (`--blazing`) | Relay-only watcher preset: `5 s` HTTP balance polling, max `5,000` clients (default; ignored by client nodes). |
| `--highload` (`--ultrablazing`) | Relay-only watcher preset: upstream WSS subscriptions/sweeps, max `100,000` clients (`--ultrablazing` is a legacy alias). |
| `--mode <standard\|highload>` (`RELAY_MODE`) | Explicit relay watcher profile (`blazing`/`ultrablazing` aliases accepted). |
| `--bind`, `--relay-bind` (`BIND_ADDR`) | Override HTTP/WS bind address (default `127.0.0.1:8899`). |
| `--relay-url`, `--relay-node` (`TRUSWAP_RELAY_NODE`, `RELAY_NODE_URL`) | Override upstream relay WSS URL (default `wss://tru.powgrid.xyz/orderbook`). |
| `--max-clients`, `--min-eth-gas` | Override relay max WebSocket clients and minimum ETH balance check threshold. |
| `--base-rpc`, `--base-wss`, `--base-htlc`/`--htlc`, `--base-usdc`/`--usdc` | Override Base endpoints/contracts (`BASE_RPC_URL`, `BASE_WSS_URL`, `BASE_HTLC_CONTRACT`, `BASE_USDC_CONTRACT`). |
| `--solana-rpc`, `--solana-htlc`, `--solana-usdc` | Override Solana endpoint/program/mint (`SOLANA_RPC_URL`, `SOLANA_HTLC_PROGRAM_ID`, `SOLANA_USDC_MINT`, plus `SOLANA_COMMITMENT` / `SOLANA_PRIORITY_FEE_MICROLAMPORTS`). |
| `--data-dir`, `--resync`, `--tru-seeds` | Override state directory (`DATA_DIR`), force chain resync (`RESYNC`), or set TRU P2P seeds (`TRU_SEEDS`). |
| `TRUSWAP_TRUST_PRIVATE_PROXY`, `TRUSWAP_TRUST_CF_HEADER` | Trust `X-Forwarded-For` (private/loopback reverse proxy) or `CF-Connecting-IP` (Cloudflare) in `--relay` mode. |
| `TRUSWAP_VAULT_PASSWORD`, `TRUSWAP_STRICT_HARDWARE`, `RUST_LOG` | Explicit vault Argon2id password override, require TPM 2.0/DPAPI hardware sealing (`1`), or configure logging verbosity. |
| `-h`/`--help`, `-V`/`--version` | Print CLI usage or version (`unknown` options fail fast with exit code `1`). |

## Android & Contracts

- **Android APK (Android 8.0+ / API 26+, `allowBackup="false"`):** Built natively with `cargo-apk` via [`build_apk.sh`](build_apk.sh) (requires `ANDROID_HOME`, `ANDROID_NDK_ROOT`, keystore alias `TRUSWAP_KEY_ALIAS` defaulting to `truswap-release`, `TRUSWAP_KEYSTORE_PATH`, `TRUSWAP_KEYSTORE_PASSWORD`, and optional `TRUSWAP_KEY_PASSWORD`).
- **Smart Contracts:** EVM source in `contracts/BaseHTLC.sol`; Solana native program and unit tests in `contracts/solana_htlc/`.

## Verification

```bash
# Run core library and integration tests
cargo test --lib --locked
cargo test --tests --locked

# Run Solana HTLC program tests
cargo test --manifest-path contracts/solana_htlc/Cargo.toml --locked
```

## License

MIT
