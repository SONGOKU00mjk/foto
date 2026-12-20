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
cargo build --release --bin foto
bytes=$(wc -c < target/release/foto)
echo "core release binary: $bytes bytes"
if [ "$bytes" -gt 6000000 ]; then
    echo "core release binary exceeds the 6000000-byte (6 MB) budget" >&2
    exit 1
fi
