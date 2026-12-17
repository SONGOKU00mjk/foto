#!/bin/sh
# Build an Arch package from the current working tree using packaging/arch/PKGBUILD.
# Usage: scripts/package-arch.sh [--nodeps]
# Output: dist/foto-<version>-<rel>-<arch>.pkg.tar.zst (+ dist/SHA256SUMS)
#         (intermediate build tree under target/arch-pkg/)
set -eu
cd "$(dirname "$0")/.."
ROOT=$PWD

version=$(awk -F'"' '/^version = / { print $2; exit }' Cargo.toml)
pkgdir="$ROOT/target/arch-pkg"
rm -rf "$pkgdir"
mkdir -p "$pkgdir"

# Create a clean source tarball from the working tree (tracked or not).
tar --exclude=./target --exclude=./.cargo-home --exclude=./.git --exclude=./.github \
    --exclude="$pkgdir" \
    --transform="s,^\./,foto-$version/," \
    -czf "$pkgdir/foto-$version.tar.gz" .

cp packaging/arch/PKGBUILD "$pkgdir/PKGBUILD"
sum=$(sha256sum "$pkgdir/foto-$version.tar.gz" | awk '{print $1}')
sed -i "s/^pkgver=.*/pkgver=$version/; s/^sha256sums=.*/sha256sums=('$sum')/" "$pkgdir/PKGBUILD"

cd "$pkgdir"
# makepkg refuses to run as root; run it as the current user. CARGO_HOME is
# honored so a pre-populated cargo cache can be reused in offline test runs.
makepkg -f --noconfirm "$@"

mkdir -p "$ROOT/dist"
for pkgfile in "$pkgdir"/foto-*.pkg.tar.zst; do
    [ -f "$pkgfile" ] || continue
    cp "$pkgfile" "$ROOT/dist/"
done
(cd "$ROOT/dist" && sha256sum foto-*.pkg.tar.zst > SHA256SUMS)
ls -l "$ROOT"/dist/foto-*.pkg.tar.zst
cat "$ROOT/dist/SHA256SUMS"
