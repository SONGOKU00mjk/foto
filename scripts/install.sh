#!/usr/bin/env bash
# foto multi-distro installer.
#
# Prebuilt GitHub Releases are tried first:
#   - Arch-like:   release Arch package with pacman -U
#   - Debian-like: release .deb with apt-get / dpkg
#   - Fedora-like: release .rpm with dnf / rpm
#   - other glibc x86_64 systems: portable tarball into ~/.local (or --prefix)
#   - NixOS:       nix profile install from the flake
# If no matching release is available, the installer falls back to a local
# package or builds from source with Cargo (installing dependencies and Rust
# through rustup when needed).
#
# Supply chain:
#   - Release assets are verified against the release's SHA256SUMS, and
#     SHA256SUMS itself is verified against an embedded SHA-256 pin
#     (RELEASE_SHA256SUMS_SHA256) for the default release. For other versions
#     or repositories, pass FOTO_RELEASE_SHA256SUMS_SHA256=<sha256> or
#     --allow-unverified-sum explicitly.
#   - The rustup installer (https://sh.rustup.rs) is downloaded to a temporary
#     file, verified against the embedded RUSTUP_INIT_SHA256 pin, and only then
#     run locally as "sh <file>" (it is never piped into a shell). Override the
#     pin with FOTO_RUSTUP_INIT_SHA256 and the URL with FOTO_RUSTUP_INIT_URL.
#   - Source archives and git clones come from --repo/FOTO_REPO_URL and are
#     extracted with tar --no-same-owner (no shell pipeline).
#
# Usage: scripts/install.sh [options]
#   --method auto|arch|deb|rpm|portable|nix|cargo
#                                  Force an install channel (default: auto)
#   --user                         Prefer the portable release in ~/.local (no root)
#   --prefix DIR                   Install root for portable/Cargo (default: ~/.local)
#   --core                         Build core features from source (release assets are full)
#   --no-release                   Skip GitHub Releases; use local packages or source
#   --release-version VERSION      Release version to download (default: 0.2.0)
#   --package PATH                 Install this local Arch package (Arch only; no download)
#   --repo URL                     Source repository and GitHub release slug
#   --no-deps                      Do not install runtime or build system dependencies
#   --no-config                    Do not create a starter ~/.config/foto/config.toml
#   --from-source                  Alias for --method cargo
#   --allow-unverified-sum         Proceed when SHA256SUMS has no pinned digest (custom
#                                  version/repo only; not recommended)
#   --dry-run                      Print the plan without downloading or changing anything
#   --help, -h                     Show this help
#
# Environment overrides: FOTO_VERSION, FOTO_RELEASE_BASE_URL, FOTO_REPO_URL,
# FOTO_SRC_DIR, FOTO_OS_RELEASE_FILE, FOTO_PREFIX, FOTO_SKIP_RUSTUP=1,
# FOTO_NO_RELEASE=1, FOTO_RELEASE_SHA256SUMS_SHA256, FOTO_RUSTUP_INIT_SHA256,
# FOTO_RUSTUP_INIT_URL, FOTO_ALLOW_UNVERIFIED_SUM=1.
set -euo pipefail

