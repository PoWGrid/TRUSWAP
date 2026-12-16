# 1. Architecture & Networks

TRUSWAP `v1.3.0` is structured as a single Rust library crate (`crate-type = ["cdylib", "rlib"]`) compiled into both standalone desktop executables (`truswap`) and the Android native library (`libtruswap.so`).

## Runtime Modes

1. **Standard Wallet & Swap Node (Desktop / Android):** Runs the local Axum HTTP/WebSocket server (default bind `127.0.0.1:8899`), manages the encrypted multi-chain vault, synchronizes headers and UTXOs over TRU P2P (`21833`), tracks Base and Solana HTLC states via JSON-RPC, and connects to the relay orderbook over WSS.
2. **Relay & Explorer Mode (`--relay`):** Hosts the public relay orderbook WebSocket server and read-only TRU Blockchain Explorer (`body[data-relay="true"]`) on a dedicated router (`create_relay_router` in `src/relay/server/mod.rs`, without `/`, `/docs`, `/ws`, `/api/vault/*`, `/explorer/api/address/:address/utxos`, or broadcast routes). Navigation elements for wallet/market trading (`#header-swap-market-btn`, `.swap-market-btn`, `#footer-book-dot`, `#footer-book-link`, `#mobile-bottom-nav`) are hidden via `apply_relay_explorer_overrides`.

## Settlement Networks

TRUSWAP connects directly to production settlement networks across all supported chains:

- **TRU Mainnet:** UTXO network (P2P port `21833`, wire magic `0xec7c8fb9`, P2PKH prefix `T`).
- **Base Mainnet:** EVM Layer-2 (`Chain ID 8453`).
- **Solana Mainnet-Beta:** SPL Layer-1 (`Chain ID 101`).
- **Relay Orderbook:** Default relay endpoint is `wss://tru.powgrid.xyz/orderbook`. Orders carry explicit `chain` (`"base"` or `"solana"`) metadata to prevent cross-network mismatches.

## Supported Swap Directions

| Order Side (`RelayOrderSide`) | Maker Deposits | Taker Deposits | Supported Counter-Chains |
| --- | --- | --- | --- |
| `SELL_TRU` | TRU (`OP_CLTV` HTLC) | USDC (`BaseHTLC` or `solana_htlc`) | Base, Solana |
| `BUY_TRU` | USDC (`BaseHTLC` or `solana_htlc`) | TRU (`OP_CLTV` HTLC) | Base, Solana |

## Local Server Surface (`src/api/routes/router.rs`)

HTTP traffic is partitioned into public read-only/asset routes and token-authenticated routes:

- **Public UI & Read Routes:** `/`, `/explorer`, `/explorer/`, `/docs`, `/favicon.ico`, `/explorer/favicon.ico`, `/css/*`, `/js/*`, `/explorer/css/*`, `/explorer/js/*`, discrete `/images/tru-icon-{48,128}.{avif,webp,png}` assets (`TRU_ICON_ASSETS`), `/api/ping`, `/api/startup_status`, `/api/orderbook`, `/api/mempool`, `/api/blocks`, `/api/transactions`, `/api/block/:query`, `/api/tx/:txid`, `/api/explorer/{stats,search}`, and read-only `/explorer/api/` `GET` endpoints (`/explorer/api/{stats,explorer/stats,search,explorer/search,blocks,transactions,block/:query,tx/:txid,mempool,address/:address/utxos}`).
- **Protected Routes (`require_auth` middleware):**
  - Vault & Multi-Account: `/api/vault/status`, `/api/vault/estimate-fee`, `/api/vault/base-gas-estimate`, `/api/vault/withdraw`, `/api/vault/withdraw-base`, `/api/vault/withdraw-solana`, `/api/vault/withdraw-pending-base`, `/api/vault/withdraw-pending-solana`, `/api/vault/export`, `/api/vault/secure_flag`, `/api/vault/accounts`, `/api/vault/accounts/create`, `/api/vault/accounts/switch`, `/api/vault/accounts/delete`, `/api/vault/accounts/rename`, `/api/vault/import_seed`, and `/api/vault/derive_preview`.
  - Swaps & Orderbook: `/api/swaps/ledger`, `/api/swap/secret`, `/api/swap/base-status`, `/api/swap/abort`, `/api/swap/release`, and `/api/orderbook/` mutating actions (`create`, `import`, `cancel`, `match`, `take`).
  - Broadcast & Utilities: `POST /api/broadcast`, `POST /explorer/api/broadcast`, `/api/automation/logs`, and `/api/open_browser`.
- **WebSocket (`/ws`):** Permits absent `Origin` (native clients) while validating non-empty `Origin` headers against the bound host (`is_allowed_origin`), configures `65,536`-byte max frame size (`131,072`-byte Axum message cap; inbound `Message::Text` frames exceeding `65,536` bytes are dropped in `handle_socket`), and allows unauthenticated connections read-only snapshot/`ping`/`req_orderbook`/`req_mempool` messages while gating private vault/trade actions behind `truswap_auth` cookie, `?token=`, first-frame `{"action":"auth","token":...}`, or inline `"token"`.
