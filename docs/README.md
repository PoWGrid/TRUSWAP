# TRUSWAP Technical Reference (v1.3.0)

TRUSWAP `v1.3.0` (`package = "truswap"`) is a local, non-custodial Rust node and web application that executes peer-to-peer cross-chain atomic swaps between **TRU (UTXO)** and **USDC** on **Base (EVM Layer-2)** or **Solana (SPL Layer-1)** using Hashed Timelock Contracts (HTLCs).

<div class="doc-alert doc-alert-info">
<div class="doc-alert-title">Scope of This Reference</div>
All addresses, binary layouts, protocol constants, CLI flags, and API routes documented in this manual match the `truswap v1.3.0` codebase.
</div>

## System Architecture

TRUSWAP runs locally on Desktop (Linux x86_64/ARM64, Windows x64; source builds on unsupported hosts require `TRUSWAP_VAULT_PASSWORD`) or inside Android (`libtruswap.so` `cdylib`) and exposes a loopback HTTP/WebSocket daemon for the Trading UI, TRU Blockchain Explorer (`/explorer`), and embedded documentation (`/docs`).

<div class="cyber-diagram-box">
<div class="diagram-title">Local Daemon & Settlement Boundaries</div>
<div class="diagram-grid-3">
<div class="diagram-node">
<span class="node-badge">CLIENT UI</span>
<h4>Loopback Axum Server</h4>
<p>Serves Web UI (<code>/</code>), Explorer (<code>/explorer</code>), Docs (<code>/docs</code>), REST API (<code>/api/*</code>), and WebSocket (<code>/ws</code>) bound to loopback.</p>
</div>
<div class="diagram-node">
<span class="node-badge">CORE ENGINE</span>
<h4>Keys, Vault &amp; FSM</h4>
<p>Multi-account BIP-39/BIP-32/SLIP-0010 derivation, AES-256-GCM <code>TRUSWAP\x07</code> (<code>VaultV9</code>) vault, HW keystore sealing, and asymmetric HTLC state machine.</p>
</div>
<div class="diagram-node">
<span class="node-badge">TRANSPORTS</span>
<h4>P2P, RPC &amp; Relay</h4>
<p>TRU TCP P2P mesh (<code>21833</code>), multi-RPC failover for Base &amp; Solana, and WSS relay orderbook (<code>wss://tru.powgrid.xyz/orderbook</code>).</p>
</div>
</div>
</div>

## Settlement Networks & Contracts

| Chain / Network | Chain ID | Asset / USDC Contract or Mint | HTLC Contract / Program |
| --- | --- | --- | --- |
| **TRU Mainnet** | UTXO | Native coin (prefix `T`) | Canonical 103-byte `OP_CLTV` script |
| **Base Mainnet** | `8453` | `0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913` | `0x4D493a165A1d002a521BD1FC77c4088C785Daf8e` |
| **Solana Mainnet-Beta** | `101` | `EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v` | `Ei25k7xHyc21E5XffxvHpiJHNdwaiXF4TEpnVZv6EjKt` |

## Chapter Index

| Chapter | Topic | Primary Source Modules |
| --- | --- | --- |
| **01** | Execution modes, network mapping, HTTP/WS routing | `src/config/`, `src/api/routes/router.rs` |
| **02** | Desktop build, flags, authentication, service setup | `src/config/cli.rs`, `src/api/routes/auth.rs` |
| **03** | Android APK (`com.powgrid.truswap`), JNI bridges, singleton lifecycle, `FLAG_SECURE` | `src/android/lifecycle.rs`, `src/android/webview.rs` |
| **04** | Multi-account derivation paths, `TRUSWAP\x07` (`VaultV9`) format, HW keystore, memory locks | `src/core/keys/`, `src/wallet/`, `src/core/security.rs` |
| **05** | `HASH160`, asymmetric timelocks, 103B TRU script, orphan & unilateral refunds | `src/core/script/`, `src/swap/engine/refund.rs` |
| **06** | TRU P2P wire protocol, PoW consensus, `TRUPB1` batch sync, external WOTS+ support | `src/tru_p2p/`, `src/core/script/mod.rs` |
| **07** | `BaseHTLC.sol`, Solana PDA program, SPL instructions (`0x00`–`0x04`), RPC retry logic | `contracts/`, `src/chains/evm/`, `src/chains/solana/` |
| **08** | Relay orderbook WebSocket protocol, E2EE swap backup sync, `--standard` vs `--highload` | `src/relay/protocol.rs`, `src/relay/client/sync_backups.rs` |
| **09** | Android `camera2ndk` / `mediandk`, `rqrr` multi-pass QR scanner | `src/ndk_camera/` |
| **10** | Session token auth, single-use `?init_token=` boot, CSP nonces, CSWSH protection | `src/api/routes/`, `src/api/websocket/security.rs` |
| **11** | Operational diagnostics and protocol FAQ | Cross-module reference |
