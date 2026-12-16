# 6. TRU Blockchain Engine

TRUSWAP embeds an in-process TRU SPV/P2P node and block scanner (`src/tru_p2p/`) so users interact with the TRU UTXO ledger directly without relying on centralized custodial APIs.

## Consensus Parameters (`src/tru_p2p/scanner/consensus.rs`)

| Parameter | Constant / Value | Description |
| --- | --- | --- |
| PoW Limit Bits | `0x1e00ffff` | Minimum difficulty / genesis ceiling |
| Difficulty Retarget Window | `60` blocks | Target elapsed window `3,600 s` (60 seconds/block target) |
| Retarget Dampening Bounds | `1,800 s` – `7,200 s` | Measured window clamped between 0.5x and 2.0x target per epoch |
| Coinbase Maturity | `100` blocks (`COINBASE_MATURITY`) | Newly mined coinbase outputs cannot be spent before 100 confirmations |

P2PKH Base58Check address encoding (Version `0x41` -> prefix `T`) is implemented in `src/core/keys/tru.rs`.

## P2P Wire Protocol (`src/tru_p2p/wire/proto.rs`)

Peers communicate over raw TCP on port `21833` using the compiled network bootstrap seeds in `src/config/networks.rs` (mirrored as a reference schema in `networks.json`).

- **Network Magic:** `[0xec, 0x7c, 0x8f, 0xb9]`
- **Frame Header:** Fixed `44`-byte header containing magic, message type (`0..13`), payload length, and checksum.
- **Payload Cap:** `MAX_FRAME_PAYLOAD = 64 MB`.

## Fast Chain Batch Synchronization (`src/tru_p2p/scanner/chain_batch.rs`)

To accelerate initial header and block synchronization for light nodes and mobile clients without waiting for sequential single-block P2P roundtrips, `--relay` nodes serve compressed block batches at `/explorer/api/chain/blocks` (and `/api/chain/blocks`):

<div class="doc-formula">
<div class="doc-formula-label">Batch Wire Framing (?format=pb)</div>
<div class="doc-formula-math">Payload = b"TRUPB1\0\0" || gzip(BlockBatchProto)</div>
<div class="doc-formula-note">Defaults to gzipped JSON (<code>application/octet-stream</code>) or emits <code>TRUPB1\0\0</code> + gzipped <code>BlockBatchProto</code> when <code>?format=pb</code> is supplied (<code>DEFAULT_CHAIN_BATCH_LIMIT = 2,000</code>, max <code>10,000</code>, compressed cap <code>64 MB</code>, decompressed cap <code>256 MB</code>, local <code>tru.dat</code> cap <code>512 MB</code>, relay export timeout <code>10 s</code>, rate limit <code>20</code> req/<code>10 s</code> per IP). Cached headers/PoW/retarget bits verify across the full stored chain on boot; P2P tips use lower peer-median height consensus (<code>0 &lt; h &lt;= 5,000,000</code>, <code>network_id = "tru-mainnet"</code>). Confirmed HTLC locks require <code>block_height &gt; 0</code>, while <code>get_swap_secret</code> also checks mempool reveals.</div>
</div>

## Post-Quantum WOTS+ Script Support (`src/core/script/mod.rs`, `src/tru_p2p/scanner/tx_verify.rs`)

In addition to classical `secp256k1` P2PKH (`T...`) addresses managed by `src/core/keys/tru.rs`, TRUSWAP recognizes external Winternitz One-Time Signature Plus (WOTS+) scripts for explorer indexing and outbound withdrawals (`POST /api/vault/withdraw`):

- **Address Encoding:** `truq1:<138 or 208 hex>:<16 hex checksum>` representing decoded `69`-byte pure (`51 20 <32B> 20 <32B> bb 51`) or `104`-byte hybrid (`51 20 <32B> 20 <32B> bb 21 <33B pubkey> ad 51`) locking scripts wrapped in leading/trailing `OP_1` (`0x51`), verified via the trailing 16-hex SHA-256 checksum.
- **Script Verification & UTXO Isolation:** Spending a WOTS+ output invokes custom script opcode `OP_CHECKWOTSVERIFY` (`0xbb`). Embedded scanner filtering (`is_wots_spk`) isolates WOTS+ outputs as read-only in the explorer so local ECDSA signing keys never attempt to spend them.

## Node Mempool, Explorer & Broadcast APIs

| Endpoint | Purpose |
| --- | --- |
| `GET /api/mempool` | Returns currently observed unconfirmed P2P transactions |
| `GET /api/vault/estimate-fee` | Queries fee estimates for TRU UTXO construction (`require_auth`) |
| `POST /api/broadcast`, `POST /explorer/api/broadcast` | Submits signed raw TRU transaction hex to P2P peers (`require_auth`) |
| `GET /explorer/api/address/:address/utxos` | Queries UTXOs tracked by the embedded scanner |

To bound memory on high-activity explorer addresses, per-address transaction history (`address_tx_map` in `src/tru_p2p/scanner/indexer_block/tx_cache.rs`) retains a deduplicated tail of up to `MAX_ADDRESS_TXIDS = 500` recent transaction IDs during live block indexing (`100` in bulk sync, with `64`-txid trailing deduplication).