DEFAULT_VERSION=0.2.0
DEFAULT_REPO_URL=https://github.com/SONGOKU00mjk/foto.git
VERSION=${FOTO_VERSION:-$DEFAULT_VERSION}
REPO_URL=${FOTO_REPO_URL:-$DEFAULT_REPO_URL}
ROOT=""
CLONE_TMP=""
RELEASE_TMP=""
RUSTUP_TMP=""
# SHA-256 of the rustup-init.sh script at https://sh.rustup.rs. Obtain the
# current value with: curl -fsSL https://sh.rustup.rs | sha256sum
# rustup updates the script periodically; update this pin when refreshing the
# installer, or override with FOTO_RUSTUP_INIT_SHA256=<sha256>.
RUSTUP_INIT_URL=${FOTO_RUSTUP_INIT_URL:-https://sh.rustup.rs}
RUSTUP_INIT_SHA256=${FOTO_RUSTUP_INIT_SHA256:-ebecdaf415e016c8f33721c5f8fddcd6bfb50e35a571113ff581baa9de4283a1}
# SHA-256 of the SHA256SUMS asset published with the default release
# (v$DEFAULT_VERSION). Obtain with:
#   curl -fsSL https://github.com/SONGOKU00mjk/foto/releases/download/v$DEFAULT_VERSION/SHA256SUMS | sha256sum
# Update together with DEFAULT_VERSION when cutting a release. Override with
# FOTO_RELEASE_SHA256SUMS_SHA256 for custom releases/mirrors.
RELEASE_SHA256SUMS_SHA256=31dc8a3751824115132619b755576b7bc5a540d191496227360c39c319221937
# Effective pin: the env override when given, else the embedded pin only for
# the default release (default repo + DEFAULT_VERSION). A custom version or
# --repo therefore needs FOTO_RELEASE_SHA256SUMS_SHA256 or --allow-unverified-sum.
RELEASE_SUMS_PIN=""
RELEASE_BASE=""
METHOD=auto
PREFIX=${FOTO_PREFIX:-$HOME/.local}
FEATURES=full
DRY_RUN=0
NO_DEPS=0
NO_CONFIG=0
NO_RELEASE=${FOTO_NO_RELEASE:-0}
ALLOW_UNVERIFIED_SUM=${FOTO_ALLOW_UNVERIFIED_SUM:-0}
PREFER_PORTABLE=0
PACKAGE=""
MIN_RUST=1.88.0
OS_RELEASE=${FOTO_OS_RELEASE_FILE:-/etc/os-release}
MACHINE=$(uname -m)

usage() {
    cat <<'EOF'
foto multi-distro installer.

Downloads the matching prebuilt GitHub Release first, then falls back to a
local package or a source build:

  Arch-like      release Arch package  -> pacman -U
  Debian-like    release .deb          -> apt-get / dpkg
  Fedora-like    release .rpm          -> dnf / rpm
  other glibc    portable tarball      -> install into --prefix (default ~/.local)
  NixOS          nix profile install from the flake
  fallback       Cargo build from source (system deps + rustup when needed)

Usage: scripts/install.sh [options]
  --method auto|arch|deb|rpm|portable|nix|cargo
                                 Force an install channel (default: auto)
  --user                         Prefer the portable release in ~/.local (no root)
  --prefix DIR                   Install root for portable/Cargo (default: ~/.local)
  --core                         Build core features from source (release assets are full)
  --no-release                   Skip GitHub Releases; use local packages or source
  --release-version VERSION      Release version to download (default: 0.2.0)
  --package PATH                 Install this local Arch package (Arch only; no download)
  --repo URL                     Source repository and GitHub release slug
  --no-deps                      Do not install runtime or build system dependencies
  --no-config                    Do not create a starter ~/.config/foto/config.toml
  --from-source                  Alias for --method cargo
  --allow-unverified-sum         Proceed when SHA256SUMS has no pinned digest
                                 (custom version/repo only; not recommended)
  --dry-run                      Print the plan without downloading or changing anything
  --help, -h                     Show this help

Security:
  Release assets are verified against SHA256SUMS and SHA256SUMS is verified
  against an embedded SHA-256 pin for the default release. When Rust is missing,
  the rustup installer is downloaded to a temporary file, verified against the
  embedded RUSTUP_INIT_SHA256 pin, then run locally as "sh <file>" (never piped).

Environment overrides: FOTO_VERSION, FOTO_RELEASE_BASE_URL, FOTO_REPO_URL,
FOTO_SRC_DIR, FOTO_OS_RELEASE_FILE, FOTO_PREFIX, FOTO_SKIP_RUSTUP=1,
FOTO_NO_RELEASE=1, FOTO_RELEASE_SHA256SUMS_SHA256,
FOTO_RUSTUP_INIT_SHA256, FOTO_RUSTUP_INIT_URL, FOTO_ALLOW_UNVERIFIED_SUM=1.
EOF
}

while [ $# -gt 0 ]; do
    case "$1" in
        --method) METHOD=${2:?--method needs a value}; shift 2 ;;
        --method=*) METHOD=${1#*=}; shift ;;
        --prefix) PREFIX=${2:?--prefix needs a value}; shift 2 ;;
        --prefix=*) PREFIX=${1#*=}; shift ;;
        --core) FEATURES=core; shift ;;
        --no-deps) NO_DEPS=1; shift ;;
        --dry-run) DRY_RUN=1; shift ;;
        --package) PACKAGE=${2:?--package needs a value}; shift 2 ;;
        --package=*) PACKAGE=${1#*=}; shift ;;
        --repo) REPO_URL=${2:?--repo needs a value}; shift 2 ;;
        --repo=*) REPO_URL=${1#*=}; shift ;;
        --release-version) VERSION=${2:?--release-version needs a value}; shift 2 ;;
        --release-version=*) VERSION=${1#*=}; shift ;;
        --no-release) NO_RELEASE=1; shift ;;
        --user) PREFER_PORTABLE=1; shift ;;
        --no-config) NO_CONFIG=1; shift ;;
        --from-source) METHOD=cargo; shift ;;
        --allow-unverified-sum) ALLOW_UNVERIFIED_SUM=1; shift ;;
        --help|-h) usage; exit 0 ;;
        *) echo "install.sh: unknown option '$1'" >&2; usage >&2; exit 2 ;;
    esac
done

case "$METHOD" in auto|arch|deb|rpm|portable|nix|cargo) ;; *) echo "install.sh: invalid --method '$METHOD'" >&2; exit 2 ;; esac
case "$NO_RELEASE" in 0|1) ;; *) echo "install.sh: FOTO_NO_RELEASE must be 0 or 1" >&2; exit 2 ;; esac

if [ -n "${FOTO_RELEASE_SHA256SUMS_SHA256:-}" ]; then
    RELEASE_SUMS_PIN=$FOTO_RELEASE_SHA256SUMS_SHA256
elif [ "$VERSION" = "$DEFAULT_VERSION" ] && [ "$REPO_URL" = "$DEFAULT_REPO_URL" ]; then
    RELEASE_SUMS_PIN=$RELEASE_SHA256SUMS_SHA256
fi

