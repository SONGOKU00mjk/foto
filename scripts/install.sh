#!/usr/bin/env bash
# foto multi-distro installer.
#
# Detects the Linux distribution and picks the best available channel:
#   - Arch-like: install the prebuilt Arch package with `pacman -U` (best)
#   - NixOS/Nix: install the flake package with `nix profile install` (best)
#   - all other distributions: install build dependencies and build/install
#     from source with Cargo (Rust is installed via rustup when needed)
#
# Usage: scripts/install.sh [options]
#   --method auto|arch|nix|cargo   Force a channel (default: auto)
#   --prefix DIR                   Cargo install root (default: ~/.local)
#   --core                         Build core features only (default: full)
#   --no-deps                      Do not install system build dependencies
#   --yes, -y                      Non-interactive package manager invocations
#   --package PATH                 Arch package file to install
#   --dry-run                      Print what would be done without changing anything
#   --help, -h                     Show this help
#
# Environment overrides: FOTO_REPO_URL (source repo for curl|bash installs),
# FOTO_SRC_DIR (use an existing checkout), FOTO_OS_RELEASE_FILE (testing),
# FOTO_PREFIX, FOTO_SKIP_RUSTUP=1.
set -euo pipefail

REPO_URL=${FOTO_REPO_URL:-https://github.com/SONGOKU00mjk/foto.git}
ROOT=""
CLONE_TMP=""
METHOD=auto
PREFIX=${FOTO_PREFIX:-$HOME/.local}
FEATURES=full
ASSUME_YES=0
DRY_RUN=0
NO_DEPS=0
NO_CONFIG=0
PACKAGE=""
MIN_RUST=1.88.0
OS_RELEASE=${FOTO_OS_RELEASE_FILE:-/etc/os-release}

usage() {
    cat <<'EOF'
foto multi-distro installer.

Detects the Linux distribution and picks the best available channel:
  - Arch-like: install the prebuilt Arch package with `pacman -U` (best)
  - NixOS/Nix: install the flake package with `nix profile install` (best)
  - all other distributions: install build dependencies and build/install
    from source with Cargo (Rust is installed via rustup when needed)

Usage: scripts/install.sh [options]
  --method auto|arch|nix|cargo   Force a channel (default: auto)
  --prefix DIR                   Cargo install root (default: ~/.local)
  --core                         Build core features only (default: full)
  --no-deps                      Do not install system build dependencies
  --yes, -y                      Non-interactive package manager invocations
  --package PATH                 Arch package file to install
  --repo URL                     Source git repository for remote installs
  --no-config                    Do not create a starter ~/.config/foto/config.toml
  --dry-run                      Print what would be done without changing anything
  --help, -h                     Show this help

Environment overrides: FOTO_REPO_URL, FOTO_SRC_DIR, FOTO_OS_RELEASE_FILE,
FOTO_PREFIX, FOTO_SKIP_RUSTUP=1.
EOF
}

while [ $# -gt 0 ]; do
    case "$1" in
        --method) METHOD=${2:?--method needs a value}; shift 2 ;;
        --method=*) METHOD=${1#*=}; shift ;;
        --prefix) PREFIX=${2:?--prefix needs a value}; shift 2 ;;
        --prefix=*) PREFIX=${1#*=}; shift ;;
        --core) FEATURES=core; shift ;;
        --full) FEATURES=full; shift ;;
        --no-deps) NO_DEPS=1; shift ;;
        --yes|-y) ASSUME_YES=1; shift ;;
        --dry-run) DRY_RUN=1; shift ;;
        --package) PACKAGE=${2:?--package needs a value}; shift 2 ;;
        --package=*) PACKAGE=${1#*=}; shift ;;
        --repo) REPO_URL=${2:?--repo needs a value}; shift 2 ;;
        --repo=*) REPO_URL=${1#*=}; shift ;;
        --no-config) NO_CONFIG=1; shift ;;
        --from-source) METHOD=cargo; shift ;;
        --help|-h) usage; exit 0 ;;
        *) echo "install.sh: unknown option '$1'" >&2; usage >&2; exit 2 ;;
    esac
