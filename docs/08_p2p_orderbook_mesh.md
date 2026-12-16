# 8. P2P Orderbook Mesh

TRUSWAP coordinates open bids/asks and swap matching signals through a stateless relay WebSocket orderbook while validating all HTLC state independently on-chain.

## Relay Endpoint & Sync Profiles

- **Default Relay Endpoint:** `wss://tru.powgrid.xyz/orderbook`
- **Desktop/Mobile Clients (`RelayClient`):** Client nodes ignore `RelayMode` and always keep a persistent WebSocket subscription to the relay orderbook (`src/relay/client/worker.rs`), connecting with RFC 8305 Happy Eyeballs dual-stack IPv6/IPv4 staggered racing (`src/relay/ws_connect.rs`) so broken or blackholed IPv6 routes fail over to IPv4 automatically.
- **Relay `--standard` / `--blazing` Profile:** Configures `--relay` servers with `max_relay_clients = 5,000` and runs the relay's upstream Base/Solana verification watchers in `5`-second HTTP polling mode (`--blazing` is a legacy alias).
- **Relay `--highload` / `--ultrablazing` Profile:** Elevates `--relay` server `max_relay_clients` to `100,000` and enables persistent upstream WebSocket streaming on Base/Solana watchers (`--ultrablazing` is a legacy alias). On Linux, `tune_kernel_limits()` raises `RLIMIT_NOFILE` up to `1,048,576` unconditionally whenever `--relay` launches (`src/relay/mod.rs`).

## WebSocket Client Protocol (`src/relay/protocol.rs`)

Client messages serialize using adjacently tagged JSON (`#[serde(tag = "action", content = "payload")]`):

```json
{
  "action": "SubmitOrder",
  "payload": {
    "order_id": "a1b2c3d4-0001-4000-8000-000000000001",
    "side": "SELL_TRU",
    "amount_tru": 100.0,
    "amount_usdc": 10.0,
    "hash160_hex": "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678",
    "timelock": 1760000000,
    "maker_tru_address": "T...",
    "maker_tru_pubkey": "02...",
    "maker_base_address": "0x...",
    "chain": "base",
    "signature_base": "0x...",
    "signature_tru": "..."
  }
}
```

| `action` Variant | Purpose | Key Fields |
| --- | --- | --- |
| `SubmitOrder` | Publish signed maker order to orderbook | `order_id`, `side` (`"SELL_TRU"` / `"BUY_TRU"`), `chain` (`"base"` / `"solana"`), `amount_tru`, `amount_usdc`, `hash160_hex`, `timelock`, `maker_tru_address`, `maker_tru_pubkey`, `maker_base_address` / `maker_solana_address`, `created_at` (optional), chain & TRU signatures |
| `TakeOrder` | Signal taker intent against an open maker order | `order_id`, `chain`, `taker_tru_address`, `taker_tru_pubkey`, `taker_base_address` / `taker_solana_address`, `signature_base` / `signature_solana` / `signature_tru` |
| `CancelOrder` | Remove active open order prior to lock | `order_id`, `chain`, `maker_base_address`, `maker_solana_address`, `maker_tru_address` (optional), signatures (`signature_base`, `signature_solana`, `signature_tru`) |
| `UpsertSwapBackup` | Store/update client-encrypted `SwapRecord` backup on relay | `owner_address`, `record_id`, `updated_at`, `terminal`, `ciphertext_b64`, `nonce_b64`, `domain`, `signature_tru` |
| `FetchSwapBackups` | Query encrypted `SwapRecord` backups owned by TRU address | `owner_address`, `timestamp`, `domain`, `signature_tru` |
| `Ping` / `Heartbeat` | Keep-alive (`{"action":"Ping"}`, no payload) and signed maker liveness updates | Optional signed maker addresses (`maker_base_address`, `maker_solana_address`, `maker_tru_address`) & `timestamp` |

## E2EE Zero-Trust Swap Backup Sync (`src/wallet/keystore/backup.rs`, `src/relay/state/backups.rs`)

TRUSWAP automatically mirrors encrypted per-swap recovery records (`BackupSwapPayloadV1`) to the relay so users can recover in-progress swaps cleanly from their mnemonic after reinstalling or switching devices:

