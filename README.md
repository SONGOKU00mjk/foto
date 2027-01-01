# foto

**A fast, keyboard-driven Wayland launcher, `dmenu` replacement, and image / wallpaper browser written in Rust.**

<p align="center">
  <img src="docs/screenshots/images.png" alt="foto image browser showing a wallpaper preview and thumbnail grid" width="100%">
</p>

`foto` is a single-shot Wayland client that covers the everyday workflows of a desktop launcher: application launch, `dmenu` scripting, image and file browsing, per-output wallpapers, window switching, SSH hosts, combined search, and input history. It reads Rofi `.rasi` themes and configs, so existing pickers and scripts mostly keep working. It exits as soon as you pick something or press `Escape`; there is no daemon and no idle process.

It is built around three ideas:

- **Open instantly, stay out of the way.** One small binary, an embedded font subset, and cached indexes; no GPU stack, no background service.
- **Rofi-compatible where it matters.** `--dmenu`, multi-select, Rofi/Fuzzel flags, dmenu metadata and headers, the script (`modi`) protocol, and a useful subset of `.rasi` themes and Rofi configs.
- **A real image browser.** Thumbnail grids, split preview, fullscreen inspect with HUD, animation playback, favorites, custom actions, and wallpaper application built in.

## Screenshots

| Application launcher | `dmenu` with a Rofi theme |
| --- | --- |
| ![foto application launcher with icons and Nord palette](docs/screenshots/launcher.png) | ![foto dmenu with Rofi Nord theme](docs/screenshots/dmenu.png) |

| File browser | Image inspect |
| --- | --- |
| ![foto file browser with preview pane](docs/screenshots/filebrowser.png) | ![foto fullscreen image inspect](docs/screenshots/inspect.png) |

## Highlights

- **Modes:** `drun`, `run`, `dmenu`, `images` (alias `wallpaper`), `filebrowser`, `window`, `ssh`, `combi`, `history`, and `script`. `Tab` / `Shift+Tab` cycle the configured modes.
- **Pickers and scripts:** Rofi single-dash and Fuzzel double-dash flags, streaming dmenu stdin, icons/metadata/nonselectable rows, NUL headers (`prompt`, `no-custom`), multi-select, index and field output, clipboard copy with `Ctrl+C`, and a script mode with `ROFI_RETV`/`ROFI_INFO`/`ROFI_INPUT`/`ROFI_DATA` (plus `FOTO_*` aliases).
- **Images:** persistent LRU/TTL thumbnail cache, visible-first async decoding, grid/split layouts, filtering, sorting, favorites overlay, inspect with HUD, zoom and pan, wallpaper slideshow, context menu, animated GIF/WebP preview, SVG and SVGZ, and bounded decoding.
- **Wallpapers:** `awww`/`swww`, `swaybg`, `wally`, `hyprpaper`, `wbg`, `mpvpaper`, or a custom command; `foto wallpaper FILE` applies one file directly; auto-detection and safe spawn-and-replace.
- **File browser and windows:** directory navigation, hidden-file toggle, previews, `xdg-open` launches; foreign-toplevel listing with MRU ordering, activation, close, minimize, and icons via `zwlr_foreign_toplevel_manager_v1`, with list-only support through `ext-foreign-toplevel-list-v1`.
- **Mouse and Arabic RTL:** click, double-click, hover, wheel scrolling, scrollbar dragging, right-click context menu, and inspect zoom/pan on the pointer; right-to-left chrome, bidi text, and Arabic shaping with system font fallback when built with the `rtl` feature.
- **History and favorites:** on-disk input history with an optional `history` mode and per-mode recents, plus a persistent favorites overlay managed from the UI or `foto favorites`.
- **Themes and config:** TOML config (optional KDL via feature), remappable keys, per-mode layouts, and Rofi `.rasi` themes/configs with imports, `@theme`, a compiled cache, selector precedence, and UTF-8 support.
- **Packaging:** prebuilt Arch/deb/rpm/portable releases, a one-line installer, and a Nix flake.

## Installation

The quickest path is the one-line installer. It detects your distribution, installs missing runtime libraries, downloads the matching prebuilt release, verifies its SHA-256 checksum, and installs it:

```sh
curl -fsSL https://raw.githubusercontent.com/SONGOKU00mjk/foto/main/scripts/install.sh | bash
```