done

case "$METHOD" in auto|arch|nix|cargo) ;; *) echo "install.sh: invalid --method '$METHOD'" >&2; exit 2 ;; esac

cleanup() {
    if [ -n "$CLONE_TMP" ] && [ -d "$CLONE_TMP" ]; then
        rm -rf "$CLONE_TMP"
    fi
}
trap cleanup EXIT

# Resolve the source tree. When the script is piped through curl|bash there is
# no local checkout, so clone the repository into a temporary directory.
resolve_source() {
    local script_path="${BASH_SOURCE[0]:-}"
    if [ -n "$script_path" ] && [ -f "$script_path" ]; then
        local script_dir
        script_dir=$(cd "$(dirname "$script_path")" && pwd)
        if [ -f "$script_dir/../Cargo.toml" ]; then
            ROOT=$(cd "$script_dir/.." && pwd)
            return 0
        fi
    fi
    if [ -n "${FOTO_SRC_DIR:-}" ] && [ -f "${FOTO_SRC_DIR:-}/Cargo.toml" ]; then
        ROOT=$(cd "$FOTO_SRC_DIR" && pwd)
        return 0
    fi
    if [ "$DRY_RUN" -eq 1 ] && [ "${FOTO_DRY_RUN_NO_CLONE:-0}" = 1 ]; then
        ROOT="/tmp/foto-dry-run-placeholder"
        return 0
    fi
    say "Fetching foto sources from $REPO_URL"
    CLONE_TMP=$(mktemp -d "${TMPDIR:-/tmp}/foto-install.XXXXXX")
    if command -v git >/dev/null 2>&1; then
        if [ "$DRY_RUN" -eq 1 ]; then
            echo "  [dry-run] git clone --depth 1 $REPO_URL $CLONE_TMP/foto"
            if git clone --depth 1 "$REPO_URL" "$CLONE_TMP/foto" >/dev/null 2>&1; then
                ROOT="$CLONE_TMP/foto"
                return 0
            fi
        elif run_cmd git clone --depth 1 "$REPO_URL" "$CLONE_TMP/foto"; then
            ROOT="$CLONE_TMP/foto"
            return 0
        fi
    fi
    # Fallback: GitHub tarball when git is unavailable or the clone failed.
    local archive="${REPO_URL%.git}/archive/refs/heads/main.tar.gz"
    if command -v curl >/dev/null 2>&1; then
        if run_cmd sh -c "curl -fsSL '$archive' | tar -xz -C '$CLONE_TMP'"; then
            ROOT="$CLONE_TMP/foto-main"
            return 0
        fi
    fi
    echo "ERROR: could not fetch sources from $REPO_URL. Clone the repository and run scripts/install.sh from the checkout, or pass --repo URL / FOTO_REPO_URL." >&2
    return 1
}

install_starter_config() {
    [ "$NO_CONFIG" -eq 0 ] || { say "Skipping starter config (--no-config)"; return 0; }
    local config_dir="${XDG_CONFIG_HOME:-$HOME/.config}/foto"
    local target="$config_dir/config.toml"
    if [ -f "$target" ]; then
        say "Keeping existing config: $target"
        return 0
    fi
    if [ ! -f "$ROOT/config.example.toml" ]; then
        warn "config.example.toml not found in $ROOT; skipping starter config"
        return 0
    fi
    if [ "$DRY_RUN" -eq 1 ]; then
        echo "  [dry-run] install starter config to $target (if absent)"
        return 0
    fi
    mkdir -p "$config_dir"
    cp "$ROOT/config.example.toml" "$target"
    say "Starter config written to $target (edit to taste)"
}

say() { printf '==> %s\n' "$*"; }
warn() { printf 'warning: %s\n' "$*" >&2; }

run_cmd() {
    if [ "$DRY_RUN" -eq 1 ]; then
        printf '  [dry-run]'; printf ' %q' "$@"; printf '\n'
        return 0
    fi
    "$@"
}

