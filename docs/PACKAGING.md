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

### Installer (`scripts/install.sh`)

```sh
curl -fsSL https://raw.githubusercontent.com/SONGOKU00mjk/foto/main/scripts/install.sh | bash
```

When piped, the script clones `FOTO_REPO_URL` (default `https://github.com/SONGOKU00mjk/foto.git`) into a temporary directory and cleans up afterwards. Use `FOTO_SRC_DIR=/path/to/checkout`, `--repo URL` or a local checkout for development. It writes a commented starter config to `~/.config/foto/config.toml` when none exists (`--no-config` skips this).

The installer detects the distribution from `/etc/os-release`:

| Distribution family | Method |
| --- | --- |
| Arch, EndeavourOS, Manjaro, ... | `pacman -U` on the package in `dist/` |
| NixOS | `nix profile install` |
| Debian/Ubuntu, Fedora/RHEL, openSUSE, Alpine, Void, Gentoo, Solus | installs build dependencies, ensures Rust via `rustup`, builds from source |
| Unknown | warns and attempts a Cargo source build |

If `libdav1d` headers cannot be installed, source builds automatically fall back to `--features rasi,config-kdl,svg-text` (no AVIF). Rust is installed through `rustup` when missing or too old; `FOTO_SKIP_RUSTUP=1` disables that. System changes use `sudo` or `doas`, or run directly as root.

Options: `--dry-run`, `--method auto|arch|nix|cargo`, `--prefix PREFIX`, `--core`, `--no-deps`, `--no-config`, `--yes`, `--package PATH`, `--repo URL`. Run `scripts/install.sh --help` for details.

### Arch Linux package

`packaging/arch/PKGBUILD` builds the full feature set; `scripts/package-arch.sh` stages a source tarball, runs `makepkg` in a temporary directory and copies the result to `dist/`:

```sh
./scripts/package-arch.sh
(cd dist && sha256sum -c SHA256SUMS)
sudo pacman -U dist/foto-0.1.0-1-x86_64.pkg.tar.zst
```

The package installs `/usr/bin/foto`, the license, configuration examples, documentation and the sample modi script under `/usr/share/doc/foto/`. Dependencies: `libxkbcommon`, `dav1d`; optional: `xdg-utils`, `foot`, `awww`, `swaybg`, `wally`, `wbg`, `mpvpaper`.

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
| `tests/fixtures/` | Tiny PNG/AVIF/JXL fixtures for codec tests |

## License and third-party notices

`foto` is licensed under `GPL-3.0-or-later`; see [LICENSE](../LICENSE). The embedded JetBrainsMono Nerd Font subset is licensed under the SIL Open Font License, included at `assets/fonts/JetBrainsMonoNerdFont-OFL.txt`.