Prebuilt x86_64 Linux assets are published on the [Releases page](https://github.com/SONGOKU00mjk/foto/releases/latest) with `SHA256SUMS`:

| Asset | For | Install |
| --- | --- | --- |
| `foto-<version>-1-x86_64.pkg.tar.zst` | Arch Linux, EndeavourOS, Manjaro, ... | `sudo pacman -U ./foto-<version>-1-x86_64.pkg.tar.zst` |
| `foto_<version>-1_amd64.deb` | Debian, Ubuntu (with `libdav1d7`) | `sudo apt install ./foto_<version>-1_amd64.deb` |
| `foto-<version>-1.x86_64.rpm` | Fedora, RHEL, ... | `sudo dnf install ./foto-<version>-1.x86_64.rpm` |
| `foto-<version>-x86_64-unknown-linux-gnu.tar.gz` | any glibc x86_64 system | extract and install `foto` into `~/.local/bin` or `/usr/local/bin` |

Other channels:

```sh
# Cargo (full features)
cargo install --git https://github.com/SONGOKU00mjk/foto --locked --features full

# Nix (flake; not built in CI)
nix profile install github:SONGOKU00mjk/foto
```

For portable installs, local Arch packages, `--dry-run`, `--user`, `--from-source`, `--core`, `--no-deps`, and building from source, see [Installing and packaging](docs/PACKAGING.md). Runtime libraries are `libxkbcommon` and, for AVIF/full builds, `libdav1d`; wallpaper backends, `xdg-utils`, and a terminal are optional.

## Quick start

```sh
foto                                  # application launcher (drun)
foto --dmenu < list.txt               # Rofi-style dmenu
printf 'a\nb\nc\n' | foto --dmenu -p Pick --index
foto --show images                    # image browser (favorites/root/current dir)
foto images ~/Pictures/Wallpapers     # browse a folder
foto --show filebrowser               # file browser
foto --show window                    # toplevel window switcher
foto --show ssh                       # SSH hosts
foto wallpaper ~/Pictures/wall.png    # apply a wallpaper directly
foto wallpaper ~/Pictures/Wallpapers  # open the wallpaper picker
foto --show history                   # input history (most recent first)
foto favorites list                   # effective favorites (config + overlay)
foto favorites add ~/Pictures/Wallpapers/wall.png
foto favorites remove ~/Pictures/Wallpapers/old.png
```

Use `--lines`, `--width`, `--anchor`, `--prompt`, `--theme`, `--sort`, and `--config` to tweak a run. Global options and per-mode layout overrides live in the config file; start from [config.example.toml](config.example.toml) or [config.example.kdl](config.example.kdl).

## Modes

| Mode | What it does |
| --- | --- |
| `drun` | Desktop applications from `.desktop` files, with icons, localized names/keywords, and frecency ordering. |
| `run` | Executables from `$PATH`, backed by a cached index; `accept-terminal` / `Shift+Enter` launches in the terminal. |
| `dmenu` | Stdin line picker; supports Rofi/Fuzzel metadata, icons, NUL headers, multi-select, and index/field output. |
| `images` / `wallpaper` | Image browser with grids, preview, inspect (HUD, zoom, pan, context menu), animation, slideshow, favorites, mouse and keyboard control, and wallpaper application. |
| `filebrowser` | Directory browser with previews, hidden-file toggle, parent navigation, mouse navigation, inspect, and `xdg-open`. |
| `window` | Foreign-toplevel list ordered by recent use, with icons and activation, close, and minimize (list-only on compositors exposing only `ext-foreign-toplevel-list-v1`). |
| `ssh` | Hosts from `~/.ssh/config` and `known_hosts`, launched with `ssh` in a terminal. |
| `combi` | Searches several modes at once, keeps each entry's original action, and launches the selected result. |
| `history` | Input history recorded by previous accepts, most recent first. Default-on; disabled by `[history] enabled = false`. |
| `script` | External Rofi `modi`-style script mode with callbacks, headers, custom input, and persisted data. |

`foto --show <mode>` opens a mode directly; `[general] default_mode` sets the default, and `[general] modes` controls the `Tab` cycle. `images` and `wallpaper` are the same browser: `wallpaper` is an alias that selects it for the wallpaper workflow. `foto --show wallpaper` and `default_mode = "wallpaper"` open the picker; only `foto wallpaper FILE` (a single non-directory path) applies a file directly.

Images: `Left`/`Right` move a grid cell, `Up`/`Down` move a row, `Space` opens inspect (`h`/`j`/`k`/`l` navigate, `t` toggles the HUD, `=`/`-`/`0` zoom and reset, `Shift+arrows` pan), `Ctrl+S` cycles sort, `Alt+1`..`Alt+9` jump to favorites, `Ctrl+F`/`Ctrl+Shift+F` add/remove favorites, `s` toggles the slideshow while inspecting, `Ctrl+C` copies the selection, and `Enter` applies the wallpaper. `Escape` closes inspect or the window.

Mouse: in any list or grid, click selects, double-click accepts, the wheel scrolls, and the scrollbar drags; `Ctrl`/`Shift+click` toggle or range-mark rows in multi-select, and right-click opens the inspect context menu. In inspect, drag pans a zoomed image and the wheel zooms around the pointer. Arabic and other right-to-left scripts are supported through `layout.direction`, `text_align`, and `font_fallback` when `foto` is built with the `rtl` feature (included in `full` and the release packages); see [Configuration](docs/configuration.md) and [Compatibility](docs/COMPATIBILITY.md).

## Documentation

- **Tutorial:** [Getting started](docs/getting-started.md) — install and walk through launcher, dmenu, images, wallpapers, files, multi-select, history, Arabic RTL, themes, and script mode.
- **How-to guides:** [Wallpapers](docs/wallpapers.md) · [Themes](docs/themes.md) · [Scripting and protocols](docs/scripting.md) · [Development](docs/development.md)
- **Reference:** [Configuration](docs/configuration.md) · [Compatibility](docs/COMPATIBILITY.md) · [Packaging](docs/PACKAGING.md) · [config.example.toml](config.example.toml) · [config.example.kdl](config.example.kdl)
- **Explanation:** [Architecture](docs/architecture.md) — event loop, media pipeline, modes, install/packaging flow, design constraints.
- **Examples:** [examples/rofi/](examples/rofi/) — a sample Rofi config and Nord theme; [scripts/modi-demo.sh](scripts/modi-demo.sh) — a sample script mode; [docs/screenshots/](docs/screenshots/) — screenshots used here.

## Building and testing

```sh
cargo build --release --locked --features full
./scripts/ci.sh                 # installer tests, fmt, clippy, tests, core + full size guards
cargo test --locked             # core unit tests
cargo test --locked --features full
python3 scripts/compat-smoke.py # live Rofi/Fuzzel/adapter smoke suite (needs Wayland)
```

CI runs on Ubuntu with `rustfmt`, clippy and tests for core and full features, and hard size budgets: 6 MB for the core release binary and 10 MB for the full-feature release binary. See [Development](docs/development.md) for build features, installer tests, compatibility smoke, benchmarks, release packaging, and the Nix caveat.

## Compositors

`foto` targets Wayland compositors implementing `zwlr_layer_shell_v1`, including Sway, Hyprland, Niri, River 0.2.x, Labwc, and other wlr-layer-shell compositors. River ≥ 0.5 (`river_layer_shell_v1`), X11, GNOME/Mutter, and other non-layer-shell desktops are not supported. Window activation requires `zwlr_foreign_toplevel_manager_v1`; compositors exposing only `ext-foreign-toplevel-list-v1` can list windows but not activate them. The Rofi `.rasi` layer is a style-mapping subset, not a full layout engine. See [Compatibility](docs/COMPATIBILITY.md) for details.

## License

`foto` is free software licensed under the **GNU General Public License v3.0 or later** (`GPL-3.0-or-later`). See [LICENSE](LICENSE).

The bundled JetBrainsMono Nerd Font subset is licensed under the SIL Open Font License; its license is included in [assets/fonts/](assets/fonts/).

## Acknowledgements

- [JetBrains Mono](https://www.jetbrains.com/lp/mono/) and the Nerd Fonts project for the embedded default font subset.
- Rofi and Fuzzel for the picker conventions and script protocol that `foto` stays compatible with.
- [wally](https://github.com/SONGOKU00mjk/wally), the Rust wallpaper setter supported as a first-class backend.
