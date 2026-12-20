#!/usr/bin/env bash
# Offline installer tests for scripts/install.sh.
#
# Every scenario runs in dry-run mode against fake commands and OS-release
# fixtures in a temporary directory: no network, no clone, and no package
# manager or filesystem changes outside the temporary directory.
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
VERSION=$(awk -F'"' '/^version = / { print $2; exit }' "$ROOT/Cargo.toml")
WORK=$(mktemp -d "${TMPDIR:-/tmp}/foto-test-install.XXXXXX")
trap 'rm -rf "$WORK"' EXIT

BASH_BIN=${BASH_BIN:-$(command -v bash)}
FAKE="$WORK/fakebin"
LOG="$WORK/calls.log"
COPY="$WORK/install.sh"
mkdir -p "$FAKE" "$WORK/home" "$WORK/config"
cp "$ROOT/scripts/install.sh" "$COPY"

PASS=0
FAIL=0
pass() { PASS=$((PASS + 1)); printf 'PASS  %s\n' "$1"; }
fail() {
    FAIL=$((FAIL + 1))
    printf 'FAIL  %s\n' "$1"
    if [ $# -gt 1 ]; then printf '      %s\n' "$2"; fi
    return 0
}

assert_status() {
    local name="$1" want="$2"
    if [ "$STATUS" -eq "$want" ]; then
        pass "$name"
    else
        fail "$name" "status=$STATUS expected $want; output: $OUTPUT"
    fi
}

assert_contains() {
    local name="$1" text="$2" needle="$3"
    case "$text" in
        *"$needle"*) pass "$name" ;;
        *) fail "$name" "missing [$needle]; output: $text" ;;
    esac
}

assert_not_contains() {
    local name="$1" text="$2" needle="$3"
    case "$text" in
        *"$needle"*) fail "$name" "unexpected [$needle]; output: $text" ;;
        *) pass "$name" ;;
    esac
}

assert_no_call() {
    local name="$1" cmd="$2"
    if grep -Eq "^${cmd}( |$)" "$LOG"; then
        fail "$name" "unexpected $cmd call: $(grep -E "^${cmd}( |$)" "$LOG" | tr '\n' ';')"
    else
        pass "$name"
    fi
}

assert_called() {
    local name="$1" cmd="$2"
    if grep -Eq "^${cmd}( |$)" "$LOG"; then
        pass "$name"
    else
        fail "$name" "expected a $cmd call; calls: $(tr '\n' ';' < "$LOG")"
    fi
}

# Run a copy of the installer outside the checkout so resolve_source cannot
# short-circuit on the repository's own Cargo.toml.
run_install() {
    local os_file="$1" script="$2"
    shift 2
    : > "$LOG"
    set +e
    OUTPUT=$(
        env -i \
            PATH="$FAKE:/usr/local/bin:/usr/bin:/bin" \
            HOME="$WORK/home" \
            XDG_CONFIG_HOME="$WORK/config" \
            FOTO_OS_RELEASE_FILE="$os_file" \
            FOTO_RELEASE_BASE_URL="https://releases.invalid/foto" \
            FAKE_CALL_LOG="$LOG" \
            LANG=C \
            "$BASH_BIN" "$script" "$@" 2>&1
    )
    STATUS=$?
    set -e
}

fake() {
    local name="$1"
    shift
    {
        printf '#!/bin/sh\n'
        printf '%s\n' "$@"
    } > "$FAKE/$name"
    chmod +x "$FAKE/$name"
}

write_os() {
    local path="$1" id="$2" name="$3"
    printf 'ID=%s\nNAME="%s"\nPRETTY_NAME="%s"\n' "$id" "$name" "$name" > "$path"
}

log_call='printf "%s %s\\n" "$(basename "$0")" "$*" >> "${FAKE_CALL_LOG:-/dev/null}"'

# --- syntax ----------------------------------------------------------------
for f in scripts/install.sh scripts/test-install.sh scripts/package-release.sh \
         packaging/arch/PKGBUILD contrib/niri-rice/install.sh contrib/niri-rice/bin/rice; do
    if bash -n "$ROOT/$f" 2>/dev/null; then pass "bash -n $f"; else fail "bash -n $f"; fi
done
if sh -n "$ROOT/scripts/ci.sh" 2>/dev/null; then pass "sh -n scripts/ci.sh"; else fail "sh -n scripts/ci.sh"; fi

