# Packaging and installation

`foto` is a single Rust binary. A core build links only `libxkbcommon`, libc and libm; full builds additionally link `libdav1d` for AVIF. Optional external tools (`xdg-open`, a terminal, wallpaper backends) are detected at runtime.

## Build features

| Feature | Size | What it adds |
| --- | ---: | --- |
| default (core) | 4.70 MB | launcher, dmenu, images, wallpapers, filebrowser, window, ssh, combi, script modes |
| `rasi` | 4.76 MB | Rofi `.rasi` themes and configs |
| `config-kdl` | 4.74 MB | KDL config parser |
| `svg-text` | 5.57 MB | SVG text and embedded raster images |
| `codec-avif` | 5.17 MB | AVIF decoding through system `libdav1d` |
| `codec-jxl` | 6.30 MB | JPEG XL decoding |
| `full` | 7.74 MB | all of the above |

Packaging builds use `--features full`; the CI size guard applies to the core binary (`<= 6,000,000` bytes).

## Dependencies

**Runtime**

- `libxkbcommon` and libc/libm
- `libdav1d` for full builds (AVIF)
- Optional: `xdg-utils` (filebrowser `xdg-open`), `foot` or another terminal for `$TERMINAL`, and one of `awww`/`swww`, `swaybg`, `wally`, `hyprpaper`, `wbg`, `mpvpaper` for wallpapers

**Build**

- Rust 1.88 or newer (CI uses stable Rust)
- `pkg-config`, C compiler
- `libxkbcommon` development headers
- `libdav1d` development headers for `codec-avif` / `full`
- On Debian/Ubuntu: `pkg-config libxkbcommon-dev libwayland-dev libdav1d-dev`

## Installation channels

### Prebuilt releases

