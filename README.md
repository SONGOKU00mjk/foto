<p align="center">
  <img src="assets/logo/foto-lockup-dark.png" alt="foto — keyboard-driven Wayland launcher and image browser" width="700">
</p>

<p align="center">A fast, keyboard-driven Wayland launcher, <code>dmenu</code> replacement, and image / wallpaper browser written in Rust.</p>

<p align="center">
  <a href="https://github.com/SONGOKU00mjk/foto/actions/workflows/ci.yml"><img src="https://github.com/SONGOKU00mjk/foto/actions/workflows/ci.yml/badge.svg" alt="CI status"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0--or--later-blue.svg" alt="License: GPL-3.0-or-later"></a>
  <img src="https://img.shields.io/badge/rust-1.88%2B-orange.svg" alt="Rust 1.88+">
  <img src="https://img.shields.io/badge/Wayland-layer--shell-2e3440" alt="Wayland layer-shell">
</p>

<p align="center">
  <img src="docs/screenshots/images.png" alt="foto image browser showing a wallpaper preview and thumbnail grid" width="100%">
</p>

`foto` is a single, fast Wayland client that covers the everyday keyboard workflows of a desktop launcher: application launch, `dmenu` scripting, image and file browsing, per-output wallpapers, window switching, SSH hosts, and combined search. It speaks Rofi-friendly flags and reads Rofi `.rasi` themes and configs, so existing pickers and scripts keep working.

It is designed around three ideas:

- **Open instantly, stay out of the way.** A single-shot layer-shell window, an embedded icon font, and cached indexes keep launch latency around 5–8 ms with ~10 MiB of memory.
- **Rofi-compatible where it matters.** `--dmenu`, `--theme`, `--image-preview`, `--accept-nth`, multi-select, script-mode (`modi`) protocol and Rofi configs with `@theme` are supported.
- **A real image browser, not just a launcher.** Thumbnail grids, a preview pane, fullscreen inspect, animation playback and wallpaper application are built in.

## Screenshots

<p align="center">
  <img src="docs/screenshots/launcher.png" alt="foto application launcher with icons and Nord palette" width="100%">
</p>

| `dmenu` with a Rofi theme | File browser |
| --- | --- |
| ![foto dmenu with Rofi Nord theme](docs/screenshots/dmenu.png) | ![foto file browser with preview pane](docs/screenshots/filebrowser.png) |

| Image inspect | Preview and grid |
| --- | --- |
| ![foto fullscreen image inspect](docs/screenshots/inspect.png) | ![foto image grid with preview](docs/screenshots/images.png) |

## Features

