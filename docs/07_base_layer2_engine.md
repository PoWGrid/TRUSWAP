# 7. Base L2 & Solana L1 Engines

Counter-chain USDC settlement runs natively against **Base (EVM Layer-2)** via `BaseHTLC.sol` (`src/chains/evm/`) and **Solana (SPL Layer-1)** via `solana_htlc` (`src/chains/solana/`).

## Base EVM L2 Engine (`contracts/BaseHTLC.sol`)

### Network & Contract Registry

| Network | Chain ID | Primary & Fallback RPCs | USDC ERC-20 Address | `BaseHTLC` Address |
| --- | --- | --- | --- | --- |
| **Base Mainnet** | `8453` | `https://mainnet.base.org`, `https://base-rpc.publicnode.com`, `https://1rpc.io/base`, `https://base.llamarpc.com`, `https://base.meowrpc.com`, `https://base.drpc.org` | `0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913` | `0x4D493a165A1d002a521BD1FC77c4088C785Daf8e` |

### `BaseHTLC` Lifecycle, EIP-1559 & Pull-Withdrawal Fallback

1. **Exact Serialized Approval & Escrow Creation:** Before calling `BaseHTLC.createSwap(beneficiary, token, amount, hash160Digest, timelock, salt)` (which derives and returns `swapId`), `EvmSigner` serializes `ensure_usdc_allowance` and `createSwap` under `usdc_spend_lock` (`src/chains/evm/signer/`), submitting an exact atomic `approve()` amount rather than an infinite allowance. `BaseHTLC.createSwap` follows Checks-Effects-Interactions and verifies exact received `IERC20.balanceOf` deltas (rejecting fee-on-transfer tokens).
2. **EIP-1559 Type-2 Fees & RBF Recovery:** Transactions query `baseFeePerGas` and `eth_maxPriorityFeePerGas` (`get_eip1559_fees` with clean Type-0 legacy fallback if `baseFeePerGas` is unavailable) and automatically apply a +25% Replace-By-Fee (`bump_fee_rbf`, up to 2 retries, hard-capped by `MAX_SAFE_GAS_PRICE_WEI = 500 gwei`) when an RPC reports an underpriced replacement.
3. **Preimage Claim, Cooperative & Unilateral Refund:** Revealing `secret` (`SHA256` -> `RIPEMD160` matching `hash160`, rejecting the all-zero secret and `HASH160_OF_ZERO_SECRET` on-chain) releases escrowed USDC to `claimAddress`; after `block.timestamp >= timelock`, the depositor reclaims locked USDC via `refund()`, while the designated beneficiary can trigger `cooperativeRefund(bytes32 swapId)` early before timelock expiry. `_sendUSDC` reserves `45,000` gas for fallback `pendingWithdrawals` bookkeeping if a direct ERC-20 transfer reverts.
4. **Adaptive Log Recovery & Pull-Withdrawal Reserve:** `EvmWatcher::fetch_active_orders` scans `eth_getLogs` via `fetch_logs_in_chunks` (`150` down to `25` blocks per chunk) enforcing env-configurable `BASE_CONFIRMATION_DEPTH` (`5` default), `BASE_STARTUP_LOOKBACK_BLOCKS` (`7,200` default), and `BASE_CLAIM_CONFIRMATION_DEPTH` (`2` default). Separately, orphan recovery `scan_htlc_logs_desc` (`compute_base_lookback_blocks` + `BASE_DEEP_RECOVERY_LOOKBACK_BLOCKS`, default `43,200` / max `302,400`) halves windows from `500` down to `25` blocks. If direct ERC-20 transfer to a recipient reverts (for example, blacklisted addresses), `BaseHTLC` credits `pendingWithdrawals` for recovery via `POST /api/vault/withdraw-pending-base`.

## Solana SPL L1 Engine (`contracts/solana_htlc`)

### Network & Program Registry

| Network | Chain ID | USDC SPL Mint | HTLC Program ID |
| --- | --- | --- | --- |
| **Solana Mainnet-Beta** | `101` | `EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v` | `Ei25k7xHyc21E5XffxvHpiJHNdwaiXF4TEpnVZv6EjKt` |

