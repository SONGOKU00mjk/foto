#!/bin/sh
set -eu
cd "$(dirname "$0")/.."

# Use a workspace-local cargo home when one exists (useful in sandboxes).
if [ -z "${CARGO_HOME:-}" ] && [ -d "$PWD/.cargo-home" ]; then
    CARGO_HOME="$PWD/.cargo-home"
    export CARGO_HOME
fi

./scripts/test-install.sh

cargo fmt --check
cargo clippy --all-targets -- -D warnings
# `full` covers rasi, config-kdl, SVG text, AVIF and JPEG XL code paths.
cargo clippy --all-targets --features full -- -D warnings
cargo test
cargo test --features full
CORE_BUDGET=6000000
FULL_BUDGET=10000000

# Measure the core release binary first: the full build below overwrites
# target/release/foto, so the core size must be recorded before it runs.
cargo build --release --bin foto
bytes=$(wc -c < target/release/foto)
echo "core release binary: $bytes bytes (budget: $CORE_BUDGET)"
if [ "$bytes" -gt "$CORE_BUDGET" ]; then
    echo "core release binary is $bytes bytes and exceeds the $CORE_BUDGET-byte (6 MB) budget" >&2
    exit 1
fi

# Packaging and releases ship the full feature set; guard its size too.
cargo build --release --features full --bin foto
full_bytes=$(wc -c < target/release/foto)
echo "full release binary: $full_bytes bytes (budget: $FULL_BUDGET)"
if [ "$full_bytes" -gt "$FULL_BUDGET" ]; then
    echo "full release binary is $full_bytes bytes and exceeds the $FULL_BUDGET-byte (10 MB) budget" >&2
    exit 1
fi
