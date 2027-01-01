#!/usr/bin/env bash
# Build all prebuilt release assets into target/release-assets/:
#   - Arch package (via scripts/package-arch.sh, staged in target/arch-pkg/)
#   - portable x86_64 glibc tarball
#   - Debian .deb and RPM packages (via nfpm and packaging/nfpm.yaml)
#   - SHA256SUMS covering every asset except itself
#
# Requirements: cargo, makepkg, tar, curl, sha256sum; nfpm 2.x is downloaded
# into target/nfpm/ if not already present (override with NFPM=/path/to/nfpm).
#
# Supply chain:
#   - The Arch package is built from the working tree by scripts/package-arch.sh.
#   - The nfpm tarball URL is pinned to NFPM_VERSION and its SHA-256 is pinned
#     in NFPM_SHA256 below; the tarball is verified before extraction and the
#     binary is never executed until verification passes. To bump nfpm, update
#     NFPM_VERSION and NFPM_SHA256 together (for example with
#     `curl -fsSL <url> | sha256sum`); NFPM_SHA256=... in the environment
#     overrides the pin for a deliberate local build or mirror.
set -euo pipefail
cd "$(dirname "$0")/.."
ROOT=$PWD

if [ -z "${CARGO_HOME:-}" ] && [ -d "$ROOT/.cargo-home" ]; then
    export CARGO_HOME="$ROOT/.cargo-home"
fi

VERSION=$(awk -F'"' '/^version = / { print $2; exit }' Cargo.toml)
SCRIPT_VERSION=$(sed -n 's/^DEFAULT_VERSION=//p' scripts/install.sh | head -n 1)
if [ "$VERSION" != "$SCRIPT_VERSION" ]; then
    echo "ERROR: Cargo.toml version ($VERSION) does not match DEFAULT_VERSION in scripts/install.sh ($SCRIPT_VERSION)" >&2
    exit 1
fi

ASSETS="$ROOT/target/release-assets"
rm -rf "$ASSETS"
mkdir -p "$ASSETS"

say() { printf '==> %s\n' "$*"; }

say "Building full-feature binary"
cargo build --release --locked --features full --bin foto

say "Building Arch package"
"$ROOT/scripts/package-arch.sh" >/dev/null
ARCH_PKG=$(ls -1 "$ROOT"/target/arch-pkg/foto-"$VERSION"-*.pkg.tar.zst | head -n 1)
[ -f "$ARCH_PKG" ] || { echo "ERROR: Arch package was not produced" >&2; exit 1; }
cp "$ARCH_PKG" "$ASSETS/"

say "Building portable tarball"
STAGE=$(mktemp -d "${TMPDIR:-/tmp}/foto-release-stage.XXXXXX")
trap 'rm -rf "$STAGE"' EXIT
NAME="foto-$VERSION-x86_64-unknown-linux-gnu"
mkdir -p "$STAGE/$NAME/examples" "$STAGE/$NAME/assets" "$STAGE/$NAME/scripts"
cp "$ROOT/target/release/foto" "$ROOT/README.md" "$ROOT/LICENSE" \
   "$ROOT/config.example.toml" "$ROOT/config.example.kdl" "$STAGE/$NAME/"
cp -R "$ROOT/docs" "$STAGE/$NAME/docs"
cp -R "$ROOT/assets/fonts" "$STAGE/$NAME/assets/fonts"
cp "$ROOT/scripts/modi-demo.sh" "$STAGE/$NAME/scripts/modi-demo.sh"
cp -R "$ROOT/examples/rofi" "$STAGE/$NAME/examples/rofi"
tar --sort=name --owner=0 --group=0 --numeric-owner \
    -czf "$ASSETS/$NAME.tar.gz" -C "$STAGE" "$NAME"

# nfpm release pin. When changing NFPM_VERSION, update NFPM_SHA256 to the
# SHA-256 of the matching nfpm_<version>_Linux_x86_64.tar.gz asset:
#   curl -fsSL -o /tmp/nfpm.tar.gz https://github.com/goreleaser/nfpm/releases/download/v2.49.2/nfpm_2.49.2_Linux_x86_64.tar.gz
#   sha256sum /tmp/nfpm.tar.gz
# (the URL in that command is the same one constructed below). The env
# override NFPM_SHA256=... exists for mirrors/local builds; it still requires
# the tarball to match the supplied digest.
NFPM_VERSION=${NFPM_VERSION:-2.49.2}
NFPM_SHA256=${NFPM_SHA256:-494554fc9105c0bcea5c5e8e6cb9b4ac155ff5b22f27501c9e9e8d8803ca1c15}
NFPM_BIN=${NFPM:-$ROOT/target/nfpm/nfpm}
if [ ! -x "$NFPM_BIN" ]; then
    case "$NFPM_BIN" in
        "$ROOT/target/nfpm/nfpm") ;;
        *)
            echo "ERROR: NFPM=$NFPM_BIN does not exist or is not executable; unset NFPM to download the pinned tarball or point it at an nfpm binary" >&2
            exit 1
            ;;
    esac
    say "Fetching nfpm $NFPM_VERSION"
    mkdir -p "$ROOT/target/nfpm"
    url="https://github.com/goreleaser/nfpm/releases/download/v$NFPM_VERSION/nfpm_${NFPM_VERSION}_Linux_x86_64.tar.gz"
    nfpm_tarball="$ROOT/target/nfpm/nfpm.tar.gz"
    curl -fsSL --retry 2 -o "$nfpm_tarball" "$url"
    if ! printf '%s  %s\n' "$NFPM_SHA256" "$nfpm_tarball" | sha256sum -c - >/dev/null 2>&1; then
        rm -f "$nfpm_tarball"
        echo "ERROR: nfpm tarball SHA-256 verification failed for $url" >&2
        echo "       expected NFPM_SHA256=$NFPM_SHA256; update the pin in scripts/package-release.sh when bumping NFPM_VERSION" >&2
        exit 1
    fi
    say "Verified nfpm tarball SHA-256"
    tar -xzf "$nfpm_tarball" -C "$ROOT/target/nfpm" nfpm
    chmod 755 "$NFPM_BIN"
fi

say "Building .deb and .rpm packages with nfpm"
VERSION="$VERSION" "$NFPM_BIN" package --config "$ROOT/packaging/nfpm.yaml" --packager deb --target "$ASSETS/"
VERSION="$VERSION" "$NFPM_BIN" package --config "$ROOT/packaging/nfpm.yaml" --packager rpm --target "$ASSETS/"

# Keep only the expected release artifacts in the checksum file.
(cd "$ASSETS" && sha256sum foto-*.pkg.tar.zst foto_*_amd64.deb foto-*.rpm foto-*.tar.gz > SHA256SUMS)

say "Release assets in target/release-assets/"
ls -lh "$ASSETS"
cat "$ASSETS/SHA256SUMS"
PIN=$(sha256sum "$ASSETS/SHA256SUMS" | awk '{print $1}')
say "SHA256SUMS SHA-256: $PIN"
say "1. Set RELEASE_SHA256SUMS_SHA256=$PIN in scripts/install.sh and commit it."
say "2. Publish: git tag -a v$VERSION -m \"foto $VERSION\" && git push origin main --tags"
say "3.          gh release create v$VERSION target/release-assets/* --title \"foto $VERSION\" --notes-file <notes>"