- **Client-Side Derivation & AEAD:** `derive_backup_keys` derives separate encryption (`TRUSWAP_BACKUP_AEAD_KEY_V1`) and tag (`TRUSWAP_BACKUP_TAG_KEY_V1`) subkeys via HMAC-SHA256 from each account's TRU private key, relay domain, and compressed pubkey. Records are stored under an unlinkable 32-hex blinded slot `record_id` and encrypted with Deflate + AES-256-GCM (`AAD = "TRUSWAP_BACKUP_V1|<owner>|<record_id>|<domain>"`), preserving secrets, timelocks, `counterparty_pubkey`, and counter-chain lock hints without exposing plaintext to the relay.
- **Sliding-Window Pacing & Rate Caps:** Client sync (`src/relay/client/sync_backups.rs`) sends at most `MAX_BACKUPS_PER_SYNC_BATCH = 8` updates per tick and caps sends at `MAX_BACKUPS_PER_WINDOW = 24` per `11 s` sliding window, staying under relay limits (`32` upserts/`10 s` per owner, `64` per IP; `16`/`32` for fetches, with non-loopback IPv6 normalized to `/64`).
- **Relay Retention & Persistence (`swap_backups.dat`):** The relay debounces encrypted backup persistence (`10,000 ms`) to `swap_backups.dat` and retains active swap backups for `60` days (`ACTIVE_BACKUP_TTL_SECS`) and terminal swaps for `14` days (`TERMINAL_BACKUP_TTL_SECS`), bounded globally (`MAX_BACKUP_OWNERS = 25,000` `(owner_norm, domain)` pairs, `MAX_BACKUPS_PER_OWNER = 256`, `MAX_TOTAL_BACKUP_ENTRIES = 50,000`, `MAX_BACKUP_CIPHERTEXT_B64_LEN = 4,096`).

## Relay vs Node UI Separation

When started with `--relay`, `serve_relay_explorer` (`src/relay/server/explorer.rs`, wrapping `apply_relay_explorer_overrides` in `src/api/routes/assets.rs`) adapts the explorer UI:

- Adds `<body data-relay="true">` and hides client wallet/trading navigation elements (`#header-swap-market-btn`, `.swap-market-btn`, `#footer-book-dot`, `#footer-book-link`, `#mobile-bottom-nav`).
- `create_relay_router` (`src/relay/server/mod.rs`) exposes `/orderbook`, health checks (`/orderbook/health`, `/health`), `/explorer*` endpoints (`/explorer/api/{stats,explorer/stats,search,explorer/search,blocks,chain/blocks,transactions,block/:query,tx/:txid,mempool}`), and `/api/{explorer/stats,explorer/search,blocks,chain/blocks,transactions,block/:query,tx/:txid,mempool}`, without `/`, `/docs`, `/ws`, local wallet keystores, `/explorer/api/address/:address/utxos`, or broadcast routes.

## Relay Anti-Griefing & Connection Limits (`src/relay/protection.rs`)

- **Per-IP Concurrency & Cooldown Caps:** Enforces `MAX_CONCURRENT_PER_IP = 64` simultaneous WebSocket connections for non-loopback peers (`MAX_CONCURRENT_LOOPBACK_IP = 256` on loopback) and a `16,384`-byte frame cap. `SUBMISSION_COOLDOWN_MILLIS` (`500 ms`) throttles per verified maker spending wallet address, while `TAKE_COOLDOWN_MILLIS` (`500 ms`) throttles both taker wallet addresses and normalized non-loopback client IPs.
- **Reverse Proxy IP Extraction (`src/relay/server/ws_ip.rs`):** When running `--relay` behind a reverse proxy on loopback/RFC1918 subnets or Cloudflare, set `TRUSWAP_TRUST_PRIVATE_PROXY=1` (trusts `X-Forwarded-For` from private/loopback proxy peers) or `TRUSWAP_TRUST_CF_HEADER=1` (`CF-Connecting-IP`) so per-IP rate limits and cooldowns isolate real clients rather than throttling the proxy IP.
- **IP-Level Abandonment Penalties (`src/relay/state/matching/reap.rs`):** Rotating pubkeys from the same non-loopback IP cannot bypass reservation-griefing penalties; reaching abandoned unmatched reservations within a 1-hour window (`>= 2` BuyTRU / `>= 3` SellTRU) triggers progressive IP cooldowns (up to `8x` base penalty duration).

## Local Orderbook REST APIs

| Route | Method | Description |
| --- | --- | --- |
| `/api/orderbook` | `GET` | Public snapshot of visible orders |
| `/api/orderbook/create` | `POST` | Submit new swap order (`require_auth`) |
| `/api/orderbook/take` | `POST` | Accept an open order (`require_auth`) |
| `/api/orderbook/cancel` | `POST` | Cancel own order (`require_auth`) |
| `/api/orderbook/import` | `POST` | Import external order payload (`require_auth`) |
| `/api/orderbook/match` | `POST` | Trigger local swap state binding (`require_auth`) |