run_priv() {
    if [ "$(id -u)" -eq 0 ]; then
        run_cmd "$@"
        return 0
    fi
    if [ "$DRY_RUN" -eq 1 ]; then
        printf '  [dry-run] sudo'; printf ' %q' "$@"; printf '\n'
        return 0
    fi
    if command -v sudo >/dev/null 2>&1; then
        sudo "$@"
    elif command -v doas >/dev/null 2>&1; then
        doas "$@"
    else
        echo "ERROR: this step needs root or sudo/doas; pass --method cargo for a user-local build, or rerun as root" >&2
        return 127
    fi
}

os_value() {
    [ -r "$OS_RELEASE" ] || return 0
    sed -n "s/^$1=//p" "$OS_RELEASE" | head -n 1 | sed "s/^\"//; s/\"$//; s/^'//; s/'$//"
}

OS_ID=$(os_value ID); OS_LIKE=$(os_value ID_LIKE); OS_NAME=$(os_value PRETTY_NAME)
OS_ID=${OS_ID:-unknown}; OS_LIKE=${OS_LIKE:-}; OS_NAME=${OS_NAME:-Linux}

like() {
    case " $OS_ID $OS_LIKE " in *" $1 "*) return 0 ;; esac
    return 1
}

detect_family() {
    case "$OS_ID" in
        arch|manjaro|endeavouros|garuda|artix|arcolinux|cachyos) echo arch; return ;;
        debian|ubuntu|linuxmint|pop|elementary|kali|raspbian|devuan|mx|zorin|neon) echo debian; return ;;
        fedora|rhel|centos|rocky|almalinux|ol|nobara) echo fedora; return ;;
        opensuse*|sles|suse|sles_sap) echo suse; return ;;
        alpine) echo alpine; return ;;
        void) echo void; return ;;
        gentoo|funtoo) echo gentoo; return ;;
        solus) echo solus; return ;;
        nixos) echo nix; return ;;
    esac
    if like arch; then echo arch; elif like debian; then echo debian
    elif like fedora || like rhel; then echo fedora
    elif like suse; then echo suse; elif like alpine; then echo alpine
    elif like void; then echo void; elif like gentoo; then echo gentoo
    else echo unknown; fi
}

FAMILY=$(detect_family)

find_arch_pkg() {
    if [ -n "$PACKAGE" ]; then printf '%s\n' "$PACKAGE"; return 0; fi
    local dir f matches
    for dir in "$ROOT/dist" "$ROOT/target/arch-pkg"; do
        [ -d "$dir" ] || continue
        matches=$(for f in "$dir"/foto-*.pkg.tar.zst; do [ -f "$f" ] && printf '%s\n' "$f"; done | sort -V)
        if [ -n "$matches" ]; then printf '%s\n' "$matches" | tail -n 1; return 0; fi
    done
}

version_lt() {
    [ "$1" != "$2" ] && [ "$(printf '%s\n%s\n' "$1" "$2" | sort -V | head -n 1)" = "$1" ]
}

rust_ready() {
    command -v cargo >/dev/null 2>&1 || return 1
    command -v rustc >/dev/null 2>&1 || return 1
    local ver
    ver=$(rustc --version 2>/dev/null | awk '{print $2}')
    [ -n "$ver" ] || return 1
    version_lt "$ver" "$MIN_RUST" && return 1
    return 0
}

