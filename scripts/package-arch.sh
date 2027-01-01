#!/bin/sh
# Build an Arch package from the current working tree using packaging/arch/PKGBUILD.
# Usage: scripts/package-arch.sh [--nodeps]
# Output: target/arch-pkg/foto-<version>-<rel>-<arch>.pkg.tar.zst (+ target/arch-pkg/SHA256SUMS)
#         (build tree and source tarball live under target/arch-pkg/)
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

# makepkg leaves the built package in the staging directory; checksum it there.
# build() runs cargo, so makepkg also leaves a src/ tree; install.sh's
# find_arch_pkg only looks for foto-*.pkg.tar.zst at the top of the directory.
(cd "$pkgdir" && sha256sum foto-*.pkg.tar.zst > SHA256SUMS)
ls -l "$pkgdir"/foto-*.pkg.tar.zst
cat "$pkgdir/SHA256SUMS"
