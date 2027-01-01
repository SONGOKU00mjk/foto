#!/bin/sh
set -eu
cd "$(dirname "$0")/.."

if [ -z "${CARGO_HOME:-}" ] && [ -d "$PWD/.cargo-home" ]; then
    CARGO_HOME="$PWD/.cargo-home"
    export CARGO_HOME
fi

# Write a machine-readable summary next to the other build artifacts unless the
# caller asked for a specific path (or disabled it with FOTO_BENCH_JSON_OUT=).
if [ -z "${FOTO_BENCH_JSON_OUT+x}" ]; then
    FOTO_BENCH_JSON_OUT="target/bench-$(date +%Y%m%d-%H%M%S).json"
    export FOTO_BENCH_JSON_OUT
fi

cargo build --release --bin foto --example bench
exec ./target/release/examples/bench "$@"