ensure_rust() {
    if rust_ready; then
        return 0
    fi
    if command -v cargo >/dev/null 2>&1 && command -v rustc >/dev/null 2>&1; then
        say "Rust $(rustc --version 2>/dev/null | awk '{print $2}') is older than required $MIN_RUST; installing stable via rustup"
    else
        say "Cargo/Rust not found; installing stable Rust via rustup"
    fi
    if [ "${FOTO_SKIP_RUSTUP:-0}" = 1 ]; then
        echo "ERROR: FOTO_SKIP_RUSTUP=1 and Rust >= $MIN_RUST is not available" >&2
        return 1
    fi
    if [ "$DRY_RUN" -eq 1 ]; then
        if command -v rustup >/dev/null 2>&1; then
            echo "  [dry-run] rustup toolchain install stable --profile minimal && rustup default stable"
        else
            echo "  [dry-run] curl https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable"
        fi
        return 0
    fi
    if command -v rustup >/dev/null 2>&1; then
        rustup toolchain install stable --profile minimal
        rustup default stable
    else
        if command -v curl >/dev/null 2>&1; then
            curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable
        elif command -v wget >/dev/null 2>&1; then
            wget -qO- https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable
        else
            echo "ERROR: need curl or wget to install rustup" >&2
            return 1
        fi
        export PATH="$HOME/.cargo/bin:$PATH"
    fi
    rust_ready || { echo "ERROR: Rust installation did not produce cargo >= $MIN_RUST" >&2; return 1; }
}

deps_missing() {
    local missing=0
    command -v cc >/dev/null 2>&1 || missing=1
    if ! command -v pkg-config >/dev/null 2>&1; then
        missing=1
    else
        pkg-config --exists xkbcommon 2>/dev/null || missing=1
        if [ "$FEATURES" = full ]; then
            pkg-config --exists dav1d 2>/dev/null || missing=1
        fi
    fi
    # Shell convention: 0 means "yes, dependencies are missing".
    return $((1 - missing))
}

install_system_deps() {
    local pkgs=() extra=()
    case "$FAMILY" in
        arch)
            pkgs=(base-devel pkgconf libxkbcommon)
            [ "$FEATURES" = full ] && pkgs+=(dav1d)
            run_priv pacman -S --needed --noconfirm "${pkgs[@]}"
            ;;
        debian)
            pkgs=(build-essential pkg-config libxkbcommon-dev libwayland-dev)
            [ "$FEATURES" = full ] && extra=(libdav1d-dev)
            run_priv apt-get update
            run_priv apt-get install -y "${pkgs[@]}" "${extra[@]}"
            ;;
        fedora)
            pkgs=(gcc make pkgconf-pkg-config libxkbcommon-devel)
            [ "$FEATURES" = full ] && extra=(dav1d-devel)
            run_priv dnf install -y "${pkgs[@]}" "${extra[@]}"
            ;;
        suse)
            pkgs=(gcc make pkg-config libxkbcommon-devel)
            [ "$FEATURES" = full ] && extra=(libdav1d-devel)
            run_priv zypper --non-interactive install "${pkgs[@]}" "${extra[@]}"
            ;;
        alpine)
            pkgs=(build-base pkgconf libxkbcommon-dev)
            [ "$FEATURES" = full ] && extra=(dav1d-dev)
            run_priv apk add --no-cache "${pkgs[@]}" "${extra[@]}"
            ;;
        void)
            pkgs=(base-devel pkgconf libxkbcommon-devel)
            [ "$FEATURES" = full ] && extra=(dav1d-devel)
            run_priv xbps-install -Sy "${pkgs[@]}" "${extra[@]}"
            ;;
        gentoo)
            pkgs=(sys-devel/gcc dev-util/pkgconf x11-libs/libxkbcommon)
            [ "$FEATURES" = full ] && extra=(media-libs/dav1d)
            run_priv emerge --noreplace --ask=n "${pkgs[@]}" "${extra[@]}"
            ;;
        solus)
            pkgs=(system.devel pkgconf libxkbcommon-devel)
            [ "$FEATURES" = full ] && extra=(dav1d-devel)
            run_priv eopkg install -y "${pkgs[@]}" "${extra[@]}"
            ;;
        nix)
            warn "NixOS detected; skipping system package installation (prefer --method nix or a Nix shell)"
            return 0
            ;;
        *)
            warn "Unrecognized distribution '$OS_ID'; not auto-installing system packages."
            warn "Ensure a C compiler, pkg-config, libxkbcommon headers, and (for full) libdav1d headers are available."
            return 0
            ;;
    esac
}