cleanup() {
    if [ -n "$CLONE_TMP" ] && [ -d "$CLONE_TMP" ]; then rm -rf "$CLONE_TMP"; fi
    if [ -n "$RELEASE_TMP" ] && [ -d "$RELEASE_TMP" ]; then rm -rf "$RELEASE_TMP"; fi
    if [ -n "$RUSTUP_TMP" ] && [ -f "$RUSTUP_TMP" ]; then rm -f "$RUSTUP_TMP"; fi
    return 0
}
trap cleanup EXIT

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
        echo "ERROR: this step needs root or sudo/doas; use --user for a portable install in ~/.local, or --from-source for a user-local build, or rerun as root" >&2
        return 127
    fi
}

# ---------------------------------------------------------------------------
# Release helpers
# ---------------------------------------------------------------------------

repo_slug() {
    local url="$1"
    case "$url" in
        https://github.com/*|http://github.com/*|git@github.com:*) ;;
        *) return 1 ;;
    esac
    url=${url%.git}
    url=${url#https://github.com/}
    url=${url#http://github.com/}
    url=${url#git@github.com:}
    case "$url" in
        */*) printf '%s\n' "$url" ;;
        *) return 1 ;;
    esac
}

compute_release_base() {
    if [ -n "${FOTO_RELEASE_BASE_URL:-}" ]; then
        RELEASE_BASE=${FOTO_RELEASE_BASE_URL}
    else
        local slug=""
        slug=$(repo_slug "$REPO_URL" || true)
        if [ -n "$slug" ]; then
            RELEASE_BASE="https://github.com/$slug/releases/download/v$VERSION"
        else
            RELEASE_BASE="https://github.com/SONGOKU00mjk/foto/releases/download/v$VERSION"
        fi
    fi
    case "$RELEASE_BASE" in
        *://*) ;;
        /*) RELEASE_BASE="file://$RELEASE_BASE" ;;
    esac
    RELEASE_BASE=${RELEASE_BASE%/}
}

release_url() {
    printf '%s/%s\n' "$RELEASE_BASE" "$1"
}

release_asset_for() {
    case "$1" in
        arch) printf 'foto-%s-1-x86_64.pkg.tar.zst\n' "$VERSION" ;;
        deb) printf 'foto_%s-1_amd64.deb\n' "$VERSION" ;;
        rpm) printf 'foto-%s-1.x86_64.rpm\n' "$VERSION" ;;
        portable) printf 'foto-%s-x86_64-unknown-linux-gnu.tar.gz\n' "$VERSION" ;;
        *) return 1 ;;
    esac
}

can_use_release() {
    local method="$1"
    [ "$NO_RELEASE" -eq 0 ] || return 1
    [ "$FEATURES" = full ] || return 1
    [ -z "$PACKAGE" ] || return 1
    [ "$MACHINE" = x86_64 ] || return 1
    if [ "$method" = portable ] && { [ "$FAMILY" = alpine ] || [ "$FAMILY" = nix ] || is_musl; }; then
        return 1
    fi
    case "$method" in arch|deb|rpm|portable) return 0 ;; *) return 1 ;; esac
}

download_file() {
    local url="$1" dest="$2"
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL --retry 2 --connect-timeout 15 -o "$dest" "$url"
    elif command -v wget >/dev/null 2>&1; then
        wget -qO "$dest" "$url"
    else
        warn "curl or wget is required to download release assets"
        return 1
    fi
}

# Three layers of release verification:
#   1. Download SHA256SUMS from the release.
#   2. Authenticate SHA256SUMS itself: compare sha256(SHA256SUMS) with the
#      embedded RELEASE_SHA256SUMS_SHA256 pin. The pin covers the default
#      release (repo + DEFAULT_VERSION); a custom version/repo needs
#      FOTO_RELEASE_SHA256SUMS_SHA256=<hex> or --allow-unverified-sum.
#   3. Verify the downloaded asset's line in SHA256SUMS.
# Without step 2, an attacker who can replace the release asset can replace
# SHA256SUMS to match, so an unauthenticated checksum provides no integrity.
verify_release() {
    local dir="$1" asset="$2" line sums_sha asset_sha
    DOWNLOAD_VERIFIED=0
    if ! download_file "$(release_url SHA256SUMS)" "$dir/SHA256SUMS"; then
        warn "could not download release checksums (SHA256SUMS)"
        return 1
    fi
    if [ -z "$RELEASE_SUMS_PIN" ]; then
        if [ "$ALLOW_UNVERIFIED_SUM" -eq 1 ]; then
            warn "SHA256SUMS has no pinned digest for release v$VERSION ($REPO_URL); continuing because --allow-unverified-sum was given"
        else
            warn "SHA256SUMS is not authenticated for release v$VERSION (repo $REPO_URL): no embedded digest for this version"
            warn "set FOTO_RELEASE_SHA256SUMS_SHA256=<sha256-of-SHA256SUMS> or pass --allow-unverified-sum to proceed without the pin"
            return 1
        fi
    else
        sums_sha=$(sha256sum "$dir/SHA256SUMS" | awk '{print $1}')
        if [ "$sums_sha" != "$RELEASE_SUMS_PIN" ]; then
            warn "SHA256SUMS verification failed for release v$VERSION: checksum mismatch"
            warn "expected FOTO_RELEASE_SHA256SUMS_SHA256=$RELEASE_SUMS_PIN"
            warn "actual   sha256(SHA256SUMS)          =$sums_sha"
            warn "a different version/repo may need FOTO_RELEASE_SHA256SUMS_SHA256=<sha256>"
            return 1
        fi
        say "Verified SHA-256 of SHA256SUMS"
    fi
    line=$(awk -v f="$asset" '$2 == f || $2 == "*" f { print; exit }' "$dir/SHA256SUMS")
    if [ -z "$line" ]; then
        warn "no SHA256SUMS entry for $asset"
        return 1
    fi
    if ! (cd "$dir" && printf '%s\n' "$line" | sha256sum -c - >/dev/null 2>&1); then
        warn "SHA-256 verification failed for $asset"
        return 1
    fi
    asset_sha=$(printf '%s\n' "$line" | awk '{print $1}')
    DOWNLOAD_VERIFIED=1
    VERIFIED_ASSET_SHA256=$asset_sha
    say "Verified SHA-256 checksum for $asset"
}

release_plan() {
    local method="$1" asset="$2" dir="/tmp/foto-release"
    say "Release source: $(release_url "$asset")"
    echo "  [dry-run] download $asset and SHA256SUMS"
    if [ -n "$RELEASE_SUMS_PIN" ]; then
        echo "  [dry-run] verify SHA256SUMS SHA-256 against the embedded pin, then verify $asset"
    else
        echo "  [dry-run] WARNING: no pinned SHA256SUMS digest for v$VERSION; verification needs FOTO_RELEASE_SHA256SUMS_SHA256 or --allow-unverified-sum"
    fi
    case "$method" in
        arch) echo "  [dry-run] sudo pacman -U --noconfirm $dir/$asset" ;;
        deb)
            if [ "$FAMILY" = debian ] && command -v apt-get >/dev/null 2>&1; then
                echo "  [dry-run] sudo env DEBIAN_FRONTEND=noninteractive apt-get install -y $dir/$asset"
            else
                echo "  [dry-run] sudo dpkg -i $dir/$asset"
            fi
            ;;
        rpm)
            if [ "$FAMILY" = fedora ] && command -v dnf >/dev/null 2>&1; then
                echo "  [dry-run] sudo dnf install -y $dir/$asset"
            else
                echo "  [dry-run] sudo rpm -U --replacepkgs $dir/$asset"
            fi
            ;;
        portable)
            echo "  [dry-run] extract $asset with tar --no-same-owner"
            echo "  [dry-run] install -m 755 foto $PREFIX/bin/foto"
            echo "  [dry-run] install docs, assets/fonts, examples/rofi, scripts/modi-demo.sh, config examples and license under $PREFIX/share/doc/foto"
            echo "  [dry-run] install licenses to $PREFIX/share/licenses/foto"
            ;;
    esac
    if [ "$DRY_RUN" -eq 1 ]; then
        echo "  [dry-run] fallback: local package or source build if the release download fails"
    fi
}

install_portable() {
    local root="$1" f
    run_cmd mkdir -p "$PREFIX/bin" "$PREFIX/share/doc/foto" "$PREFIX/share/licenses/foto"
    run_cmd install -m 755 "$root/foto" "$PREFIX/bin/foto"
    for f in README.md config.example.toml config.example.kdl; do
        if [ -f "$root/$f" ]; then
            run_cmd install -m 644 "$root/$f" "$PREFIX/share/doc/foto/$f"
        fi
    done
    if [ -f "$root/LICENSE" ]; then
        run_cmd install -m 644 "$root/LICENSE" "$PREFIX/share/licenses/foto/LICENSE"
        run_cmd install -m 644 "$root/LICENSE" "$PREFIX/share/doc/foto/LICENSE"
    fi
    if [ -d "$root/docs" ]; then
        run_cmd mkdir -p "$PREFIX/share/doc/foto/docs"
        run_cmd cp -R "$root/docs/." "$PREFIX/share/doc/foto/docs/"
    fi
    if [ -d "$root/assets/fonts" ]; then
        run_cmd mkdir -p "$PREFIX/share/doc/foto/assets/fonts"
        run_cmd cp -R "$root/assets/fonts/." "$PREFIX/share/doc/foto/assets/fonts/"
    fi
    if [ -f "$root/scripts/modi-demo.sh" ]; then
        run_cmd mkdir -p "$PREFIX/share/doc/foto/scripts"
        run_cmd install -m 755 "$root/scripts/modi-demo.sh" "$PREFIX/share/doc/foto/scripts/modi-demo.sh"
    fi
    if [ -d "$root/examples/rofi" ]; then
        run_cmd mkdir -p "$PREFIX/share/doc/foto/examples/rofi"
        run_cmd cp -R "$root/examples/rofi/." "$PREFIX/share/doc/foto/examples/rofi/"
    fi
    if [ "$DRY_RUN" -eq 0 ]; then
        if "$PREFIX/bin/foto" --version; then
            case ":$PATH:" in
                *":$PREFIX/bin:"*) ;;
                *) echo "NOTE: add $PREFIX/bin to your PATH to run 'foto'." ;;
            esac
        else
            warn "foto was installed to $PREFIX/bin/foto but failed to start; runtime libraries (libxkbcommon, libdav1d) may be missing"
            return 1
        fi
    fi
    return 0
}

# Verify a package-installed /usr/bin/foto and repair missing runtime libraries
# if the binary cannot start. Local Arch packages and release packages use the
# same check; portable installs verify $PREFIX/bin/foto in install_portable.
verify_package_binary() {
    [ "$DRY_RUN" -eq 0 ] || return 0
    local bin=/usr/bin/foto
    if [ -x "$bin" ]; then
        if ! "$bin" --version >/dev/null 2>&1; then
            warn "installed /usr/bin/foto failed to start; checking runtime dependencies"
            install_runtime_deps || return 1
            if ! "$bin" --version >/dev/null 2>&1; then
                warn "installed /usr/bin/foto still cannot start; install libxkbcommon and libdav1d manually"
                return 1
            fi
        fi
    fi
    return 0
}

install_release() {
    local method="$1" asset dir root
    asset=$(release_asset_for "$method") || return 1
    RELEASE_TMP=$(mktemp -d "${TMPDIR:-/tmp}/foto-release.XXXXXX")
    dir="$RELEASE_TMP"
    say "Downloading $asset (release v$VERSION)"
    download_file "$(release_url "$asset")" "$dir/$asset" || { warn "download of $asset failed"; return 1; }
    verify_release "$dir" "$asset" || return 1
    case "$method" in
        arch)
            command -v pacman >/dev/null 2>&1 || { warn "pacman not found"; return 1; }
            run_priv pacman -U --noconfirm "$dir/$asset" || return 1
            ;;
        deb)
            if command -v apt-get >/dev/null 2>&1; then
                run_priv env DEBIAN_FRONTEND=noninteractive apt-get install -y "$dir/$asset" || return 1
            elif command -v dpkg >/dev/null 2>&1; then
                run_priv dpkg -i "$dir/$asset" || return 1
            else
                warn "neither apt-get nor dpkg found"; return 1
            fi
            ;;
        rpm)
            if command -v dnf >/dev/null 2>&1; then
                run_priv dnf install -y "$dir/$asset" || return 1
            elif command -v yum >/dev/null 2>&1; then
                run_priv yum install -y "$dir/$asset" || return 1
            elif command -v rpm >/dev/null 2>&1; then
                run_priv rpm -U --replacepkgs "$dir/$asset" || return 1
            else
                warn "no dnf, yum or rpm found"; return 1
            fi
            ;;
        portable)
            run_cmd mkdir -p "$dir/extract"
            tar --no-same-owner --no-same-permissions -xzf "$dir/$asset" -C "$dir/extract" ||
                { warn "could not extract $asset"; return 1; }
            root="$dir/extract/foto-$VERSION-x86_64-unknown-linux-gnu"
            if [ ! -f "$root/foto" ]; then
                root=$(find "$dir/extract" -maxdepth 2 -name foto -type f 2>/dev/null | head -n 1)
                [ -n "$root" ] && root=$(dirname "$root")
            fi
            if [ -z "$root" ] || [ ! -f "$root/foto" ]; then
                warn "portable archive did not contain a foto binary"; return 1
            fi
            ROOT="$root"
            install_portable "$root" || return 1
            ;;
    esac
    # Package installs normally pull runtime libraries themselves; verify the
    # installed binary and repair missing libraries if needed.
    if [ "$method" != portable ]; then
        verify_package_binary || return 1
    fi
    return 0
}

# ---------------------------------------------------------------------------
# Source and local-package helpers
# ---------------------------------------------------------------------------

resolve_source() {
    if [ -n "$ROOT" ] && [ -f "$ROOT/Cargo.toml" ]; then return 0; fi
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
    if [ "$DRY_RUN" -eq 1 ]; then
        ROOT="/tmp/foto-dry-run-placeholder"
        say "Fetch plan (dry-run): no local checkout found; sources would come from $REPO_URL"
        echo "  [dry-run] git clone --depth 1 $REPO_URL <tmp>/foto"
        echo "  [dry-run] or download ${REPO_URL%.git}/archive/refs/heads/main.tar.gz"
        echo "  [dry-run] using placeholder checkout $ROOT for the cargo plan"
        return 0
    fi
    say "Fetching foto sources from $REPO_URL"
    CLONE_TMP=$(mktemp -d "${TMPDIR:-/tmp}/foto-install.XXXXXX")
    if command -v git >/dev/null 2>&1; then
        if run_cmd git clone --depth 1 "$REPO_URL" "$CLONE_TMP/foto"; then
            ROOT="$CLONE_TMP/foto"
            return 0
        fi
    fi
    local archive="${REPO_URL%.git}/archive/refs/heads/main.tar.gz"
    local tarball="$CLONE_TMP/foto-src.tar.gz"
    if [ "$DRY_RUN" -eq 1 ]; then
        echo "  [dry-run] download $archive to a temp file and extract it with tar --no-same-owner"
        ROOT="$CLONE_TMP/foto-main"
        return 0
    fi
    if download_file "$archive" "$tarball" && [ -s "$tarball" ]; then
        if tar --no-same-owner --no-same-permissions -xzf "$tarball" -C "$CLONE_TMP"; then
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
    local template=""
    if [ -f "$target" ]; then
        say "Keeping existing config: $target"
        return 0
    fi
    if [ -n "$ROOT" ] && [ -f "$ROOT/config.example.toml" ]; then
        template="$ROOT/config.example.toml"
    elif [ -f /usr/share/doc/foto/config.example.toml ]; then
        template=/usr/share/doc/foto/config.example.toml
    fi
    if [ -z "$template" ]; then
        if [ "$DRY_RUN" -eq 1 ]; then
            echo "  [dry-run] install starter config to $target (if absent)"
            return 0
        fi
        warn "config.example.toml not found in the release or installed docs; skipping starter config"
        return 0
    fi
    if [ "$DRY_RUN" -eq 1 ]; then
        echo "  [dry-run] install starter config to $target (if absent)"
        return 0
    fi
    mkdir -p "$config_dir"
    cp "$template" "$target"
    say "Starter config written to $target (edit to taste)"
}

find_arch_pkg() {
    if [ -n "$PACKAGE" ]; then printf '%s\n' "$PACKAGE"; return 0; fi
    local dir f matches
    for dir in "${ROOT:-}/target/arch-pkg"; do
        [ -d "$dir" ] || continue
        matches=$(for f in "$dir"/foto-*.pkg.tar.zst; do
            [ -f "$f" ] || continue
            case "$f" in *-"$MACHINE".pkg.tar.zst) printf '%s\n' "$f" ;; esac
        done | sort -V)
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
    if rust_ready; then return 0; fi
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
            echo "  [dry-run] download $RUSTUP_INIT_URL to a temp file"
            echo "  [dry-run] verify its SHA-256 against the embedded RUSTUP_INIT_SHA256 pin (override: FOTO_RUSTUP_INIT_SHA256)"
            echo "  [dry-run] sh <temp-file> -y --profile minimal --default-toolchain stable  (no pipe)"
        fi
        return 0
    fi
    if command -v rustup >/dev/null 2>&1; then
        rustup toolchain install stable --profile minimal
        rustup default stable
    else
        if ! command -v curl >/dev/null 2>&1 && ! command -v wget >/dev/null 2>&1; then
            echo "ERROR: need curl or wget to install rustup" >&2
            return 1
        fi
        if [ -z "$RUSTUP_INIT_SHA256" ]; then
            echo "ERROR: no RUSTUP_INIT_SHA256 pin is set for the rustup installer; refusing to run an unverified download" >&2
            return 1
        fi
        RUSTUP_TMP=$(mktemp "${TMPDIR:-/tmp}/foto-rustup-init.XXXXXX")
        say "Downloading rustup installer from $RUSTUP_INIT_URL"
        if ! download_file "$RUSTUP_INIT_URL" "$RUSTUP_TMP"; then
            echo "ERROR: could not download the rustup installer from $RUSTUP_INIT_URL" >&2
            return 1
        fi
        local rustup_sha
        rustup_sha=$(sha256sum "$RUSTUP_TMP" | awk '{print $1}')
        if [ "$rustup_sha" != "$RUSTUP_INIT_SHA256" ]; then
            echo "ERROR: rustup installer SHA-256 verification failed: expected $RUSTUP_INIT_SHA256, got $rustup_sha" >&2
            echo "       if rustup intentionally updated sh.rustup.rs, update RUSTUP_INIT_SHA256 in scripts/install.sh" >&2
            echo "       (curl -fsSL https://sh.rustup.rs | sha256sum); or set FOTO_RUSTUP_INIT_SHA256=<sha256> for a mirror" >&2
            return 1
        fi
        say "Verified rustup installer SHA-256; running it locally"
        sh "$RUSTUP_TMP" -y --profile minimal --default-toolchain stable
        rm -f "$RUSTUP_TMP"
        RUSTUP_TMP=""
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
    # Shell convention: 0 means dependencies are missing.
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
    if [ -n "$PACKAGE" ]; then
        pkg=$PACKAGE
        if [ ! -f "$pkg" ]; then
            echo "ERROR: --package file not found: $pkg" >&2
            return 1
        fi
    else
        resolve_source || return 1
        pkg=$(find_arch_pkg)
        if [ -z "$pkg" ] || [ ! -f "$pkg" ]; then
            echo "ERROR: no local Arch package found under target/arch-pkg/; use the prebuilt release (omit --no-release) or run scripts/package-arch.sh first" >&2
            return 1
        fi
    fi
    if [ "$DRY_RUN" -eq 0 ]; then
        command -v pacman >/dev/null 2>&1 || { echo "ERROR: pacman not found" >&2; return 1; }
    fi
    # Local packages declare their runtime dependencies, but a missing library
    # still needs --no-deps semantics (warn and continue) and post-install
    # verification, matching the release package paths.
    install_runtime_deps || return 1
    say "Installing local Arch package $pkg"
    run_priv pacman -U --noconfirm "$pkg" || return 1
    verify_package_binary || return 1
}

install_nix() {
    command -v nix >/dev/null 2>&1 || { echo "ERROR: nix not found; use --method cargo or --user" >&2; return 1; }
    local ref=""
    if [ -n "${FOTO_SRC_DIR:-}" ] && [ -f "${FOTO_SRC_DIR:-}/Cargo.toml" ]; then
        ref="path:$(cd "$FOTO_SRC_DIR" && pwd)"
    elif [ -n "$ROOT" ] && [ -f "$ROOT/Cargo.toml" ]; then
        ref="path:$ROOT"
    else
        local slug=""
        slug=$(repo_slug "$REPO_URL" || true)
        if [ -n "$slug" ]; then
            ref="github:$slug"
        else
            resolve_source || return 1
            ref="path:$ROOT"
        fi
    fi
    say "Installing foto through the Nix profile from $ref"
    run_cmd nix profile install "$ref#foto"
}

install_cargo() {
    resolve_source || return 1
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

# ---------------------------------------------------------------------------
# Detection
# ---------------------------------------------------------------------------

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

# A local Arch package is installed as-is: no release download and no source
# checkout. Reject incompatible requests early with a clear error.
if [ -n "$PACKAGE" ]; then
    if [ "$METHOD" = auto ]; then
        METHOD=arch
    fi
    if [ "$METHOD" != arch ]; then
        echo "ERROR: --package installs a local Arch package and requires --method arch (got --method $METHOD)" >&2
        exit 2
    fi
    if [ "$FAMILY" != arch ]; then
        echo "ERROR: --package requires an Arch-family system, but detected $OS_NAME (family=$FAMILY)" >&2
        exit 2
    fi
    if [ ! -f "$PACKAGE" ]; then
        echo "ERROR: --package file not found: $PACKAGE" >&2
        exit 2
    fi
fi

is_musl() {
    if command -v ldd >/dev/null 2>&1; then
        ldd --version 2>&1 | grep -qi musl && return 0
    fi
    return 1
}

lib_present() {
    local soname="$1"
    if command -v ldconfig >/dev/null 2>&1; then
        local libs
        libs=$(ldconfig -p 2>/dev/null || true)
        case "$libs" in *"$soname"*) return 0 ;; esac
        return 1
    fi
    local dir
    for dir in /usr/lib /usr/lib64 /usr/lib/x86_64-linux-gnu /lib /lib64 /lib/x86_64-linux-gnu; do
        [ -e "$dir/$soname" ] && return 0
    done
    return 1
}

runtime_deps_missing() {
    lib_present libxkbcommon.so.0 || return 0
    if [ "$FEATURES" = full ]; then
        lib_present libdav1d.so.7 || return 0
    fi
    return 1
}

# Detect missing shared-library dependencies and install them with the
# distribution's package manager. Called before every release install so
# prebuilt packages and the portable tarball work on minimal systems.
install_runtime_deps() {
    local missing=() pkgs=() caps=() query=() c
    runtime_deps_missing || { say "Runtime dependencies already present"; return 0; }
    lib_present libxkbcommon.so.0 || missing+=(libxkbcommon)
    if [ "$FEATURES" = full ] && ! lib_present libdav1d.so.7; then
        missing+=(libdav1d)
    fi
    if [ "$NO_DEPS" -eq 1 ]; then
        # Package managers install declared runtime dependencies themselves, and
        # portable/package installs verify the binary afterwards, so a warning
        # must not abort the install plan.
        warn "Runtime dependencies are missing (${missing[*]}) and --no-deps was given; skipping runtime dependency installation and continuing"
        return 0
    fi
    say "Missing runtime dependencies: ${missing[*]}"
    case "$FAMILY" in
        arch)
            pkgs=(libxkbcommon)
            [ "$FEATURES" = full ] && pkgs+=(dav1d)
            run_priv pacman -S --needed --noconfirm "${pkgs[@]}"
            ;;
        debian)
            pkgs=(libxkbcommon0)
            [ "$FEATURES" = full ] && pkgs+=(libdav1d7)
            run_priv apt-get update
            run_priv apt-get install -y "${pkgs[@]}"
            ;;
        fedora)
            pkgs=(libxkbcommon)
            [ "$FEATURES" = full ] && pkgs+=(dav1d)
            run_priv dnf install -y "${pkgs[@]}"
            ;;
        suse)
            caps=(libxkbcommon.so.0)
            [ "$FEATURES" = full ] && caps+=(libdav1d.so.7)
            for c in "${caps[@]}"; do query+=("${c}()(64bit)"); done
            if ! run_priv zypper --non-interactive install "${query[@]}"; then
                pkgs=(libxkbcommon1)
                [ "$FEATURES" = full ] && pkgs+=(libdav1d7)
                run_priv zypper --non-interactive install "${pkgs[@]}"
            fi
            ;;
        void)
            pkgs=(libxkbcommon)
            [ "$FEATURES" = full ] && pkgs+=(dav1d)
            run_priv xbps-install -Sy "${pkgs[@]}"
            ;;
        gentoo)
            pkgs=(x11-libs/libxkbcommon)
            [ "$FEATURES" = full ] && pkgs+=(media-libs/dav1d)
            run_priv emerge --noreplace --ask=n "${pkgs[@]}"
            ;;
        solus)
            pkgs=(libxkbcommon)
            [ "$FEATURES" = full ] && pkgs+=(dav1d)
            run_priv eopkg install -y "${pkgs[@]}"
            ;;
        alpine)
            pkgs=(libxkbcommon)
            [ "$FEATURES" = full ] && pkgs+=(dav1d)
            run_priv apk add --no-cache "${pkgs[@]}"
            ;;
        nix)
            warn "NixOS: provide libxkbcommon and dav1d through your Nix environment (for example: nix-shell -p libxkbcommon dav1d) or use the Nix flake."
            [ "$DRY_RUN" -eq 1 ] && return 0
            return 1
            ;;
        *)
            warn "Unrecognized distribution '$OS_ID'; install libxkbcommon and libdav1d (for AVIF) manually, or use --from-source."
            [ "$DRY_RUN" -eq 1 ] && return 0
            return 1
            ;;
    esac
    [ "$DRY_RUN" -eq 1 ] && return 0
    if runtime_deps_missing; then
        warn "runtime dependencies are still missing after installation; install libxkbcommon and libdav1d manually"
        return 1
    fi
    say "Runtime dependencies installed"
    return 0
}

choose_method() {
    if [ "$METHOD" != auto ]; then
        printf '%s\n' "$METHOD"
        return 0
    fi
    if [ "$FEATURES" != full ]; then
        printf 'cargo\n'
        return 0
    fi
    if [ "$FAMILY" = nix ] && command -v nix >/dev/null 2>&1; then
        printf 'nix\n'
    elif [ "$PREFER_PORTABLE" -eq 1 ]; then
        if [ "$MACHINE" = x86_64 ] && [ "$FAMILY" != alpine ] && ! is_musl; then
            printf 'portable\n'
        else
            printf 'cargo\n'
        fi
    elif [ "$FAMILY" = arch ] && command -v pacman >/dev/null 2>&1; then
        printf 'arch\n'
    elif [ "$FAMILY" = debian ] && { command -v apt-get >/dev/null 2>&1 || command -v dpkg >/dev/null 2>&1; }; then
        printf 'deb\n'
    elif [ "$FAMILY" = fedora ] && { command -v dnf >/dev/null 2>&1 || command -v rpm >/dev/null 2>&1; }; then
        printf 'rpm\n'
    elif [ "$MACHINE" = x86_64 ] && [ "$FAMILY" != alpine ] && [ "$FAMILY" != nix ] && ! is_musl; then
        printf 'portable\n'
    else
        printf 'cargo\n'
    fi
}

# ---------------------------------------------------------------------------
# Main
# ---------------------------------------------------------------------------

compute_release_base
CHOSEN=$(choose_method)

say "Detected: $OS_NAME (id=$OS_ID, like='$OS_LIKE', family=$FAMILY, arch=$MACHINE)"

if can_use_release "$CHOSEN"; then
    ASSET=$(release_asset_for "$CHOSEN")
    if [ "$DRY_RUN" -eq 1 ]; then
        say "Install method: $CHOSEN (prebuilt release v$VERSION, dry-run)"
        install_runtime_deps
        release_plan "$CHOSEN" "$ASSET"
        install_starter_config
        exit 0
    fi
    say "Install method: $CHOSEN (prebuilt release v$VERSION)"
    if install_runtime_deps && install_release "$CHOSEN"; then
        install_starter_config
        say "Done. Run 'foto --version' to verify."
        exit 0
    fi
    if [ "$METHOD" != auto ]; then
        echo "ERROR: could not install the prebuilt $CHOSEN release. Try --from-source, --no-release, or download the assets from the GitHub Releases page." >&2
        exit 1
    fi
    warn "Prebuilt release install failed; falling back to a source/local installation"
    CHOSEN=cargo
fi

# Explicit non-source channels cannot proceed without a release.
if [ "$METHOD" != auto ] && [ "$CHOSEN" != nix ] && [ "$CHOSEN" != arch ] && [ "$CHOSEN" != cargo ]; then
    echo "ERROR: --method $CHOSEN requires a matching prebuilt release (x86_64, full features, and no --no-release); use --from-source, --user, or --no-release with a local package." >&2
    exit 1
fi

# Without a release, auto mode only uses a local Arch package or builds from source.
if [ "$METHOD" = auto ]; then
    if [ "$CHOSEN" = arch ] && [ -z "$PACKAGE" ]; then
        resolve_source || exit 1
        if [ -z "$(find_arch_pkg)" ]; then
            CHOSEN=cargo
        fi
    fi
    case "$CHOSEN" in
        arch|nix|cargo) ;;
        *) CHOSEN=cargo ;;
    esac
fi

if [ "$DRY_RUN" -eq 1 ]; then
    say "Install method: $CHOSEN (dry-run)"
else
    say "Install method: $CHOSEN"
fi

if [ "$FAMILY" = nix ] && [ "$CHOSEN" != nix ] && [ "$DRY_RUN" -eq 0 ]; then
    warn "NixOS without a usable nix command; a Cargo install may need extra runtime libraries (nix-ld or a nix shell)."
fi

case "$CHOSEN" in
    nix)
        install_nix
        ;;
    arch)
        install_arch
        ;;
    cargo)
        if [ "$METHOD" = auto ] && [ "$PREFER_PORTABLE" -eq 0 ] && [ "$FEATURES" = full ] && [ "$FAMILY" = arch ] && command -v pacman >/dev/null 2>&1; then
            resolve_source || exit 1
            if [ -n "$(find_arch_pkg)" ]; then
                say "Using local Arch package from the checkout"
                install_arch
                install_starter_config
                say "Done. Run 'foto --version' to verify."
                exit 0
            fi
        fi
        install_cargo
        ;;
esac

install_starter_config
say "Done. Run 'foto --version' to verify."
