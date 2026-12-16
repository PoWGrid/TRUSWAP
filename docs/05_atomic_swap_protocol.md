# 5. Atomic Swap Protocol

TRUSWAP settles swaps atomically across TRU (UTXO), Base (EVM), and Solana (SPL) using Hashed Timelock Contracts (HTLCs) without escrow intermediaries or custodians.

## Cryptographic Hashlock & Identifiers

Before any on-chain deposit occurs, the initiator samples a cryptographically random 32-byte secret preimage `S` and publishes only its digest:

<div class="doc-formula">
<div class="doc-formula-label">HTLC Preimage Commitment</div>
<div class="doc-formula-math">H = RIPEMD160(SHA256(S)) &nbsp;&nbsp;(20-byte HASH160)</div>
<div class="doc-formula-note">Revealing <code>S</code> on the counter-chain to claim funds exposes <code>S</code> publicly on-chain, allowing the counterparty to claim the first HTLC before its timelock expires.</div>
</div>

## Asymmetric Timelock Parameters (`src/core/script/mod.rs`)

The first participant to lock funds uses a longer timeout (`T_first`) than the counterparty (`T_second`) so that claiming `T_second` always leaves an unambiguous window to claim `T_first` before unilateral refund becomes active:

| Constant | Value | Purpose |
| --- | --- | --- |
| `DEFAULT_FIRST_LOCK_TIMELOCK_SECS` | `14,400 s` (4 hours) | Fallback floor applied by `normalize_first_lock_timelock` if an order's lock remaining is `< 11,100 s` (orders default to `24 h` / `86,400 s` in `execute_create_order`) |
| `MIN_FIRST_LOCK_REMAINING_SECS` | `10,800 s` (3 hours) | Minimum remaining validity required on first HTLC before counter-locking |
| `MIN_TIMELOCK_DELTA_SECS` | `7,200 s` (2 hours) | Minimum required safety buffer `T_first - T_second` (`10,800 s` when remaining >= `18,000 s`) |
| `MAX_HTLC_TIMELOCK_SECS` | `601,200 s` (6d 23h) | Hard ceiling preventing indefinite capital lockups |
| `MIN_COUNTERCHAIN_CLAIM_BUFFER_SECS` | `1,800 s` (30 min) | Safety buffer enforced before auto-claiming the counter-chain HTLC |
| `MIN_SIGNER_CLAIM_BUFFER_SECS` | `120 s` (2 min) | Minimum margin enforced immediately prior to signing a claim transaction |

<div class="doc-formula">
<div class="doc-formula-label">Safety Margin Invariant</div>
<div class="doc-formula-math">T_first - T_second &gt;= Delta_min &nbsp;&nbsp;(7,200 s standard / 10,800 s extended)</div>
<div class="doc-formula-note">If an incoming first-lock HTLC does not satisfy <code>MIN_FIRST_LOCK_REMAINING_SECS</code> and <code>MIN_TIMELOCK_DELTA_SECS</code>, the engine refuses to post the counter-lock.</div>
</div>

## Execution Lifecycle