# --- fake tools and fixtures ----------------------------------------------
# git/curl/pacman log and never touch the network or system; ldconfig reports
# no libraries so runtime dependency checks see missing libs; cargo/rustc
# satisfy the minimum Rust version without running a build.
fake git "$log_call" 'exit 0'
fake curl "$log_call" 'exit 1'
fake wget "$log_call" 'exit 1'
fake pacman "$log_call" 'exit 0'
fake ldconfig "$log_call" 'exit 0'
fake cargo "$log_call" 'if [ "$1" = "--version" ] || [ "$1" = "-V" ]; then echo "cargo 1.90.0 (fake)"; fi' 'exit 0'
fake rustc "$log_call" 'if [ "$1" = "--version" ]; then echo "rustc 1.90.0 (fake)"; exit 0; fi' 'exit 1'
fake pkg-config "$log_call" 'if [ "$1" = "--exists" ] && [ "$2" = "xkbcommon" ]; then exit 0; fi' 'exit 1'
fake cc "$log_call" 'exit 0'
fake ldd "$log_call" 'echo "ldd (GNU libc) 2.39"' 'exit 0'
fake uname "$log_call" 'if [ "$1" = "-m" ]; then echo x86_64; else echo Linux; fi'

ARCH_OS="$WORK/os-release-arch"
DEBIAN_OS="$WORK/os-release-debian"
write_os "$ARCH_OS" arch "Arch Linux"
write_os "$DEBIAN_OS" debian "Debian GNU/Linux 13 (trixie)"
PKG="$WORK/foto-$VERSION-1-x86_64.pkg.tar.zst"
MISSING_PKG="$WORK/foto-missing.pkg.tar.zst"
printf 'fake arch package\n' > "$PKG"

# --- removed options ------------------------------------------------------
run_install "$ARCH_OS" "$COPY" --help
assert_status 'help exits successfully' 0
assert_not_contains 'help omits removed --yes option' "$OUTPUT" '--yes'
assert_not_contains 'help omits removed --full option' "$OUTPUT" '--full'
for opt in --yes -y --full; do
    run_install "$ARCH_OS" "$COPY" "$opt"
    assert_status "installer rejects removed $opt" 2
    assert_contains "rejection names $opt" "$OUTPUT" "unknown option '$opt'"
done
assert_no_call 'help/option parsing does not invoke git' git
assert_no_call 'help/option parsing does not invoke curl' curl

# --- dry-run source build -------------------------------------------------
run_install "$ARCH_OS" "$COPY" --dry-run --from-source --no-deps --no-config
assert_status 'dry-run source install succeeds' 0
assert_contains 'source dry-run prints fetch plan' "$OUTPUT" 'Fetch plan (dry-run)'
assert_contains 'source dry-run plans a clone without running it' "$OUTPUT" '[dry-run] git clone --depth 1'
assert_contains 'source dry-run uses placeholder checkout' "$OUTPUT" '/tmp/foto-dry-run-placeholder'
assert_contains 'source dry-run prints cargo plan' "$OUTPUT" '[dry-run] cargo install --path /tmp/foto-dry-run-placeholder'
assert_contains 'source dry-run keeps locked/root/force flags' "$OUTPUT" "--locked --root $WORK/home/.local --force"
assert_contains 'source dry-run falls back features without dav1d' "$OUTPUT" 'plan uses rasi,config-kdl,svg-text (no AVIF)'
assert_contains 'source dry-run cargo plan carries fallback features' "$OUTPUT" '--features rasi'
assert_no_call 'dry-run source does not invoke git' git
assert_no_call 'dry-run source does not invoke curl' curl
assert_no_call 'dry-run source does not invoke pacman' pacman
assert_called 'dry-run source checks rustc version' rustc

# Auto mode without a release must also avoid cloning during dry-run.
run_install "$ARCH_OS" "$COPY" --dry-run --no-release --user --no-deps --no-config
assert_status 'dry-run auto fallback succeeds' 0
assert_contains 'auto fallback dry-run prints fetch plan' "$OUTPUT" 'Fetch plan (dry-run)'
assert_contains 'auto fallback dry-run prints cargo plan' "$OUTPUT" '[dry-run] cargo install --path /tmp/foto-dry-run-placeholder'
assert_no_call 'auto fallback dry-run does not invoke git' git
assert_no_call 'auto fallback dry-run does not invoke curl' curl

# --- --package ------------------------------------------------------------
run_install "$ARCH_OS" "$COPY" --package "$PKG" --dry-run --no-config
assert_status 'Arch --package dry-run succeeds' 0
assert_contains 'Arch --package selects arch plan' "$OUTPUT" 'Install method: arch (dry-run)'
assert_contains 'Arch --package names local package' "$OUTPUT" "Installing local Arch package $PKG"
assert_contains 'Arch --package prints pacman plan' "$OUTPUT" "pacman -U --noconfirm $PKG"
assert_not_contains 'Arch --package dry-run has no cargo plan' "$OUTPUT" 'cargo install'
assert_not_contains 'Arch --package dry-run has no fetch' "$OUTPUT" 'Fetching foto sources'
assert_not_contains 'Arch --package dry-run has no fetch plan' "$OUTPUT" 'Fetch plan'
assert_no_call 'Arch --package dry-run does not invoke git' git
assert_no_call 'Arch --package dry-run does not invoke curl' curl
assert_no_call 'Arch --package dry-run does not invoke pacman' pacman
assert_no_call 'Arch --package dry-run does not invoke cargo' cargo

