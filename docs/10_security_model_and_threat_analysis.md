# 10. Security & Threat Model

## Threat Scope

TRUSWAP assumes the user executes the daemon on a localhost-only endpoint while browsing untrusted origins and interacting with untrusted P2P peers, public RPC providers, and orderbook relays. The daemon must protect locally held private keys and block cross-site request forgery (CSRF), DNS rebinding, and Cross-Site WebSocket Hijacking (CSWSH) from malicious browser tabs.

## HTTP Localhost & API Authentication (`src/api/routes/auth.rs`, `router.rs`)

All state-mutating and sensitive routes (`require_auth`) reject unauthenticated calls with `401 Unauthorized` unless validated in constant time (`subtle::ConstantTimeEq`) against the runtime `session_token` via one of:

- `X-Session-Token` header
- `Authorization: Bearer <token>` header
- `?token=` query parameter
- `truswap_auth=<token>` cookie (`HttpOnly; SameSite=Strict; Path=/`)

### Direct Browser Navigation Verification

All HTTP router traffic also passes `require_loopback_host`, which rejects non-loopback `Host` headers (with `403 Forbidden`) to block DNS rebinding attacks. Only the primary Wallet UI (`/`) provisions or embeds `session_token` (or the `truswap_auth` cookie), and ONLY if one of the following holds:

1. Request already presents a valid `session_token` (header, `truswap_auth` cookie, or `?token=` via `verify_token_from_request`).
2. Request carries a valid ephemeral single-use `?init_token=` (consumed atomically via `AtomicBool::compare_exchange` in `try_consume_launch_token` so URL replay from browser history fails).

Spoofable `Sec-Fetch-*` header auto-login (`is_direct_local_navigation`) is permanently disabled on both Desktop and Android, and public `/explorer` and `/docs` routes never embed or provision session credentials.

### CORS, Body & Timeout Limits (`src/api/routes/router.rs`)

- **CORS AllowOrigin Predicate:** Permits only `http://` or `https://` loopback origins (`127.0.0.1`, `localhost`, `::1`) matching the server bound port with zero embedded credentials.
- **Request Caps & Sensitive No-Store Headers:** Enforces a `DefaultBodyLimit` of `2 MB` and `30`-second `TimeoutLayer`; `/api/vault/export` explicitly returns `Cache-Control: no-store, no-cache, must-revalidate` and `Pragma: no-cache` so exported key payloads are never cached.

## Content Security Policy & Header Hardening (`src/api/routes/security_headers.rs`)

All HTML responses (`/`, `/explorer`, `/docs`) run through `apply_html_security_headers`, emitting `X-Frame-Options: DENY`, `X-Content-Type-Options: nosniff`, `Referrer-Policy: no-referrer`, `Cross-Origin-Resource-Policy: same-origin`, `Cross-Origin-Opener-Policy: same-origin-allow-popups`, and `Cache-Control: no-cache, no-store, must-revalidate, max-age=0`:

| Surface | Script Policy | Additional Response Headers |
| --- | --- | --- |
| `/explorer`, `/docs` | `script-src 'nonce-<128-bit-OsRng>' 'strict-dynamic' 'report-sample'`, `connect-src 'self'`, `object-src 'none'`, zero inline JS DOM event handlers | `frame-ancestors 'none'`, `base-uri 'none'`, `form-action 'self'`, `Permissions-Policy: camera=(), geolocation=(), microphone=(), payment=(), usb=()` |
| `/` (Wallet UI) | `script-src 'self' 'unsafe-inline'`, `connect-src 'self' ws: wss:`, `object-src 'none'`, `frame-ancestors 'none'`, `base-uri 'none'`, `form-action 'self'` | `Permissions-Policy: camera=(self), geolocation=(), microphone=(), payment=(), usb=()` |

<div class="doc-alert doc-alert-info">
<div class="doc-alert-title">Nonce Randomness</div>
CSP script nonces for `/explorer` and `/docs` are generated per HTTP response using `16` random bytes from `rand::rngs::OsRng` encoded as Base64.
</div>

## WebSocket CSWSH & Frame Controls (`src/api/websocket/mod.rs`)

- **Origin Enforcement:** Native/direct requests without an `Origin` header are permitted, whereas any non-empty `Origin` header must match `is_allowed_origin(origin, host)` (loopback/local host + matching port); unauthorized origins are rejected with `403 Forbidden`. Unauthenticated upgrades receive only a limited snapshot plus `"ping"`, `"req_orderbook"`, and `"req_mempool"` until authenticated.
- **Size Limits:** Axum enforces `65,536`-byte max frame size and `131,072`-byte max message size, while `handle_socket` drops any incoming `Message::Text` frame above `MAX_API_WS_FRAME_BYTES = 65,536` bytes.

## Outbound URL Whitelist (`/api/open_browser`)

`handle_open_url_request` validates URLs via `sanitize_external_browser_url` (`<= 2,048` bytes) and `reqwest::Url::parse`: requires `https://` without control characters, whitespace, backslashes, quotes, or embedded userinfo, rejects loopback hostnames and raw IP literals (including `127.0.0.1`, `[::1]`, and `0.0.0.0`), permits only allowlisted explorer and RPC domains (`basescan.org`, `solscan.io`, `explorer.solana.com`, `solana.fm`, `solanabeach.io`, `powgrid.xyz`, `tru.powgrid.xyz`, `tokenizedrealutility.com`, `etherscan.io`, `mainnet.base.org`, `base.drpc.org`, `base.meowrpc.com`, `1rpc.io`, `base-rpc.publicnode.com`, `base.llamarpc.com`, `gateway.tenderly.co`, and the additional explorer/RPC hosts configured in `is_allowed_external_url`), and dispatches via native Win32 `ShellExecuteW` on Windows without `cmd.exe`.

## Protocol & Process Mitigations

- **Antitamper Memory:** Linux & Android `PR_SET_DUMPABLE=0`, `mlock`/`MADV_DONTDUMP`/`VirtualLock`, and `zeroize` on key buffers (Chapter 4).
- **Preimage & Timelock Verification:** Incoming HTLC scripts must match the canonical 103-byte template (`inspect_canonical_htlc_script`), recipient keys/addresses, exact amounts, `MIN_FIRST_LOCK_REMAINING_SECS` (`10,800 s`), and `MIN_TIMELOCK_DELTA_SECS` (`7,200 s`, or `10,800 s` extended delta when `remaining >= 18,000 s`) before locking counter-funds (Chapter 5).