<div class="flow-steps">
<div class="flow-step">
<div class="flow-num">01</div>
<div class="flow-content">
<h4>Order Match &amp; Pre-Lock Handshake</h4>
<p>Maker and taker agree on price, pair (<code>TRU/USDC</code>), target counter-chain (<code>base</code> or <code>solana</code>), public keys, and <code>H = HASH160(S)</code>. Unmatched maker orders absent from a live relay snapshot prune after <code>65 s</code> (<code>prune_unlisted_step1_reservations</code>); matched <code>step == 2</code> handshakes with no on-chain lock abort automatically via <code>sweep_expired_refunds</code> after <code>600 s</code> (or <code>1,800 s</code> when counterparty lock progression is detected), or manually via <code>POST /api/swap/abort</code>.</p>
</div>
</div>
<div class="flow-step">
<div class="flow-num">02</div>
<div class="flow-content">
<h4>First HTLC Lock (<code>T_first</code>)</h4>
<p>The initiator (Seller on <code>SELL_TRU</code>, Maker Buyer on <code>BUY_TRU</code>) broadcasts the first HTLC lock with normalized timelock <code>T_first</code> (retaining order timelocks <code>&gt;= now + 11,100 s</code> up to <code>MAX_HTLC_TIMELOCK_SECS</code>, or normalizing to <code>DEFAULT_FIRST_LOCK_TIMELOCK_SECS</code>). Counterparty waits for required on-chain finality (<code>&gt;= 6</code> confirmations on TRU via <code>BlockScanner::get_swap_safety</code>, <code>&gt;= 5</code> confirmations by default on Base via <code>BASE_CONFIRMATION_DEPTH</code>, or <code>finalized</code> commitment on Solana via <code>SOLANA_COMMITMENT</code>) and runs script/contract verification before countering.</p>
</div>
</div>
<div class="flow-step">
<div class="flow-num">03</div>
<div class="flow-content">
<h4>Counter-HTLC Verification &amp; Lock (<code>T_second</code>)</h4>
<p>In <code>SELL_TRU</code>, Taker Buyer runs <code>validate_buyer_tru_htlc</code> on Seller's TRU lock to verify <code>HASH160(S)</code>, compressed pubkeys, non-zero script hygiene, BIP-65 timestamp range (<code>&gt;= 500,000,000</code>), exact amount, and remaining timelock before locking Base/Solana USDC at <code>T_second &lt;= T_first - Delta_min</code>. In <code>BUY_TRU</code>, Taker Seller inspects Buyer's Base/Solana USDC lock first before locking TRU at <code>T_second</code>, and Maker Buyer runs <code>validate_buyer_tru_htlc</code> in <code>TruClaim::watch_and_sweep</code> before revealing <code>S</code>.</p>
</div>
</div>
<div class="flow-step">
<div class="flow-num">04</div>
<div class="flow-content">
<h4>Preimage Reveal &amp; Cross-Chain Settlement</h4>
<p>Secret holder submits <code>S</code> to claim the second HTLC (within <code>MIN_COUNTERCHAIN_CLAIM_BUFFER_SECS</code>). Watchers extract <code>S</code> from the claim transaction and broadcast the matching claim on the first chain.</p>
</div>
</div>
</div>

## Canonical 103-Byte TRU HTLC Script

On the TRU chain, `inspect_canonical_htlc_script` enforces a strict 103-byte script template ending with `OP_CHECKSIG` (`0xac`) and `OP_ENDIF` (`0x68`):

```text
OP_IF
    OP_HASH160 <20B hash160> OP_EQUALVERIFY
    <33B claim_pubkey> OP_CHECKSIG
OP_ELSE
    <timelock> OP_CHECKLOCKTIMEVERIFY OP_DROP
    <33B refund_pubkey> OP_CHECKSIG
OP_ENDIF
```

`validate_buyer_tru_htlc` rejects any incoming TRU HTLC with `HtlcValidationError` (`MalformedScript`, `HashlockMismatch`, `ClaimPubkeyMismatch`, `Underfunded`, or `TimelockExpiredOrTooShort`) before funds are risked on Base or Solana.

## Stalled Swaps & Unilateral Refund Recovery

Once funds are committed on-chain, TRUSWAP relies strictly on deterministic timeouts and unilateral refunds:

- **Pre-Lock & Safe Step-3 Abort (`sweep_expired_refunds`, `is_step3_safe_to_abort`):** Matched `step == 2` handshakes expire locally after `600 s` (`1,800 s` when counterparty lock/hint exists), while explicit `POST /api/swap/abort` (or alias `POST /api/swap/release`) also clears `step >= 3` records when fail-closed `is_step3_safe_to_abort` confirms no on-chain or mempool HTLC lock exists. Inspect live swap state via `GET /api/swaps/ledger`, `GET /api/swap/secret`, and `GET /api/swap/base-status`.
- **Post-Timelock Unilateral & Orphan Refund (`src/swap/engine/orphan_refund.rs`):** Once TRU Median Time Past (`mtp >= timelock`) or Base/Solana on-chain clock passes `timelock`, each depositor independently broadcasts its chain-native refund transaction (`OP_CHECKLOCKTIMEVERIFY` spend on TRU, `refund` on `BaseHTLC`, or `RefundSwap` on `solana_htlc`) back to its own wallet. `orphan_refund` also scans on-chain locks across TRU, Base, and Solana (under cooldown guards) to recover expired unspent HTLCs whose local state is missing or inactive.
- **Frozen / Reverting Recipient Fallback:** If a direct EVM `claim` or SPL token transfer fails at the recipient token account, both Base and Solana contracts credit a pull-withdrawal balance redeemable later via `withdrawPending` (`/api/vault/withdraw-pending-base` and `/api/vault/withdraw-pending-solana`).
