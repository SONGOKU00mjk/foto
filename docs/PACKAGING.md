# Packaging and installation

`foto` is a single Rust binary. The core build links only `libxkbcommon`, libc, and libm; full builds additionally link `libdav1d` for AVIF. Optional external tools (`xdg-open`, a terminal, wallpaper backends) are detected at runtime. This page covers build features, dependencies, every install channel, the installer's options, package contents, release packaging, and CI.

## Build features

| Feature | What it adds |
| --- | --- |
| default (core) | launcher, dmenu, images, wallpapers, filebrowser, window, ssh, combi, script |
| `rasi` | Rofi `.rasi` themes and configs |
| `config-kdl` | KDL config parser |
| `svg-text` | SVG text and embedded raster images |
| `codec-avif` | AVIF decoding through system `libdav1d` |
| `codec-jxl` | JPEG XL decoding (pure Rust) |
| `rtl` | Arabic/RTL shaping and bidi (rustybuzz + unicode-bidi) |
| `full` | all of the above |

Packaging builds use `--features full`. The CI size guard applies to both release binaries: the core release binary must stay at or below 6,000,000 bytes and the full-feature release binary at or below 10,000,000 bytes. Binary sizes are not fixed in this document because they change with code; run `scripts/bench.sh` or inspect the built artifact for current numbers.

## Dependencies

**Runtime**

- `libxkbcommon.so.0` and libc/libm.
- `libdav1d.so.7` for full builds (AVIF).
- Optional: `xdg-utils` (filebrowser `xdg-open`), `foot` or another terminal for terminal launches, one of `awww`/`swww`, `swaybg`, `wally`, `hyprpaper`, `wbg`, `mpvpaper` for wallpapers, and an icon theme for application/file icons.

**Build**

- Rust 1.88 or newer (CI uses stable Rust).
- `pkg-config`, a C compiler.
- `libxkbcommon` development headers.
- `libdav1d` development headers for `codec-avif` / `full`.
- On Debian/Ubuntu: `pkg-config libxkbcommon-dev libwayland-dev libdav1d-dev build-essential`.

## Install channels

### Prebuilt releases

