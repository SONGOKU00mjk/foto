#!/usr/bin/env bash
# Build all prebuilt release assets into target/release-assets/:
#   - Arch package (via scripts/package-arch.sh, copied from dist/)
#   - portable x86_64 glibc tarball
#   - Debian .deb and RPM packages (via nfpm and packaging/nfpm.yaml)
#   - SHA256SUMS covering every asset except itself
#
# Requirements: cargo, makepkg, tar, curl; nfpm 2.x is downloaded into
# target/nfpm/ if not already present (override with NFPM=/path/to/nfpm).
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
ARCH_PKG=$(ls -1 "$ROOT"/dist/foto-"$VERSION"-*.pkg.tar.zst | head -n 1)
[ -f "$ARCH_PKG" ] || { echo "ERROR: Arch package was not produced" >&2; exit 1; }
cp "$ARCH_PKG" "$ASSETS/"
(cd "$ROOT/dist" && sha256sum foto-*.pkg.tar.zst > SHA256SUMS)

say "Building portable tarball"
STAGE=$(mktemp -d "${TMPDIR:-/tmp}/foto-release-stage.XXXXXX")
trap 'rm -rf "$STAGE"' EXIT
NAME="foto-$VERSION-x86_64-unknown-linux-gnu"
mkdir -p "$STAGE/$NAME/examples" "$STAGE/$NAME/assets" "$STAGE/$NAME/packaging" "$STAGE/$NAME/scripts"
cp "$ROOT/target/release/foto" "$ROOT/README.md" "$ROOT/LICENSE" \
   "$ROOT/config.example.toml" "$ROOT/config.example.kdl" "$STAGE/$NAME/"
cp -R "$ROOT/docs" "$STAGE/$NAME/docs"
cp -R "$ROOT/assets/logo" "$STAGE/$NAME/assets/logo"
cp -R "$ROOT/assets/fonts" "$STAGE/$NAME/assets/fonts"
cp "$ROOT/packaging/foto.desktop" "$STAGE/$NAME/packaging/foto.desktop"
cp "$ROOT/scripts/modi-demo.sh" "$STAGE/$NAME/scripts/modi-demo.sh"
cp -R "$ROOT/examples/rofi" "$STAGE/$NAME/examples/rofi"
tar --sort=name --owner=0 --group=0 --numeric-owner \
    -czf "$ASSETS/$NAME.tar.gz" -C "$STAGE" "$NAME"

NFPM_VERSION=${NFPM_VERSION:-2.49.2}
NFPM_BIN=${NFPM:-$ROOT/target/nfpm/nfpm}
if [ ! -x "$NFPM_BIN" ]; then
    say "Fetching nfpm $NFPM_VERSION"
    mkdir -p "$ROOT/target/nfpm"
    url="https://github.com/goreleaser/nfpm/releases/download/v$NFPM_VERSION/nfpm_${NFPM_VERSION}_Linux_x86_64.tar.gz"
    curl -fsSL --retry 2 -o "$ROOT/target/nfpm/nfpm.tar.gz" "$url"
    tar -xzf "$ROOT/target/nfpm/nfpm.tar.gz" -C "$ROOT/target/nfpm" nfpm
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
say "Publish with: git tag -a v$VERSION -m \"foto $VERSION\" && git push origin main --tags"
say "              gh release create v$VERSION target/release-assets/* --title \"foto $VERSION\" --notes-file <notes>"
