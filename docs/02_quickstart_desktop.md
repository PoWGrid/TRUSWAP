# 2. Desktop Quick Start

## Building from Source

Build the release binary with locked dependency versions matching `Cargo.toml` (`v1.3.0`):

```bash
cargo build --release --locked
```

Run tests across the crate:

```bash
cargo test --locked -- --test-threads=4
```

## Runtime Flags & Environment Variables

| Option / Variable | Behavior |
| --- | --- |
| *(default)* | Launches local UI/API server (`127.0.0.1:8899`, auto-probing `port + 1..=10` on `AddrInUse` in non-relay mode) against TRU Mainnet, Base Mainnet (`8453`), and Solana Mainnet (`101`) using `./data`. Also runnable via `./run.sh` (Linux) or `run.bat` (Windows), both forwarding CLI flags; pass `--help` or `--version` for usage/version, and note unrecognized CLI options and non-numeric `--max-clients` / `--min-eth-gas` values fail fast (`exit 1`). Source builds on unsupported desktop OSes (e.g. macOS, which has no hardware keystore sealer or prebuilt bundle in `v1.3.0`) require `TRUSWAP_VAULT_PASSWORD`. |
| `--mainnet` | Explicitly selects Mainnet endpoints and contracts across TRU, Base (`8453`), and Solana (`101`) with `./data`. |
| `--relay` / `--truswap-relay` (`TRUSWAP_RELAY`) | Starts public orderbook relay + read-only `/explorer` UI (`data-relay="true"`) and raises Linux `RLIMIT_NOFILE` to `1,048,576` (`tune_kernel_limits`). |
| `--standard` / `--blazing` | On `--relay` servers, sets `max_relay_clients = 5,000` and runs chain watchers in 5-second HTTP polling mode (`--blazing` is a legacy alias; ignored by client nodes). |
| `--highload` / `--ultrablazing` | On `--relay` servers, elevates `max_relay_clients` to `100,000` and enables persistent WSS streaming on upstream Base/Solana chain watchers (`--ultrablazing` is a legacy alias). |
| `--mode <mode>` (`RELAY_MODE`) | Explicitly sets relay watcher profile to `standard` (or `blazing`) vs `highload` (or `ultrablazing`). |
| `--relay-bind` / `--bind <addr>` (`BIND_ADDR`) | Overrides the HTTP/WS listen socket address (default `127.0.0.1:8899`; desktop mode refuses non-loopback `--bind` unless `--relay` is enabled). |
| `--relay-node` / `--relay-url <url>` (`TRUSWAP_RELAY_NODE`, `RELAY_NODE_URL`) | Overrides the upstream relay WebSocket URL (default `wss://tru.powgrid.xyz/orderbook`). |
| `--data-dir <path>` (`DATA_DIR`) | Sets the encrypted vault, `tru.dat`, and `peers.dat` directory (default `./data`). |
| `--tru-seeds <csv>` (`TRU_SEEDS`) | Comma-separated list of TRU P2P bootstrap `ip:port` seeds. |
| `--resync` (`RESYNC`) | Forces TRU blockchain resynchronization from genesis on boot. |
| `--max-clients <n>`, `--min-eth-gas <eth>` | Tunes maximum concurrent relay clients (`5,000`/`100,000` default) and minimum ETH gas floor (`0.0001` default). |
| `--base-rpc`, `--base-wss`, `--base-htlc`/`--htlc`, `--base-usdc`/`--usdc` | Overrides Base EVM JSON-RPC/WSS URLs and HTLC/USDC contract addresses (env: `BASE_RPC_URL`, `BASE_WSS_URL`, `BASE_HTLC_CONTRACT`, `BASE_USDC_CONTRACT`). |
| `--solana-rpc`, `--solana-htlc`, `--solana-usdc` | Overrides Solana JSON-RPC URL, HTLC Program ID, and USDC mint (env: `SOLANA_RPC_URL`, `SOLANA_HTLC_PROGRAM_ID`, `SOLANA_USDC_MINT`), plus `SOLANA_COMMITMENT` (`finalized` / `confirmed`) and `SOLANA_PRIORITY_FEE_MICROLAMPORTS`. |
| `TRUSWAP_TRUST_PRIVATE_PROXY`, `TRUSWAP_TRUST_CF_HEADER` | Relay-only IP extraction toggles (`1`/`true`) to trust `X-Forwarded-For` from private/loopback reverse proxies or `CF-Connecting-IP` behind Cloudflare (`src/relay/server/ws_ip.rs`). |
| `RUST_LOG` | Configures structured tracing log verbosity (default filter: `info`, e.g. `RUST_LOG=info,truswap=debug`). |
| `TRUSWAP_VAULT_PASSWORD` | Supplies an explicit password for Argon2id vault master key derivation; evaluated first in `load_or_seal_key`, overriding hardware sealing and `TRUSWAP_STRICT_HARDWARE=1`. |
| `TRUSWAP_STRICT_HARDWARE=1` | Disables `.vault.hwseal` software fallback on create and unseal (when `TRUSWAP_VAULT_PASSWORD` is unset); startup fails if platform hardware sealing (Linux TPM 2.0 `/dev/tpmrm0`, Windows DPAPI) cannot complete. |

