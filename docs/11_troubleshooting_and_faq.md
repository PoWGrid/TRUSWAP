# 11. Troubleshooting & FAQ

## Network & RPC Connectivity

**Which networks does TRUSWAP connect to?**
TRUSWAP connects to **TRU Mainnet** (`P2PKH` prefix `T`, TCP port `21833`), **Base Mainnet** (`Chain ID 8453`), and **Solana Mainnet-Beta** (`Chain ID 101`), while routing orderbook messages over `wss://tru.powgrid.xyz/orderbook`.

**Why do Base or Solana calls log HTTP `429` or failover messages?**
Public JSON-RPC endpoints enforce rate limits (`HTTP 429` / JSON-RPC `-32005`). On Base, `BASE_MAINNET_FALLBACK_RPCS` (`src/config/networks.rs`) and `EvmSigner::MAINNET_FALLBACK_RPCS` (`src/chains/evm/signer/mod.rs`) both include all six endpoints (`https://mainnet.base.org`, `https://base-rpc.publicnode.com`, `https://1rpc.io/base`, `https://base.llamarpc.com`, `https://base.meowrpc.com`, and `https://base.drpc.org`), failing over immediately across endpoints on throttling or transient errors. On Solana, `SOLANA_MAINNET_FALLBACK_RPCS` fails over across `https://api.mainnet-beta.solana.com`, `https://solana-rpc.publicnode.com`, `https://api.mainnet.solana.com`, and `https://solana.publicnode.com`, honoring numeric HTTP `429` `Retry-After` headers clamped to `500 ms`–`10,000 ms` and falling back to exponential backoff (`1,000 ms`, `2,000 ms`, `4,000 ms`, capped at `6,000 ms`) when `Retry-After` is absent or on `-32005` (`350 ms * (attempt + 1)` for non-rate-limit transient errors).

**Why does Solana retain `0.00089 SOL` when transferring native SOL?**
TRUSWAP preserves a `890,880`-lamport (`0.00089 SOL`) rent-exemption floor (`src/chains/solana/`) so the account stays live and rent-exempt for signing subsequent HTLC claim or refund transactions.

## Swap Recovery & Stalled Peers

**What happens if a counterparty goes offline before any transaction is broadcast?**
The swap engine (`should_expire_step2_handshake` in `src/swap/engine/refund.rs`) clears idle matched `step == 2` handshakes locally after `600 s` (extending to `1,800 s` when an on-chain counterparty lock or local counter-chain hint is present, or expiring once `timelock` elapses). You can also abort an unmatched or pre-lock swap explicitly through `POST /api/swap/abort`, whereas swaps at `step >= 2` with active or unverified on-chain/mempool locks fail closed to prevent stranding funds.

**What happens if funds are already locked on-chain and the counterparty stops responding?**
Wait until the HTLC `timelock` expires on-chain (block/slot timestamp on Base/Solana, or median-time-past `mtp >= timelock` on TRU), then the autonomous sweeper or manual refund path executes the unilateral refund (`BaseHTLC` `refund` on Base, `RefundSwap` `0x02` on Solana, or `OP_CHECKLOCKTIMEVERIFY` spend on TRU). Funds return directly to your wallet address.

**What if a USDC claim or refund reverts because the recipient token account is frozen?**
On Base, `BaseHTLC` credits `pendingWithdrawals`; recover via `POST /api/vault/withdraw-pending-base`. On Solana, `solana_htlc` transitions escrow to `PendingWithdrawal`; `POST /api/vault/withdraw-pending-solana` invokes `WithdrawPending` (`0x04`) for swaps whose authorized on-chain pending withdrawal owner (`receiver` on claim freeze or `sender` on refund freeze via `get_pending_withdrawal_info`) matches an account in your vault.

## Vault, Hardware Keys & Localhost Access

**Linux logs `TPM 2.0 detected on machine, but /dev/tpmrm0 access denied`. How do I fix it?**
Add the runtime OS user to the `tss` group so `/dev/tpmrm0` is accessible, or leave `TRUSWAP_STRICT_HARDWARE` unset so the node seals `.vault.hwseal` with Argon2id host binding instead.

**Vault startup aborts with `Existing TPM 2.0/Windows DPAPI sealed key ... could not be unsealed`, `Hardware authentication failed`, or `Existing encrypted vault ... could not be unlocked`.**
TRUSWAP intentionally refuses silent key regeneration or destructive resets when an existing `.vault.dpapi` (Windows DPAPI), `.vault.tpm2` (Linux TPM 2.0), `.vault.hwseal` (Argon2id host-fingerprint seal), or encrypted `vault.dat` container cannot be unlocked. Check `/dev/tpmrm0` permissions (`tss` group) or `TRUSWAP_VAULT_PASSWORD`, and restore the wallet on a new machine or OS installation using your 12- or 24-word BIP-39 mnemonic.

**Can an Android vault be transferred using `adb backup`?**
No. Although `AndroidManifest.xml` explicitly disables backups via `android:allowBackup="false"` (`build_apk.sh`), `AndroidKeyStore` keys (`truswap_hw_master_key`) are non-exportable and bound to the device keystore installation so copied `.vault.keystore` / `vault.dat` files cannot be unsealed elsewhere. Always restore from your 12- or 24-word BIP-39 seed phrase.

**Local `curl` requests to protected `/api/vault/` endpoints return `401 Unauthorized`.**
Every protected API route requires authentication via `X-Session-Token`, `Authorization: Bearer <token>`, `?token=<token>`, or a valid `truswap_auth` cookie. On Desktop, initial browser access to `/` presents the single-use `?init_token=<launch_token>` printed by the node at startup (which sets the `HttpOnly` `truswap_auth` cookie); on Android, the native WebView launcher supplies `?init_token=<launch_token>` automatically and retains `truswap_auth` across Activity restarts. Public `/explorer` and `/docs` routes never provision session credentials.

**When should I pass `--standard` (`--blazing`) vs `--highload` (`--ultrablazing`)?**
`RelayMode` applies only to `--relay` servers: `--standard` (alias `--blazing`) monitors Base/Solana balances via `5 s` HTTP polling and caps `max_relay_clients` at `5,000`, whereas `--highload` (alias `--ultrablazing`) enables upstream WSS subscriptions/sweeps and raises `max_relay_clients` to `100,000`. Desktop and mobile client nodes always maintain a persistent WebSocket connection to the relay (`RelayClient::start_background`) without `5 s` orderbook polling, and `--relay` raises Linux `RLIMIT_NOFILE` to `1,048,576` unconditionally in both relay modes.
