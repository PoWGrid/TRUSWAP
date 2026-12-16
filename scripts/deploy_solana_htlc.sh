#!/usr/bin/env bash
set -euo pipefail

# Export Solana CLI to PATH
export PATH="$HOME/.local/share/solana/install/active_release/bin:$PATH"

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CONTRACT_DIR="$REPO_DIR/contracts/solana_htlc"
CLUSTER="${1:-mainnet}"
KEYPAIR="${SOLANA_KEYPAIR:-${2:-}}"

case "$CLUSTER" in
    mainnet|mainnet-beta)
        RPC_URL="${SOLANA_RPC_URL:-https://api.mainnet-beta.solana.com}"
        CARGO_FEATURES=()
        ;;
    devnet)
        RPC_URL="${SOLANA_RPC_URL:-https://api.devnet.solana.com}"
        CARGO_FEATURES=(-- --features devnet)
        ;;
    *)
        echo "Usage: $0 <mainnet|devnet> [keypair_path]  (or set SOLANA_KEYPAIR / SOLANA_RPC_URL)" >&2
        exit 1
        ;;
esac

if [ -z "$KEYPAIR" ] || [ ! -f "$KEYPAIR" ]; then
    echo "Error: Pass path to deployer keypair JSON via SOLANA_KEYPAIR or arg #2." >&2
    exit 1
fi

echo "=== TRUSWAP Solana HTLC Deployment ($CLUSTER) ==="

if ! command -v solana &> /dev/null; then
    echo "Error: solana CLI not found in PATH" >&2
    exit 1
fi

if ! command -v cargo-build-sbf &> /dev/null; then
    echo "Error: cargo-build-sbf not found in PATH" >&2
    exit 1
fi

echo "[1/4] Verifying deployer wallet balance on $RPC_URL..."
BALANCE=$(solana balance --url "$RPC_URL" --keypair "$KEYPAIR")
echo "Deployer Balance: $BALANCE"

echo "[2/4] Building optimized SBF bytecode..."
cargo build-sbf --manifest-path "$CONTRACT_DIR/Cargo.toml" ${CARGO_FEATURES[@]+"${CARGO_FEATURES[@]}"}

SO_PATH="$CONTRACT_DIR/target/deploy/truswap_solana_htlc.so"
SO_SIZE=$(wc -c < "$SO_PATH" | tr -d ' ')
echo "Compiled BPF Binary Size: $SO_SIZE bytes ($((SO_SIZE / 1024)) KB)"

echo "[3/4] Deploying program to $CLUSTER..."
PROGRAM_ID_ARGS=()
if [ -n "${SOLANA_PROGRAM_KEYPAIR:-}" ]; then
    if [ ! -f "$SOLANA_PROGRAM_KEYPAIR" ]; then
        echo "Error: SOLANA_PROGRAM_KEYPAIR file not found: $SOLANA_PROGRAM_KEYPAIR" >&2
        exit 1
    fi
    PROGRAM_ID_ARGS=(--program-id "$SOLANA_PROGRAM_KEYPAIR")
fi
MAX_LEN_ARGS=()
if [ -n "${SOLANA_MAX_LEN:-}" ]; then
    MAX_LEN_ARGS=(--max-len "$SOLANA_MAX_LEN")
fi
OUTPUT=$(solana program deploy --url "$RPC_URL" --keypair "$KEYPAIR" ${PROGRAM_ID_ARGS[@]+"${PROGRAM_ID_ARGS[@]}"} ${MAX_LEN_ARGS[@]+"${MAX_LEN_ARGS[@]}"} "$SO_PATH")
echo "$OUTPUT"

PROGRAM_ID=$(echo "$OUTPUT" | grep -o 'Program Id: [^ ]*' | cut -d' ' -f3 || true)

if [ -n "$PROGRAM_ID" ]; then
    echo "[4/4] SUCCESS: Program deployed at $PROGRAM_ID ($CLUSTER)"
else
    echo "WARNING: Could not parse Program Id from output" >&2
fi