Production builds enforce `#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]` in `src/lib.rs`, blocking unguarded `.unwrap()` / `.expect()` panics across non-test code paths.

## Accessing Local Interfaces

Once started, open the single-use authenticated URL shown in the interactive TUI header (or printed directly to stdout in non-TTY/headless runs, `http://127.0.0.1:8899/?init_token=<launch_token>`, replacing the host/port if overridden via `--bind` / `BIND_ADDR`):

- **Wallet & Swap UI:** `http://127.0.0.1:8899/?init_token=<launch_token>`
- **Blockchain Explorer:** `http://127.0.0.1:8899/explorer` (public read-only view)
- **Technical Manual:** `http://127.0.0.1:8899/docs`

### Localhost Authentication Behavior

Protected `GET` and `POST` `/api/*` endpoints (`require_auth`, including `POST /explorer/api/broadcast`) require a valid session token. TRUSWAP provisions or checks tokens strictly through explicit mechanisms (`src/api/routes/auth.rs`):

1. **Ephemeral Launch Token (`/?init_token=...`):** Displayed in the local TUI header (and printed to stdout when non-TTY at daemon startup), verified in constant time, atomically invalidated on first use via `AtomicBool::compare_exchange`, and exchanged for a scoped `truswap_auth=...; HttpOnly; SameSite=Strict; Path=/` cookie on `/`. Spoofable `Sec-Fetch-*` headers never auto-provision credentials, and `/explorer` / `/docs` never embed or mint session tokens.
2. **Header, Cookie & Query Authentication:** CLI tools or local scripts must pass `X-Session-Token: <token>`, `Authorization: Bearer <token>`, `?token=<token>`, or a `truswap_auth` cookie.
3. **WebSocket Authentication (`/ws`):** Browser UI authenticates `/ws` via the `HttpOnly` `truswap_auth` cookie and/or first-frame `{"action":"auth","token":...}`; API/CLI clients may also pass `?token=<token>` or inline `"token"` on protected actions.

## Headless Service / Relay Operation

When deploying a relay node on Linux (`systemd`), pass `--relay` (and add `--highload` / `--ultrablazing` for `100,000` max clients and WSS upstream chain monitors instead of `5,000` max clients + 5s polling). `tune_kernel_limits()` elevates Linux `RLIMIT_NOFILE` up to `1,048,576` for every `--relay` launch, so ensure the service unit permits raising open file limits (`LimitNOFILE=1048576`). If Linux TPM 2.0 sealing is desired on a desktop or server host, add the runtime user to the `tss` group so `/dev/tpmrm0` is writable.