Release SBF builds of `contracts/solana_htlc` accept strictly canonical `USDC_MINT_MAINNET` under the default production feature profile. `InitSwap` tolerates pre-funded escrow ATA dust balances so third-party transfers cannot grief swap creation, and `RefundSwap` / `ClaimSwap` both park frozen-ATA payouts in `SwapStatus::PendingWithdrawal` for post-unfreeze withdrawal via `WithdrawPending` (`0x04`).

### PDA State Derivation (`src/chains/solana/pda.rs`)

Each swap derives its deterministic escrow state account using Program Derived Address seeds:

<div class="doc-formula">
<div class="doc-formula-label">Solana HTLC Escrow PDA</div>
<div class="doc-formula-math">PDA = find_program_address([b"htlc_swap", swap_id[32]], ProgramID)</div>
<div class="doc-formula-note"><code>SwapState::LEN = 231</code> bytes. Seed length limits (1-16 seeds, max 32 bytes each) and off-curve Ed25519 verification are enforced locally by <code>find_program_address</code>.</div>
</div>

### Compact Binary Instruction Format (`instruction.rs`)

Instructions use a 1-byte tag prefix followed by packed little-endian fixed-width fields:

| Tag | Instruction | Packed Arguments | Action |
| --- | --- | --- | --- |
| `0x00` | `InitSwap` | `swap_id(32)`, `hash160(20)`, `amount(u64)`, `timelock(i64)` | Create PDA & deposit SPL-USDC into escrow vault |
| `0x01` | `ClaimSwap` | `swap_id(32)`, `secret(32)` | Verify `HASH160(secret)` & transfer SPL-USDC to claimer |
| `0x02` | `RefundSwap` | `swap_id(32)` | Unilateral refund to initiator after on-chain `timelock` |
| `0x03` | `CooperativeRefund` | `swap_id(32)` | Beneficiary-only early cooperative refund back to initiator before `timelock` |
| `0x04` | `WithdrawPending` | `swap_id(32)` | Withdraw `SwapStatus::PendingWithdrawal` balance (`POST /api/vault/withdraw-pending-solana` recovers both claim-side `receiver` freezes and refund-side `sender` freezes whose on-chain authorized owner matches a local vault account) |

### Finality, Priority Fees, Rent Reserve & RPC Rate-Limit Handling

- **Finality Commitment (`SOLANA_COMMITMENT`):** `SolanaWatcher` defaults to `"finalized"` commitment when validating deposits, claims, and transaction confirmations (configurable to `"confirmed"` or `"finalized"` via `SOLANA_COMMITMENT`) and retries expired blockhashes automatically via `send_tx_with_blockhash_retry`.
- **Dynamic ComputeBudget Priority Fees:** HTLC and transfer transactions prepend `ComputeBudget` compute-unit limit (`200,000` CU HTLC / `100,000` CU transfer) and price instructions sampled via `getRecentPrioritizationFees` (75th percentile bounded within `5,000`–`250,000` micro-lamports/CU, `10,000` default; overridable via `SOLANA_PRIORITY_FEE_MICROLAMPORTS` up to `500,000`).
- **Account Rent Protection:** Partial native SOL transfers preserve a minimum reserve of `890,880` lamports (`0.00089 SOL`) so the fee-payer account remains rent-exempt for subsequent claim/refund signatures.
- **RPC Failover & Throttling (`src/chains/solana/`):** Failover cycles across `SOLANA_MAINNET_FALLBACK_RPCS` (`https://api.mainnet-beta.solana.com`, `https://solana-rpc.publicnode.com`, `https://api.mainnet.solana.com`, `https://solana.publicnode.com`). Deposit scanning (`poll_active_deposits`) runs on a `12 s` interval with a `30 s` cooldown on rate-limit errors. HTTP `429` responses carrying a numeric `Retry-After` header sleep for `500 ms`–`10,000 ms`; missing numeric headers or JSON-RPC `-32005` rate limits use exponential backoff (`1s`, `2s`, `4s`, `6s`).