- **Modes:** `drun`, `run`, `dmenu`, `images` / `wallpaper`, `filebrowser`, `window`, `ssh`, `combi`, and `script`. Cycle with `Tab` / `Shift+Tab`; every mode has its own prompt and layout override.
- **Rofi / Fuzzel friendly:** Rofi-style single-dash flags and Fuzzel-style double-dash flags, `dmenu` stdin mode, `--image-preview`, `--accept-nth`, multi-select, index/field output, and the Rofi script (`modi`) protocol.
- **Images:** thumbnail grids (`grid`, `grid-split`, `list`, `list-split`), async thumbnail cache, filtering, sorting, favorites, fullscreen inspect with HUD, and animated GIF/WebP preview and playback.
- **Wallpapers:** `awww` / `swww`, `swaybg`, [`wally`](https://github.com/SONGOKU00mjk/wally), `hyprpaper`, `wbg`, `mpvpaper`, or a custom command. Apply from `images`, `wallpaper`, or an image-preview pipe.
- **File browser:** directory navigation, parent directory, hidden-file toggle, icons, thumbnails, preview pane, and `xdg-open` launches.
- **Windows:** list and activate toplevels through `zwlr_foreign_toplevel_manager_v1`; list-only support through `ext-foreign-toplevel-list-v1`.
- **SSH and combi:** SSH config hosts plus known-hosts, and a combined search across selected modes with source badges.
- **Rofi themes and configs:** `.rasi` colors, fonts, spacing, borders, radius, line count and window sizing; `@import`, `@theme "name"`, compiled cache, and unsupported-property warnings.
- **Layouts:** anchors, margins, fractional scale, output targeting, configurable colors, opacity, borders and per-mode presets.
- **Config:** TOML by default; optional KDL parser (`--features config-kdl`). All keybindings are remappable.
- **Small and self-contained:** core binary is **4.70 MB** with an embedded JetBrainsMono Nerd Font subset; full build with AVIF, JPEG XL, SVG text, KDL and Rofi themes is **7.74 MB**.

## Installation

### Prebuilt releases

Every release ships prebuilt **x86_64 Linux** packages on the [Releases page](https://github.com/SONGOKU00mjk/foto/releases/latest):

| Asset | For | Install |
| --- | --- | --- |
| `foto-0.1.1-1-x86_64.pkg.tar.zst` | Arch Linux, EndeavourOS, Manjaro, ... | `sudo pacman -U ./foto-0.1.1-1-x86_64.pkg.tar.zst` |
| `foto_0.1.1-1_amd64.deb` | Debian, Ubuntu (with `libdav1d7`) | `sudo apt install ./foto_0.1.1-1_amd64.deb` |
| `foto-0.1.1-1.x86_64.rpm` | Fedora, RHEL, ... | `sudo dnf install ./foto-0.1.1-1.x86_64.rpm` |
| `foto-0.1.1-x86_64-unknown-linux-gnu.tar.gz` | any glibc x86_64 system | extract and install `foto` into `~/.local/bin` or `/usr/local/bin` |
| `SHA256SUMS` | all assets | `sha256sum -c SHA256SUMS --ignore-missing` |

Prebuilt packages need no Rust toolchain or build step. Each asset is accompanied by `SHA256SUMS`, and the one-line installer verifies the checksum before installing.

### One-line installer

```sh
curl -fsSL https://raw.githubusercontent.com/SONGOKU00mjk/foto/main/scripts/install.sh | bash
```

The installer detects your distribution and arch, checks for the required runtime libraries, downloads the matching prebuilt asset from GitHub Releases, verifies its SHA-256 checksum, installs it, and removes the temporary download. It does not clone the repository or compile anything unless it has to fall back to source.

If `libxkbcommon.so.0` or (for the full build) `libdav1d.so.7` is missing, the installer installs the distribution packages with the detected package manager before continuing (`pacman`, `apt-get`, `dnf`, `zypper`, `xbps-install`, `emerge`, `eopkg` or `apk`). This also applies to `--user`; pass `--no-deps` to skip dependency installation and manage the libraries yourself.

| Detected system | Install channel |
| --- | --- |
| Arch Linux, EndeavourOS, Manjaro, ... | release Arch package → `pacman -U` |
| Debian, Ubuntu, Mint, Pop!_OS, ... | release `.deb` → `apt-get` / `dpkg` |
| Fedora, RHEL, Rocky, Alma, ... | release `.rpm` → `dnf` / `rpm` |
| other glibc x86_64 (openSUSE, Void, ...) | portable release → user-local `~/.local/bin/foto` |
| NixOS | `nix profile install` from the flake |
| no matching release, download failure, or `--from-source` | local package or Cargo source build (installs deps and rustup when needed) |

The source fallback writes a starter config to `~/.config/foto/config.toml` when none exists; package installs reuse the example shipped in `/usr/share/doc/foto/`. Use `--dry-run` to see exactly which asset and command would be used:

```sh
curl -fsSL https://raw.githubusercontent.com/SONGOKU00mjk/foto/main/scripts/install.sh | bash -s -- --dry-run
curl -fsSL https://raw.githubusercontent.com/SONGOKU00mjk/foto/main/scripts/install.sh | bash -s -- --user
```

`--user` installs the portable release into `~/.local` without root; it may still ask for `sudo` if system runtime libraries are missing. Other options: `--method auto|arch|deb|rpm|portable|nix|cargo`, `--prefix DIR`, `--release-version VERSION`, `--core`, `--no-release`, `--from-source`, `--no-deps`, `--no-config`, `--repo URL`, `--package PATH`, `--yes`. Run `scripts/install.sh --help` for details.

For manual installs, download an asset and its `SHA256SUMS` from the latest release, verify the checksum, then run the matching command above. The repository also keeps the current Arch package in [`dist/`](dist/) as a fallback for local builds. Runtime dependencies are `libxkbcommon.so.0` and `libdav1d.so.7` (for example `libxkbcommon` + `dav1d` on Arch/Fedora, `libxkbcommon0` + `libdav1d7` on Debian/Ubuntu); wallpaper backends and `xdg-utils` are optional.

### Cargo

```sh
cargo install --git https://github.com/SONGOKU00mjk/foto --locked --features full
```

`--features full` enables Rofi themes, KDL config, SVG text, AVIF and JPEG XL. Drop it for the smaller core build.

### Nix

A flake and derivation are provided:

```sh
nix profile install github:SONGOKU00mjk/foto
# or
nix build github:SONGOKU00mjk/foto
```

CI validates the Rust build; the Nix expressions are provided as a convenience and are not built in CI.

### From source

Requirements: Rust **1.88+**, `pkg-config`, `libxkbcommon` headers, and `libdav1d` headers for AVIF. A C compiler is needed by some dependencies.

```sh
git clone https://github.com/SONGOKU00mjk/foto.git
cd foto
cargo build --release --locked --features full
./target/release/foto --version
```

## Quick start

```sh
foto                                  # application launcher (drun)
foto --show images                    # image browser (favorites or current directory)
foto images ~/Pictures/Wallpapers     # browse a folder
foto --show filebrowser               # file browser
foto --show window                    # toplevel window switcher
foto --show ssh                       # SSH hosts
foto --dmenu < list.txt               # Rofi-style dmenu
foto wallpaper ~/Pictures/wall.png    # apply a wallpaper directly
```

Use `--lines`, `--width`, `--anchor`, `--prompt`, `--theme`, `--sort` and `--config` to tweak a run. Global options and per-mode layout overrides live in the config file.

## Modes

| Mode | What it does |
| --- | --- |
| `drun` | Desktop applications from `.desktop` files, with icons, keywords and frecency ordering. |
| `run` | Executables from `$PATH`, backed by a cached index; `Shift+Enter` launches in `$TERMINAL`. |
| `dmenu` | Stdin line picker; supports Rofi/Fuzzel metadata, icons, multi-select and index output. |
| `images` / `wallpaper` | Image browser with grids, preview, inspect and wallpaper application. |
| `filebrowser` | Directory browser with previews, hidden-toggle and `xdg-open`. |
| `window` | Foreign-toplevel list and activation. |
| `ssh` | Hosts from `~/.ssh/config` and `known_hosts`. |
| `combi` | Searches several modes at once and launches the selected result. |
| `script` | External Rofi `modi`-style script mode (`ROFI_RETV` 0/1/2, custom input, headers). |

`foto --show <mode>` opens a mode directly; `default_mode` sets the default. Tab / Shift+Tab cycle through the configured modes.

## Images and wallpapers

- **Grid navigation:** `Left` / `Right` move one cell (continuing across row edges); `Up` / `Down` move one full row by the column count. Scrolling is aligned to whole rows, so columns stay in place. In list and inspect views, `Left` / `Right` act as previous / next.
- **Inspect:** `Space` opens fullscreen inspect. `h` / `j` / `k` / `l` navigate, `t` toggles the HUD, and `Space` / `Esc` closes it. Animated GIF and WebP files play in preview and inspect.
- **Organization:** filter by typing, sort with `Ctrl+S` (name, newest, oldest, largest, smallest, random), quick-jump to favorites with `Alt+1`..`Alt+9`.
- **Apply a wallpaper:** select an image in `images` or `wallpaper` and press `Enter`; the configured `[wallpaper]` action runs and `foto` exits. Filebrowser launches use `xdg-open`.

### Wallpaper backends

Set `[wallpaper] backend` in the config (or `command = "..."` for a custom action):

| Backend | Invocation | Notes |
| --- | --- | --- |
| `auto` | probes running processes/sockets | `awww`/`swww-daemon` → `hyprpaper` → `wally` → `swaybg` → `wbg` → `mpvpaper` |
| `awww` / `swww` | `awww img PATH ...` | transition type/step/fps/duration/bezier, resize mode, outputs |
| `swaybg` | `swaybg -i PATH -m MODE [-o OUTPUT] [-c COLOR]` | spawn-and-replace with `wait_ms` grace period |
| `wally` | `wally [-o OUTPUT] -i PATH -m MODE [-b COLOR]` | Rust `swaybg`-style setter; same lifecycle as swaybg |
| `hyprpaper` | `hyprctl hyprpaper ...` | legacy `reload`/`preload`/`wallpaper`/`unload` and automatic fallback for hyprpaper ≥ 0.8 |
| `wbg` | `wbg` + configurable `wbg_args` | spawn-and-replace |
| `mpvpaper` | `mpvpaper` + configurable `mpvpaper_args` | video wallpapers |
| `custom` | shell template or argv array | placeholders: `{path}`, `{raw_path}`, `{filename}`, `{dir}`, `{output}`, `{width}`, `{height}` |

`spawn-and-replace` backends start the new process, wait `wait_ms`, then send `SIGTERM` only to older matching processes in the same Wayland session and target output. `wally` is detected before `swaybg` in `auto` mode. `[wallpaper] color` maps to wally `-b` (padding color) so the image stays visible; `wally` `-c` would replace the image with a solid color.

## Rofi and Fuzzel compatibility

`foto` accepts the common Rofi and Fuzzel picker flags and protocols:

- **Flags:** `--dmenu` / `-dmenu`, `--prompt` / `-p`, `--lines`, `--width`, `--anchor`, `--theme` / `-theme`, `--image-preview`, `--accept-nth`, `--multi-select`, `--index` / `--format i`, `--only-match`, `--password`, `--sort`.
- **Input:** lines, Rofi metadata (`\0icon\x1f...`, `\0info\x1f...`, `\0meta\x1f...`, `\0nonselectable\x1ftrue`), and Rofi-style headers.
- **Output:** selected text, selected index, or a field via `--accept-nth`; multi-select prints one entry per line in source order.
- **Script mode:** `[script] command = [...]` runs an external modi-style program with `ROFI_RETV` 0/1/2, `ROFI_INFO`, and custom input passed as the first argument; it parses `prompt`, `info`, `icon`, `meta`, `no-custom`, `keep-selection`, `data` and row metadata.
- **Themes:** `.rasi` files and Rofi `config.rasi` are supported, including `@import` and `@theme "name"`. Theme lookup checks `$XDG_CONFIG_HOME/rofi/themes`, `~/.local/share/rofi/themes`, `$XDG_DATA_DIRS/rofi/themes`, and `/usr/share/rofi/themes`; add more with `FOTO_ROFI_THEME_DIRS=dir1:dir2`.

Unsupported `.rasi` layout properties are ignored with a concise warning. Styling maps colors, fonts, padding, borders, radius, line count and window sizing; `foto` is not a full Rofi layout engine. See [docs/COMPATIBILITY.md](docs/COMPATIBILITY.md) for the flag and property matrix.

### Using an existing Rofi config

```sh
foto --dmenu --theme ~/.config/rofi/config.rasi
# or in ~/.config/foto/config.toml:
# theme_rasi = "~/.config/rofi/config.rasi"
```

A config with `@theme "nord"` resolves `nord.rasi` from the theme directories above. Sample files live in [`examples/rofi/`](examples/rofi/).

## Configuration

Discovery order: `--config`, then `$XDG_CONFIG_HOME/foto/config.toml`, then `config.kdl` (when built with `config-kdl`), then defaults. Start from [`config.example.toml`](config.example.toml) or [`config.example.kdl`](config.example.kdl).

```toml
[general]
default_mode = "drun"
terminal = "foot"
# theme_rasi = "~/.config/rofi/config.rasi"

[layout]
width = "50%"
lines = 8
anchor = "center"
preset = "list"            # list | grid | list-split | grid-split

[colors]
background = "#1e1e2e"
foreground = "#cdd6f4"
selection_background = "#45475a"
border = "#45475a"
highlight = "#f9e2af"

[images]
columns = 4
aspect = "1:1"
sort = "name"

[wallpaper]
backend = "auto"           # wally | swaybg | awww | swww | hyprpaper | wbg | mpvpaper | custom
```

- `[modes.<name>]` overrides `[layout]` per mode, for example a larger `grid-split` window for `images` or a different prompt for `drun`.
- `[images]` controls columns, aspect, captions, favorites, recursion, sort order, thumbnail/preview buckets and cache limits.
- `[wallpaper]` selects the backend or a custom `command`; `[keybindings]` remaps every action; `[combi]`, `[script]` and `[custom]` configure advanced modes.
- Rofi `.rasi` themes are opt-in via `--theme` or `theme_rasi` (feature `rasi`); KDL config is opt-in via `config-kdl`.

## Keybindings

All actions are remappable in `[keybindings]`. Defaults:

| Action | Default keys |
| --- | --- |
| Up / previous | `Up`, `Ctrl+p`, `Ctrl+k` |
| Down / next | `Down`, `Ctrl+n`, `Ctrl+j` |
| Left / Right | `Left` / `Right` (grid cells; previous / next in list and inspect) |
| Page up / down | `PageUp` / `PageDown` |
| First / last | `Home` / `End` |
| Accept / cancel | `Enter` / `Escape` |
| Mode next / previous | `Tab`, `Ctrl+Tab` / `Shift+Tab`, `Ctrl+Shift+Tab` |
| Inspect images or filebrowser | `Space` |
| Sort next | `Ctrl+S` |
| Toggle hidden files | `Ctrl+H` |
| Favorite 1..9 | `Alt+1`..`Alt+9` |

Inspect mode: `h` / `j` / `k` / `l` navigate and `t` toggles the HUD.

## Performance

Release build on Arch Linux x86_64, 9 samples per mode after 2 warmups. Host is a wlroots session at 1920x1080; nested results are from Sway 1.12, Hyprland 0.57.2, Niri 26.04, River 0.2.6 and Labwc 0.20.3.

| Metric | Result |
| --- | --- |
| Cold start, `drun` | 5.6–7.3 ms on Sway/Hyprland/host; 16.5 ms on nested Niri |
| Cold start, `dmenu` | 4.6–7.1 ms on Sway/Hyprland/host; 16.0 ms on nested Niri |
| Active RSS, launchers | 9.2–12.7 MiB |
| Active RSS, image browser | 20–37 MiB (127-image grid, 5,200-image folder) |
| Filter 10k items + redraw | 2.3–2.6 ms |
| Cached 5,200-image grid | 33.7 ms host; 16.9 ms on nested Hyprland |
| Idle background memory | 0 MB (single-shot process) |
| Core / full binary | 4.70 MB / 7.74 MB |

Reproduce launcher, input and image timings with `./scripts/bench.sh` (see the script for fixture setup).

### Feature builds

| Feature | Binary size | Adds |
| --- | ---: | --- |
| default (core) | 4.70 MB | launcher, dmenu, images, wallpapers, filebrowser, window, ssh, combi, script |
| `rasi` | 4.76 MB | Rofi `.rasi` themes and configs |
| `config-kdl` | 4.74 MB | KDL config parser |
| `svg-text` | 5.57 MB | SVG text and embedded raster images |
| `codec-avif` | 5.17 MB | AVIF decoding (system `libdav1d`) |
| `codec-jxl` | 6.30 MB | JPEG XL decoding |
| `full` | 7.74 MB | all of the above |

## Compositors

`foto` targets Wayland compositors that implement `zwlr_layer_shell_v1`:

- Sway, Hyprland, Niri, River (0.2.x / wlroots 0.16), Labwc, and other wlr-layer-shell compositors.
- River ≥ 0.5 uses `river_layer_shell_v1` instead of wlr-layer-shell and is not currently supported; use River 0.2.x or a wlr-layer-shell compositor.
- `window` activation requires `zwlr_foreign_toplevel_manager_v1`. Compositors exposing only `ext-foreign-toplevel-list-v1` can list windows but not activate them.
- X11, GNOME/Mutter and other non-layer-shell desktops are not supported.
- Rofi `.rasi` support is a style-mapping subset, not a full layout engine; see [docs/COMPATIBILITY.md](docs/COMPATIBILITY.md).
- Very large (8K+) source images are decoded fully before downscaling and can approach the 128 MiB image-mode memory budget.
- Optional AVIF/JPEG XL decoding, KDL config and SVG text are feature-gated; the core build ignores `.avif` / `.jxl` files.

## Building and testing

```sh
cargo build --release --locked --features full
cargo test                      # 145 core tests
cargo test --features full      # 157 tests with all features
./scripts/ci.sh                 # fmt, clippy (core + full), tests, core size guard
```

CI runs on Ubuntu with `rustfmt`, `clippy`, tests for both feature sets, and a hard 6 MB core-binary size guard. See [docs/PACKAGING.md](docs/PACKAGING.md) for packaging details and compositor integration snippets.

## Documentation

- [docs/COMPATIBILITY.md](docs/COMPATIBILITY.md) — Rofi/Fuzzel flags, modes, `.rasi` mapping, script protocol and wallpapers.
- [docs/BRAND.md](docs/BRAND.md) — logo files, icon sizes, palette and usage guidelines.
- [docs/PACKAGING.md](docs/PACKAGING.md) — installation channels, build features, distribution packaging and compositor integration.
- [config.example.toml](config.example.toml) and [config.example.kdl](config.example.kdl) — annotated configuration reference.
- [examples/rofi/](examples/rofi/) — a sample `config.rasi` with `@theme "nord"` and a matching theme.
- [docs/screenshots/](docs/screenshots/) — screenshots used in this README.

## Brand

The foto mark is a camera aperture with an amber cursor on a Nordic palette. Asset files, sizes and usage notes live in [docs/BRAND.md](docs/BRAND.md) and [assets/logo/](assets/logo/).

<p align="center">
  <img src="assets/logo/foto-icon-dark.png" alt="foto icon on dark background" width="88">
  &nbsp;&nbsp;
  <img src="assets/logo/foto-icon-light.png" alt="foto icon on light background" width="88">
</p>

## License

`foto` is free software licensed under the **GNU General Public License v3.0 or later** (`GPL-3.0-or-later`). See [LICENSE](LICENSE).

The bundled JetBrainsMono Nerd Font subset is licensed under the SIL Open Font License; its license is included in [`assets/fonts/`](assets/fonts/).

## Acknowledgements

- [JetBrains Mono](https://www.jetbrains.com/lp/mono/) and the Nerd Fonts project for the embedded default font subset.
- Rofi and Fuzzel for the picker conventions and script protocol that `foto` aims to stay compatible with.
- [wally](https://github.com/SONGOKU00mjk/wally), the Rust wallpaper setter supported as a first-class backend.