# A local package also honors --no-deps: missing runtime libraries warn and
# the local-package plan still runs (matching release/portable behavior).
run_install "$ARCH_OS" "$COPY" --package "$PKG" --dry-run --no-deps --no-config
assert_status 'Arch --package --no-deps dry-run succeeds' 0
assert_contains 'Arch --package --no-deps warns about missing libs' "$OUTPUT" 'Runtime dependencies are missing (libxkbcommon libdav1d)'
assert_contains 'Arch --package --no-deps keeps local package plan' "$OUTPUT" "Installing local Arch package $PKG"
assert_contains 'Arch --package --no-deps prints pacman plan' "$OUTPUT" "pacman -U --noconfirm $PKG"
assert_no_call 'Arch --package --no-deps dry-run does not invoke pacman' pacman

run_install "$DEBIAN_OS" "$COPY" --package "$PKG" --dry-run --no-config
assert_status 'Debian --package errors' 2
assert_contains 'Debian --package explains Arch-family requirement' "$OUTPUT" 'requires an Arch-family system'
assert_contains 'Debian --package names detected family' "$OUTPUT" 'family=debian'
assert_not_contains 'Debian --package prints no install plan' "$OUTPUT" 'Install method:'
assert_no_call 'Debian --package does not invoke git' git
assert_no_call 'Debian --package does not invoke curl' curl
assert_no_call 'Debian --package does not invoke pacman' pacman

run_install "$ARCH_OS" "$COPY" --package "$PKG" --method cargo --dry-run --no-config
assert_status '--package with --method cargo errors' 2
assert_contains '--package method mismatch is explained' "$OUTPUT" 'requires --method arch'
assert_no_call '--package method error does not invoke git' git

run_install "$ARCH_OS" "$COPY" --package "$MISSING_PKG" --dry-run --no-config
assert_status '--package missing file errors' 2
assert_contains '--package missing file is explained' "$OUTPUT" '--package file not found'
assert_no_call '--package missing file does not invoke git' git

# --- portable release dry-run plan ----------------------------------------
run_install "$ARCH_OS" "$COPY" --dry-run --method portable --no-deps --no-config
assert_status 'portable --dry-run succeeds' 0
assert_contains 'portable dry-run selects portable plan' "$OUTPUT" "Install method: portable (prebuilt release v$VERSION, dry-run)"
assert_contains 'portable dry-run mentions desktop entry' "$OUTPUT" 'foto.desktop to'
assert_contains 'portable dry-run mentions icons' "$OUTPUT" 'hicolor icons'
assert_contains 'portable dry-run mentions assets/logo' "$OUTPUT" 'assets/logo'
assert_no_call 'portable dry-run does not invoke git' git
assert_no_call 'portable dry-run does not invoke curl' curl
assert_no_call 'portable dry-run does not invoke pacman' pacman

# --- --no-deps with missing runtime libs ----------------------------------
# Fake ldconfig reports no libxkbcommon/libdav1d. --no-deps must warn and
# return 0 so the prebuilt arch plan still runs instead of falling back to
# a source build.
run_install "$ARCH_OS" "$COPY" --dry-run --method arch --no-deps --no-config
assert_status 'arch --no-deps dry-run with missing libs succeeds' 0
assert_contains 'arch --no-deps keeps prebuilt arch plan' "$OUTPUT" "Install method: arch (prebuilt release v$VERSION, dry-run)"
assert_contains 'arch --no-deps warns about missing libs' "$OUTPUT" 'Runtime dependencies are missing (libxkbcommon libdav1d)'
assert_contains 'arch --no-deps warning mentions --no-deps' "$OUTPUT" '--no-deps'
assert_contains 'arch --no-deps prints release asset plan' "$OUTPUT" "Release source: https://releases.invalid/foto/foto-$VERSION-1-x86_64.pkg.tar.zst"
assert_contains 'arch --no-deps prints pacman plan' "$OUTPUT" "pacman -U --noconfirm /tmp/foto-release/foto-$VERSION-1-x86_64.pkg.tar.zst"
assert_not_contains 'arch --no-deps does not fall back to cargo' "$OUTPUT" 'cargo'
assert_not_contains 'arch --no-deps prints no cargo install' "$OUTPUT" 'Install method: cargo'
assert_called 'arch --no-deps checks runtime libs via fake ldconfig' ldconfig
assert_no_call 'arch --no-deps does not invoke git' git
assert_no_call 'arch --no-deps does not invoke curl' curl
assert_no_call 'arch --no-deps does not invoke pacman' pacman

printf '\nTOTAL: %d passed, %d failed\n' "$PASS" "$FAIL"
if [ "$FAIL" -ne 0 ]; then exit 1; fi
