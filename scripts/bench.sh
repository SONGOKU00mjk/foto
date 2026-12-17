#!/bin/sh
set -eu
cd "$(dirname "$0")/.."

if [ -z "${CARGO_HOME:-}" ] && [ -d "$PWD/.cargo-home" ]; then
    CARGO_HOME="$PWD/.cargo-home"
    export CARGO_HOME
fi

cargo build --release --bin foto --example bench
exec ./target/release/examples/bench "$@"