install_arch() {
    local pkg
    pkg=$(find_arch_pkg)
    if [ -z "$pkg" ] || [ ! -f "$pkg" ]; then
        echo "ERROR: no Arch package found under dist/ or target/arch-pkg/; run scripts/package-arch.sh first" >&2
        return 1
    fi
    command -v pacman >/dev/null 2>&1 || { echo "ERROR: pacman not found" >&2; return 1; }
    say "Installing Arch package $pkg"
    run_priv pacman -U --noconfirm "$pkg"
}

install_nix() {
    command -v nix >/dev/null 2>&1 || { echo "ERROR: nix not found; use --method cargo" >&2; return 1; }
    say "Installing foto through the Nix profile from $ROOT"
    run_cmd nix profile install "path:$ROOT#foto"
}

install_cargo() {
    if [ "$NO_DEPS" -eq 0 ]; then
        if deps_missing; then
            say "Installing system build dependencies for $OS_NAME ($FAMILY)"
            if ! install_system_deps; then
                warn "System dependency installation failed; continuing with what is already available"
            fi
        else
            say "System build dependencies already present"
        fi
    else
        say "Skipping system dependency installation (--no-deps)"
    fi
    if [ "$FEATURES" = full ]; then
        if ! command -v pkg-config >/dev/null 2>&1 || ! pkg-config --exists dav1d 2>/dev/null; then
            if [ "$DRY_RUN" -eq 1 ]; then
                if [ "$NO_DEPS" -eq 1 ]; then
                    say "libdav1d not detected; plan uses rasi,config-kdl,svg-text (no AVIF)"
                    FEATURES=rasi,config-kdl,svg-text
                else
                    say "libdav1d not currently detected; it will be installed, or the build falls back to rasi,config-kdl,svg-text (no AVIF)"
                fi
            else
                warn "libdav1d/dav1d development files are missing; building without AVIF (features: rasi,config-kdl,svg-text)"
                FEATURES=rasi,config-kdl,svg-text
            fi
        fi
    fi
    ensure_rust
    local args=(install --path "$ROOT" --locked --root "$PREFIX" --force)
    if [ "$FEATURES" = full ]; then
        args+=(--features full)
    elif [ "$FEATURES" != core ]; then
        args+=(--features "$FEATURES")
    fi
    say "Building and installing foto from source (features: $FEATURES) into $PREFIX"
    run_cmd cargo "${args[@]}"
    if [ "$DRY_RUN" -eq 0 ]; then
        "$PREFIX/bin/foto" --version
        case ":$PATH:" in
            *":$PREFIX/bin:"*) ;;
            *) echo "NOTE: add $PREFIX/bin to your PATH to run 'foto'." ;;
        esac
    fi
}

choose_method() {
    if [ "$METHOD" != auto ]; then
        printf '%s\n' "$METHOD"
        return 0
    fi
    if [ "$FAMILY" = nix ] && command -v nix >/dev/null 2>&1; then
        printf 'nix\n'
    elif [ "$FAMILY" = arch ] && command -v pacman >/dev/null 2>&1 && [ -n "$(find_arch_pkg)" ]; then
        printf 'arch\n'
    else
        printf 'cargo\n'
    fi
}

resolve_source

CHOSEN=$(choose_method)

if [ "$DRY_RUN" -eq 0 ] && [ "$FAMILY" = nix ] && [ "$CHOSEN" != nix ]; then
    warn "NixOS without a usable nix command; a Cargo install may need extra runtime libraries (nix-ld or a nix shell)."
fi

say "Detected: $OS_NAME (id=$OS_ID, like='$OS_LIKE', family=$FAMILY, arch=$(uname -m))"
if [ "$DRY_RUN" -eq 1 ]; then
    say "Install method: $CHOSEN (dry-run)"
else
    say "Install method: $CHOSEN"
fi

case "$CHOSEN" in
    arch) install_arch ;;
    nix) install_nix ;;
    cargo) install_cargo ;;
esac

install_starter_config

say "Done. Run 'foto --version' to verify."