Each release on the [Releases page](https://github.com/SONGOKU00mjk/foto/releases) publishes x86_64 Linux artifacts plus a `SHA256SUMS` file:

| Asset | Format | Target |
| --- | --- | --- |
| `foto-<version>-1-x86_64.pkg.tar.zst` | Arch package | Arch, EndeavourOS, Manjaro, ... |
| `foto_<version>-1_amd64.deb` | Debian package | Debian/Ubuntu with `libdav1d7` |
| `foto-<version>-1.x86_64.rpm` | RPM package | Fedora, RHEL, Rocky, Alma, ... |
| `foto-<version>-x86_64-unknown-linux-gnu.tar.gz` | portable tarball | any glibc x86_64 system |

Install manually after verifying the checksum:

```sh
# Arch
sudo pacman -U foto-0.1.1-1-x86_64.pkg.tar.zst

# Debian / Ubuntu (needs libdav1d7, e.g. Ubuntu 24.04+ / Debian 13+)
sudo apt install ./foto_0.1.1-1_amd64.deb

# Fedora / RHEL
sudo dnf install ./foto-0.1.1-1.x86_64.rpm

# Portable, no root
tar -xzf foto-0.1.1-x86_64-unknown-linux-gnu.tar.gz
install -Dm755 foto-0.1.1-x86_64-unknown-linux-gnu/foto ~/.local/bin/foto
```

### Installer (`scripts/install.sh`)

```sh
curl -fsSL https://raw.githubusercontent.com/SONGOKU00mjk/foto/main/scripts/install.sh | bash
```

The installer detects the distribution from `/etc/os-release` and the CPU architecture, checks for the required runtime libraries, downloads the matching prebuilt asset from GitHub Releases into a temporary directory, verifies it against the release's `SHA256SUMS`, and installs it. It never clones the repository for a release install.

Before downloading, it checks for `libxkbcommon.so.0` and, for the full build, `libdav1d.so.7`. If either is missing it installs the runtime packages with the detected package manager: `pacman -S libxkbcommon dav1d`, `apt-get install libxkbcommon0 libdav1d7` (after `apt-get update`), `dnf install libxkbcommon dav1d`, `zypper` capabilities `libxkbcommon.so.0()(64bit)` / `libdav1d.so.7()(64bit)`, `xbps-install -Sy libxkbcommon dav1d`, `emerge x11-libs/libxkbcommon media-libs/dav1d`, `eopkg install libxkbcommon dav1d` or `apk add libxkbcommon dav1d`. Missing libraries are installed before the package or portable archive is installed; `--no-deps` skips this step. Package installs are also verified with `/usr/bin/foto --version` afterwards.

| Distribution family | Release path |
| --- | --- |
| Arch, EndeavourOS, Manjaro, ... | Arch package with `pacman -U` |
| Debian/Ubuntu/Mint/Pop!_OS, ... | `.deb` with `apt-get install ./...` (or `dpkg -i`) |
| Fedora/RHEL/Rocky/Alma, ... | `.rpm` with `dnf install ./...` (or `rpm -U`) |
| other glibc x86_64 systems | portable tarball installed under `--prefix` (default `~/.local`) |
| NixOS | `nix profile install` from the flake |
| fallback (non-x86_64, `--core`, `--from-source`, `--no-release`, or failed dependency/download/install) | local Arch package or Cargo source build |

Source builds install the needed build dependencies, ensure Rust via `rustup` when needed, fall back to `--features rasi,config-kdl,svg-text` when `libdav1d` headers are unavailable, and write a starter config to `~/.config/foto/config.toml` when none exists. Package installs copy the starter config from `/usr/share/doc/foto/config.example.toml`; portable installs use the example from the archive.

Useful options:

- `--user` — install the portable release under `~/.local` without root (may still call `sudo` to install missing runtime libraries; falls back to a user-local source build if no release is available).
- `--method auto|arch|deb|rpm|portable|nix|cargo` — force a channel.
- `--prefix DIR` — install root for portable/Cargo installs (default `~/.local`).
- `--release-version VERSION` or `FOTO_VERSION=VERSION` — download a specific release.
- `--no-release` — skip Releases; use a local Arch package from `dist/` or build from source.
- `--core`, `--no-deps` (skip runtime and build dependency installation), `--no-config`, `--from-source`, `--package PATH`, `--repo URL`, `--yes`, `--dry-run`.
- `FOTO_RELEASE_BASE_URL` — override the release asset base URL (mirrors, local testing).
- `FOTO_SRC_DIR=/path/to/checkout` — use an existing checkout for source/local builds.

`--dry-run` prints the runtime-dependency plan, exact asset URL, checksum step, install command and fallback without downloading or cloning. Run `scripts/install.sh --help` for every option.

### Building the Arch package locally

`packaging/arch/PKGBUILD` builds the full feature set; `scripts/package-arch.sh` stages a source tarball, runs `makepkg` in a temporary directory and copies the result to `dist/`:

```sh
./scripts/package-arch.sh
(cd dist && sha256sum -c SHA256SUMS)
sudo pacman -U dist/foto-0.1.1-1-x86_64.pkg.tar.zst
```

The package installs `/usr/bin/foto`, the license, configuration examples, documentation, Rofi examples and the sample modi script under `/usr/share/doc/foto/`. Dependencies: `libxkbcommon`, `dav1d`; optional: `xdg-utils`, `foot`, `awww`, `swaybg`, `wally`, `wbg`, `mpvpaper`.

### Cargo

```sh
cargo install --git https://github.com/SONGOKU00mjk/foto --locked --features full
```

Use `cargo install --path . --locked --features full` from a checkout. Omit `--features full` for the smaller core build.

### Nix

`flake.nix` exposes `packages.<system>.foto` (and `default`) and `apps.default` for x86_64-linux and aarch64-linux; `packaging/nix/default.nix` contains the derivation.

```sh
nix profile install github:SONGOKU00mjk/foto
nix build github:SONGOKU00mjk/foto
```

CI validates the Rust build and does not build the Nix expressions; the flake and derivation are provided as a convenience. The derivation uses `doCheck = false` because the build sandbox has no Wayland session or desktop fonts.

### From source

```sh
cargo build --release --locked --features full
sudo install -Dm755 target/release/foto /usr/local/bin/foto
```

## Compositor integration

Bind a key to `foto` and start a wallpaper backend from your compositor session. `foto` itself is single-shot and does not stay resident.

**Sway**

```sway
bindsym $mod+d exec foto
bindsym $mod+Shift+d exec foto --show images
exec_always --no-startup-id wally -i ~/Pictures/wallpaper.png
```

**Hyprland**

```ini
bind = SUPER, D, exec, foto
bind = SUPER SHIFT, D, exec, foto --show images
exec-once = wally -i ~/Pictures/wallpaper.png
```

**Niri**

```kdl
binds {
    Mod+D { spawn "foto"; }
    Mod+Shift+D { spawn "foto" "--show" "images"; }
}
spawn-at-startup "wally" "-i" "/home/me/Pictures/wallpaper.png"
```

**River (0.2.x)**

```sh
riverctl map normal Super D spawn foto
riverctl map normal Super+Shift D spawn foto --show images
wally -i ~/Pictures/wallpaper.png &
```

**Labwc**

```xml
<keybind key="A-d"><action name="Execute" command="foto"/></keybind>
<keybind key="A-S-d"><action name="Execute" command="foto --show images"/></keybind>
```

To keep wally running as a session component, add the same command to your compositor startup, systemd user service, or autostart file. `foto` can also spawn a replacement wallpaper process itself when you confirm an image in `images`/`wallpaper` mode.

## Building release assets

`scripts/package-release.sh` builds every artifact published on the Releases page into `target/release-assets/`:

- Arch package from `scripts/package-arch.sh` (also refreshed in `dist/`)
- portable tarball `foto-<version>-x86_64-unknown-linux-gnu.tar.gz`
- `.deb` and `.rpm` built with [nfpm](https://nfpm.goreleaser.com/) from `packaging/nfpm.yaml`
- `SHA256SUMS` covering all of the above

The script reads the version from `Cargo.toml` and verifies that it matches `DEFAULT_VERSION` in `scripts/install.sh`. nfpm 2.x is downloaded into `target/nfpm/` when missing; override with `NFPM=/path/to/nfpm`.

```sh
./scripts/package-release.sh
# then publish the tag and assets
git tag -a v0.1.1 -m "foto 0.1.1"
git push origin main --tags
gh release create v0.1.1 target/release-assets/* --title "foto 0.1.1" --generate-notes
```

Package metadata in `packaging/nfpm.yaml` declares `GPL-3.0-or-later` and the runtime dependencies: `libxkbcommon0` + `libdav1d7` for Debian packages and `libxkbcommon` + `dav1d` for RPM packages. Arch package metadata lives in `packaging/arch/PKGBUILD`.

## Testing and benchmarks

```sh
./scripts/ci.sh                 # fmt, clippy (core + full), tests, core size guard
cargo test                      # 145 core tests
cargo test --features full      # 157 tests with all features
python3 scripts/compat-smoke.py # 35 Rofi/Fuzzel/adapter compatibility scenarios
./scripts/bench.sh              # launcher/input/image timings (see script for fixtures)
```

The CI workflow runs on Ubuntu and installs `pkg-config`, `libxkbcommon-dev`, `libwayland-dev` and `libdav1d-dev` before running `scripts/ci.sh`.

## Repository layout

| Path | Purpose |
| --- | --- |
| `src/` | Rust implementation: Wayland client, renderer, modes, media, wallpaper adapters, `rasi` and KDL parsers |
| `examples/` | Benchmark, virtual input helpers and sample Rofi config/theme |
| `packaging/`, `flake.nix` | Arch PKGBUILD and Nix derivation/flake |
| `scripts/` | Installer, Arch packager, CI, compatibility smoke suite, benchmark and demo scripts |
| `dist/` | Prebuilt Arch package and `SHA256SUMS` used by the one-line installer on Arch |
| `docs/` | Compatibility and packaging documentation, screenshots |
| `config.example.toml`, `config.example.kdl` | Annotated configuration reference |
| `assets/fonts/` | Embedded JetBrainsMono Nerd Font subset and OFL license |
| `assets/logo/` | Logo lockup, icon sizes, favicon and original source artwork; see `docs/BRAND.md` |
| `tests/fixtures/` | Tiny PNG/AVIF/JXL fixtures for codec tests |

## License and third-party notices

`foto` is licensed under `GPL-3.0-or-later`; see [LICENSE](../LICENSE). The embedded JetBrainsMono Nerd Font subset is licensed under the SIL Open Font License, included at `assets/fonts/JetBrainsMonoNerdFont-OFL.txt`.
