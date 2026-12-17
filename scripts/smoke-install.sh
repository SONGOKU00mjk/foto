#!/bin/sh
# Smoke-test an installed foto binary (Cargo, Arch, or Nix package).
# Usage: scripts/smoke-install.sh /path/to/foto [--full]
# Checks --version/--help, then runs a live --dmenu selection when a Wayland
# session and target/debug/examples/vkbd are available.
set -eu
cd "$(dirname "$0")/.."
BIN=${1:?usage: scripts/smoke-install.sh /path/to/foto}
case "$BIN" in /*) ;; *) BIN="$PWD/$BIN" ;; esac
"$BIN" --version
"$BIN" --help >/dev/null
echo "basic CLI smoke: ok"

if [ -z "${WAYLAND_DISPLAY:-}" ] || [ ! -x target/debug/examples/vkbd ]; then
    echo "skipping live Wayland smoke (no WAYLAND_DISPLAY or vkbd)"
    exit 0
fi

tmp="$PWD/target/install-smoke"
rm -rf "$tmp"
mkdir -p "$tmp/config/foto" "$tmp/cache"
out="$tmp/out.txt"
err="$tmp/err.txt"
printf 'alpha\nbeta\ngamma\n' | \
    XDG_CONFIG_HOME="$tmp/config" XDG_CACHE_HOME="$tmp/cache" \
    XDG_STATE_HOME="$tmp/state" "$BIN" --dmenu -p Smoke >"$out" 2>"$err" &
pid=$!
sleep 1.2
target/debug/examples/vkbd text=bet key=Return
i=0
while kill -0 "$pid" 2>/dev/null && [ "$i" -lt 100 ]; do sleep 0.05; i=$((i + 1)); done
if kill -0 "$pid" 2>/dev/null; then
    kill "$pid" 2>/dev/null || true
    echo "live dmenu smoke: process did not exit" >&2
    exit 1
fi
wait "$pid" || true
got=$(cat "$out")
if [ "$got" != "beta" ]; then
    echo "live dmenu smoke failed: expected beta, got [$got]" >&2
    cat "$err" >&2
    exit 1
fi
echo "live dmenu smoke: ok (selected beta)"