Each release on the [Releases page](https://github.com/SONGOKU00mjk/foto/releases) publishes x86_64 Linux artifacts plus `SHA256SUMS`. Release assets are full-feature builds.

| Asset | Format | Target |
| --- | --- | --- |
| `foto-<version>-1-x86_64.pkg.tar.zst` | Arch package | Arch, EndeavourOS, Manjaro, ... |
| `foto_<version>-1_amd64.deb` | Debian package | Debian/Ubuntu with `libdav1d7` (for example Debian 13+ / Ubuntu 24.04+) |
| `foto-<version>-1.x86_64.rpm` | RPM package | Fedora, RHEL, Rocky, Alma, ... |
| `foto-<version>-x86_64-unknown-linux-gnu.tar.gz` | portable tarball | any glibc x86_64 system |

Manual install after verifying the checksum (`sha256sum -c SHA256SUMS --ignore-missing`):

```sh
# Arch
sudo pacman -U foto-<version>-1-x86_64.pkg.tar.zst

# Debian / Ubuntu
sudo apt install ./foto_<version>-1_amd64.deb

# Fedora / RHEL
sudo dnf install ./foto-<version>-1.x86_64.rpm

# Portable tarball (binary only)
tar -xzf foto-<version>-x86_64-unknown-linux-gnu.tar.gz
install -Dm755 foto-<version>-x86_64-unknown-linux-gnu/foto ~/.local/bin/foto
```

For a portable install that also lays down docs, font assets, `modi-demo.sh`, and Rofi examples, use the installer with `--method portable` (or `--user`).

### One-line installer (`scripts/install.sh`)

```sh
curl -fsSL https://raw.githubusercontent.com/SONGOKU00mjk/foto/main/scripts/install.sh | bash
```

The installer detects the distribution family from `/etc/os-release` and the architecture, chooses a channel, checks runtime libraries, downloads the matching release asset into a temporary directory, verifies it against `SHA256SUMS`, and installs it. Release installs never clone or compile.

`SHA256SUMS` itself is authenticated before it is trusted. For the default release version from the default repository, the installer compares `SHA256SUMS` against an embedded `RELEASE_SHA256SUMS_SHA256` digest (the default release's SHA-256 of `SHA256SUMS`). For another version, a custom `--repo`, or a mirror, supply `FOTO_RELEASE_SHA256SUMS_SHA256=<sha256-of-SHA256SUMS>`, or pass `--allow-unverified-sum` (or `FOTO_ALLOW_UNVERIFIED_SUM=1`) to continue with a warning. A mismatching digest aborts the install.

Rustup is not piped from the network either: the installer downloads `https://sh.rustup.rs` to a temporary file and verifies it against the embedded `RUSTUP_INIT_SHA256` digest before running `sh <temp-file>`. Override the digest with `FOTO_RUSTUP_INIT_SHA256`, or the URL with `FOTO_RUSTUP_INIT_URL`, when using a mirror. `FOTO_SKIP_RUSTUP=1` still disables rustup and fails when Rust is too old.

Before downloading, it checks for `libxkbcommon.so.0` and, for full builds, `libdav1d.so.7`. If a library is missing, it installs the runtime packages with the detected package manager: `pacman -S --needed --noconfirm`, `apt-get update` + `apt-get install -y`, `dnf install -y`, `zypper --non-interactive install`, `xbps-install -Sy`, `emerge --noreplace --ask=n`, `eopkg install -y`, or `apk add --no-cache`. This applies to `--user` too (it may call `sudo` for libraries). After package installs, the installer verifies `/usr/bin/foto --version` and repairs missing runtime libraries if needed.

| Distribution family | Default release path |
| --- | --- |
| Arch, EndeavourOS, Manjaro, ... | Arch package with `pacman -U --noconfirm` |
| Debian/Ubuntu/Mint/Pop!_OS, ... | `.deb` with `apt-get install -y` (or `dpkg -i`) |
| Fedora/RHEL/Rocky/Alma, ... | `.rpm` with `dnf install -y` (or `yum`/`rpm`) |
| other glibc x86_64 (openSUSE, Void, ...) | portable tarball installed under `--prefix` (default `~/.local`) |
| NixOS | `nix profile install` from the flake |
| fallback (non-x86_64, `--core`, `--from-source`, `--no-release`, or a failed release install in auto mode) | local Arch package or Cargo source build |

Channel selection in `--method auto`: NixOS with `nix` uses Nix; `--user` prefers the portable release; Arch + `pacman` uses the Arch package; Debian + `apt-get`/`dpkg` uses the deb; Fedora + `dnf`/`rpm` uses the rpm; another x86_64 glibc system (not Alpine/Nix/musl) uses the portable tarball; everything else builds from source. `--method auto --no-release` uses a local Arch package when one exists in the checkout, otherwise source.

A release can be used only when releases are enabled, features are `full`, no `--package` is set, the machine is x86_64, and the channel is `arch`, `deb`, `rpm`, or `portable` (portable is not used on Alpine, NixOS, or musl). An explicit `--method deb|rpm|portable` without a usable release is an error; `--method arch` can install a local Arch package and `--method nix` uses the flake. Auto mode falls back to the local package/source path. If a release install fails in auto mode, the installer warns and falls back to source/local.

Source installs: use the script's own checkout (running `scripts/install.sh` from a checkout), or `FOTO_SRC_DIR`, or fetch from `--repo`/`FOTO_REPO_URL` via `git clone` or the archive tarball; install build dependencies unless `--no-deps`; ensure Rust ≥ 1.88 (installing stable via `rustup` when needed, or failing if `FOTO_SKIP_RUSTUP=1`); if `libdav1d` headers are unavailable, fall back to `--features rasi,config-kdl,svg-text` (no AVIF); build with `cargo install --path ROOT --locked --root PREFIX --force`; and verify the installed binary. `--core` builds without optional features.

A starter config is written to `$XDG_CONFIG_HOME/foto/config.toml` when none exists (unless `--no-config`). The template comes from the checkout/portable archive, or from `/usr/share/doc/foto/config.example.toml` for package installs.

#### Options

Run `scripts/install.sh --help` for the canonical list.

| Option | Effect |
| --- | --- |
| `--method auto\|arch\|deb\|rpm\|portable\|nix\|cargo` | Force an install channel (default `auto`). |
| `--user` | Prefer the portable release under `~/.local` without root (may still call `sudo` for missing runtime libraries). Falls back to a local/source install where no portable release applies. |
| `--prefix DIR` | Install root for portable and Cargo installs (default `~/.local`; env `FOTO_PREFIX`). |
| `--core` | Build core features from source (release assets are full; in auto mode this selects the Cargo channel). |
| `--no-release` | Skip GitHub Releases; use a local Arch package or build from source (env `FOTO_NO_RELEASE=1`). |
| `--release-version VERSION` | Release version to download (default is `DEFAULT_VERSION` in the script; env `FOTO_VERSION`). |
| `--package PATH` | Install this local Arch package directly (Arch family only; no download, no source fetch). |
| `--repo URL` | Source repository and GitHub release slug (env `FOTO_REPO_URL`). |
| `--no-deps` | Do not install runtime or build system dependencies. Missing runtime libraries produce a warning and the install plan continues; package managers install their declared dependencies, and a portable/package binary is still verified afterward (so a truly missing library can still fail the install). Source builds skip build-dependency installation and may fail if headers/tools are absent. |
| `--no-config` | Do not create a starter `~/.config/foto/config.toml`. |
| `--from-source` | Alias for `--method cargo`. |
| `--dry-run` | Print the plan without downloading, cloning, fetching, invoking a package manager, or changing files. |
| `--allow-unverified-sum` | Proceed with a release whose `SHA256SUMS` has no embedded digest (non-default version/repo/mirror) after a warning. |
| `--help`, `-h` | Show help. |

Removed options: `--yes` / `-y` (package manager commands are always non-interactive) and `--full` (full features are the default for releases and source builds; use `--core` for a core source build). Both are rejected as unknown options with status 2.

**What `--dry-run` does and does not do:**

- It prints the detected family, chosen method, release URL or local package, exact install command, and fallback note; it does not download the asset, does not write to `~/.config`, and does not run `git`, `curl`, or a package manager.
- For source builds it prints the fetch plan (`git clone --depth 1` / archive fallback) and a Cargo install plan using the placeholder checkout `/tmp/foto-dry-run-placeholder`, without cloning or fetching. Rust version checks still run against local `rustc`.
- For `--package`, it validates the file/family/method, selects the Arch plan, prints the `pacman -U` command, and does not fetch or build.
- With `--no-deps` and missing runtime libraries, it warns and keeps the selected prebuilt plan instead of falling back to Cargo.
- It still prints package-manager commands that would install runtime libraries, and may invoke read-only checks such as `ldconfig`, `pkg-config`, and `uname`.

`--package PATH` details: with `auto`, the method becomes `arch`; the family must be Arch-like and the method must be `arch`; the file must exist. Errors exit with status 2 and explain the mismatch. When accepted, the installer installs the package directly and does not run the release download or source resolution. It still runs the runtime-dependency check (including the `--no-deps` warning) and verifies `/usr/bin/foto --version` after `pacman -U`, repairing missing runtime libraries when needed.

Environment overrides: `FOTO_VERSION`, `FOTO_RELEASE_BASE_URL`, `FOTO_REPO_URL`, `FOTO_SRC_DIR`, `FOTO_OS_RELEASE_FILE`, `FOTO_PREFIX`, `FOTO_SKIP_RUSTUP=1`, `FOTO_NO_RELEASE=1`, `FOTO_RELEASE_SHA256SUMS_SHA256`, `FOTO_RUSTUP_INIT_SHA256`, `FOTO_RUSTUP_INIT_URL`, `FOTO_ALLOW_UNVERIFIED_SUM=1`. `FOTO_RELEASE_BASE_URL` accepts an `http(s)://`, `file://`, or absolute path base URL (useful for mirrors and local testing). `FOTO_OS_RELEASE_FILE` overrides `/etc/os-release` (used by the installer tests).

### Package and portable contents

System packages (Arch, deb, rpm) install:

| Path | Contents |
| --- | --- |
| `/usr/bin/foto` | The binary. |
| `/usr/share/licenses/foto/LICENSE` | GPL-3.0-or-later. |
| `/usr/share/licenses/foto/JetBrainsMonoNerdFont-OFL.txt` | Embedded font license. |
| `/usr/share/doc/foto/README.md`, `LICENSE`, `config.example.toml`, `config.example.kdl` | Hub, license copy (so `../LICENSE` links resolve), and config examples. |
| `/usr/share/doc/foto/docs/` | All documentation, including `COMPATIBILITY.md`, `PACKAGING.md`, guides, and `screenshots/`. |
| `/usr/share/doc/foto/assets/fonts/` | Embedded font subset and its OFL license (for docs links and notices). |
| `/usr/share/doc/foto/examples/rofi/` | Sample Rofi config and Nord theme. |
| `/usr/share/doc/foto/examples/modi-demo.sh` | Sample script mode (Arch/deb/rpm). |
| `/usr/share/doc/foto/scripts/modi-demo.sh` | Same sample at the path referenced by `docs/scripting.md` (all package layouts). |

The Nix derivation installs README/config examples, `LICENSE`, docs, font assets, Rofi examples, and `scripts/modi-demo.sh` under the docs tree into its output prefix, plus `LICENSE` and the font OFL under `share/licenses/foto/`. It does not install `examples/modi-demo.sh`. The installer is not bundled in any package; use the copy published in the repository or the release's source.

Portable installer (`--method portable` or `--user`) installs under `--prefix` (default `~/.local`):

- `$PREFIX/bin/foto`
- `$PREFIX/share/doc/foto/{README.md,LICENSE,config.example.toml,config.example.kdl,docs/,assets/fonts/,scripts/modi-demo.sh,examples/rofi/}`
- `$PREFIX/share/licenses/foto/LICENSE`

The release tarball itself contains the binary, `README.md`, `LICENSE`, both config examples, `docs/`, `assets/fonts/`, `scripts/modi-demo.sh`, and `examples/rofi/`.

Manifest files: `packaging/arch/PKGBUILD`, `packaging/nfpm.yaml` (deb/rpm), and `packaging/nix/default.nix`.

### Building the Arch package locally

`packaging/arch/PKGBUILD` builds with `--features full`; `scripts/package-arch.sh` stages a source tarball, runs `makepkg` in a temporary directory, and copies the package and its `SHA256SUMS` to `target/arch-pkg/`:

```sh
./scripts/package-arch.sh
(cd target/arch-pkg && sha256sum -c SHA256SUMS)
sudo pacman -U target/arch-pkg/foto-<version>-1-x86_64.pkg.tar.zst
```

Runtime dependencies: `libxkbcommon`, `dav1d`; optional: `xdg-utils`, `foot`, `awww`, `swaybg`, `wally`, `wbg`, `mpvpaper`.

### Cargo

```sh
cargo install --git https://github.com/SONGOKU00mjk/foto --locked --features full
# or from a checkout:
cargo install --path . --locked --features full
```

Omit `--features full` for the smaller core build. The installer's Cargo channel uses `--root "$PREFIX"` and the locked dependency graph.

### Nix

`flake.nix` exposes `packages.<system>.foto` (and `default`) and `apps.default` for `x86_64-linux` and `aarch64-linux`; `packaging/nix/default.nix` contains the derivation.

```sh
nix profile install github:SONGOKU00mjk/foto
nix build github:SONGOKU00mjk/foto
```

CI validates the Rust build and does **not** build the Nix expressions; the flake and derivation are provided as a convenience. The derivation builds with `full`, uses `doCheck = false` (the build sandbox has no Wayland session or desktop fonts; tests run in CI), and installs docs, font assets, Rofi examples, and licenses. Update `packaging/nix/default.nix` when build features, dependencies, or installed assets change.

### From source

```sh
cargo build --release --locked --features full
sudo install -Dm755 target/release/foto /usr/local/bin/foto
```

For a user-local source install with dependency/rustup handling and docs assets, use `scripts/install.sh --from-source` (or `--user`). For the full build you need `libxkbcommon` and `libdav1d` headers; without `libdav1d`, build with `--features rasi,config-kdl,svg-text` as the installer does.

## Compositor integration

`foto` is single-shot and does not stay resident. Bind a key to `foto` or a mode, and start your wallpaper daemon/setter from the compositor session. Sway, Hyprland, Niri, River 0.2.x, and Labwc startup snippets (including wally/awww/swww examples) live in [Wallpapers](wallpapers.md#compositor-startup-snippets).

Minimal bindings:

```sh
foto                     # application launcher
foto --show images       # image/wallpaper browser
foto wallpaper DIR       # picker on a folder
foto wallpaper FILE      # apply one file directly
```

## Building release assets

`scripts/package-release.sh` builds every artifact published on the Releases page into `target/release-assets/`:

- Arch package from `scripts/package-arch.sh` (staged in `target/arch-pkg/`),
- portable tarball `foto-<version>-x86_64-unknown-linux-gnu.tar.gz`,
- `.deb` and `.rpm` built with [nfpm](https://nfpm.goreleaser.com/) from `packaging/nfpm.yaml`,
- `SHA256SUMS` covering all of the above (not itself).

The script reads the version from `Cargo.toml` and verifies that it matches `DEFAULT_VERSION` in `scripts/install.sh`; it does not check `PKGBUILD` or the Nix derivation, so update those when bumping the version. nfpm 2.x is downloaded into `target/nfpm/` when missing and verified against an embedded SHA-256 pin (`NFPM_SHA256` in `scripts/package-release.sh`); override the binary with `NFPM=/path/to/nfpm`, the version with `NFPM_VERSION`, or the digest with `NFPM_SHA256`.

### Release integrity and pinned downloads

The supply chain is pinned in the scripts themselves:

- `scripts/install.sh` embeds `RELEASE_SHA256SUMS_SHA256` (SHA-256 of the default release's `SHA256SUMS`) and `RUSTUP_INIT_SHA256` (SHA-256 of `https://sh.rustup.rs`). Both have `FOTO_*` environment overrides.
- `scripts/package-release.sh` embeds `NFPM_SHA256` (SHA-256 of the nfpm release tarball) and verifies it before extracting `nfpm`.
- The installer `curl | bash` entry point means the script itself is only as trusted as the URL; for higher assurance, download and inspect `scripts/install.sh` first, or use a package.

When a new release is cut, update `RELEASE_SHA256SUMS_SHA256` to the SHA-256 of the published `SHA256SUMS`; update the rustup/nfpm pins when those downloads change. Each pin has a comment in the script explaining how to recompute it.

```sh
./scripts/package-release.sh
# embed the printed SHA-256 of target/release-assets/SHA256SUMS as
# RELEASE_SHA256SUMS_SHA256 in scripts/install.sh, commit it, then publish:
git tag -a v<version> -m "foto <version>"
git push origin main --tags
gh release create v<version> target/release-assets/* --title "foto <version>" --generate-notes
```

`packaging/nfpm.yaml` declares `GPL-3.0-or-later`; Debian packages depend on `libxkbcommon0` + `libdav1d7`, RPM packages on `libxkbcommon` + `dav1d`. Arch metadata lives in `packaging/arch/PKGBUILD`.

## Testing

```sh
./scripts/ci.sh                 # installer tests, fmt, clippy, tests, release builds, size guards
./scripts/test-install.sh       # offline installer tests only
cargo test --locked             # core unit tests
cargo test --locked --features full
./scripts/smoke-install.sh target/release/foto   # basic installed binary smoke (live dmenu when possible)
python3 scripts/compat-smoke.py # live Rofi/Fuzzel/adapter smoke suite (needs Wayland)
```

`scripts/ci.sh` runs the installer test script first, then formatting, clippy for core and full, tests for core and full, a core release build with the 6 MB guard, and a full-feature release build with the 10 MB guard. The GitHub Actions workflow on Ubuntu installs `pkg-config`, `libxkbcommon-dev`, `libwayland-dev`, and `libdav1d-dev` before running it. The live compatibility suite and benchmarks are manual; see [Development](development.md) for what they cover and how to run them. Test counts are intentionally not pinned here; the scripts print their own totals.

## Repository layout

| Path | Purpose |
| --- | --- |
| `src/` | Rust implementation: Wayland client, renderer, modes, media engine, wallpaper adapters, `rasi` and KDL parsers. |
| `examples/` | Benchmark, virtual keyboard/pointer helpers, and sample Rofi config/theme. |
| `packaging/` | Arch PKGBUILD, nfpm config (deb/rpm), and Nix derivation. |
| `flake.nix` | Nix flake exposing the package for x86_64/aarch64 Linux. |
| `scripts/` | Installer, offline installer tests, Arch/release packagers, CI, compatibility smoke, benchmark, demo, and install smoke scripts. |
| `docs/` | Guides, reference, and screenshots. |
| `config.example.toml`, `config.example.kdl` | Annotated configuration reference (validated by tests). |
| `assets/fonts/` | Embedded JetBrainsMono Nerd Font subset and OFL license. |
| `tests/fixtures/` | Tiny PNG/AVIF/JXL fixtures for codec tests. |

## License and third-party notices

`foto` is licensed under `GPL-3.0-or-later`; see [LICENSE](../LICENSE). The embedded JetBrainsMono Nerd Font subset is licensed under the SIL Open Font License, included at `assets/fonts/JetBrainsMonoNerdFont-OFL.txt`.
