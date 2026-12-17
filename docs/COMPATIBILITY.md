# Compatibility reference

`foto` is designed as a drop-in replacement for the common Rofi `dmenu` and Fuzzel picker workflows, with extra modes for images, wallpapers, files, windows and SSH. This document lists the supported flags, protocols, theme properties and backends.

## Flags

Both Rofi-style single-dash flags and Fuzzel-style double-dash flags are accepted for picker options.

| Purpose | Rofi-style | Fuzzel-style | Notes |
| --- | --- | --- | --- |
| Stdin dmenu | `-dmenu` | `--dmenu` | reads lines; `--` is not required |
| Prompt | `-p PROMPT` | `--prompt PROMPT` | Rofi also uses `-p` |
| Lines | `-lines N` | `--lines N` | visible rows |
| Width | `-width PX` or `%` | `--width PX` or `%` | percentage of focused output |
| Anchor | `-location 0..8` or name | `--anchor NAME` | `--location` alias |
| Theme | `-theme PATH` | `--theme PATH` | `.rasi` file or Rofi `config.rasi` |
| Image preview | `-image-preview` | `--image-preview` | stdin entries are image paths |
| Print index | `-index` / `-format i` | `--index` / `--format i` | `s` prints selected text |
| Accept Nth field | `-accept-nth N` | `--accept-nth N` | whitespace-separated field of the selection |
| Multi-select | `-multi-select` | `--multi-select` | one result per line, in source order |
| Case handling | `-ignore-case` | `--ignore-case` | smart-case is the default |
| Only match | `-no-custom` | `--only-match` | Enter requires an existing row |
| Password | `-password` | `--password` | input is masked |
| Sort | `-sort MODE` | `--sort MODE` | `name`, `name-desc`, `newest`, `oldest`, `largest`, `smallest`, `random` |

Global options: `--show <mode>`, `--config <path>`, `--help`, `--version`.

## Input and output formats

Plain lines are shown as entries. Rofi metadata can be appended to a line after a NUL byte, with fields separated by `0x1f` (`\x1f`):

```text
Launch Firefox\0icon\x1ffirefox\0info\x1fsecret\0meta\x1fweb browser\0nonselectable\x1ftrue
```

- `icon` names an icon-theme icon (resolved at runtime).
- `info` is returned to scripts as `ROFI_INFO`.
- `meta` keywords participate in matching.
- `nonselectable` rows are skipped by navigation and acceptance.
- With `--accept-nth N`, Enter prints the N-th field of the chosen line instead of the full line.

## Script (`modi`) protocol

`[script] command = ["/path/to/script"]` (or a shell template) runs an external Rofi modi-style program. The script receives:

- `ROFI_RETV=0` for initial invocation
- `ROFI_RETV=1` with `ROFI_INFO` when the selection changes
- `ROFI_RETV=2` with custom input as the first argument when Enter is pressed on an unmatched query

Output is a stream of NUL-prefixed headers followed by rows:

| Header | Meaning |
| --- | --- |
| `\0prompt\x1fText` | prompt label |
| `\0no-custom\x1ftrue` | disable custom input |
| `\0keep-selection\x1ftrue` | keep the selected row after custom input |
| `\0data\x1f...` | opaque data returned with the selection |
| `\0markup-rows\x1ftrue` | accepted, but Pango markup is not rendered |
| rows with `icon` / `info` / `meta` | same metadata format as dmenu |

Custom input is sent when Enter is pressed with a query that does not match an existing row. A script that returns rows keeps the window open so the new row can be confirmed. `markup-rows` triggers a warning; plain text is drawn.

## Rofi `.rasi` themes and configs

Pass a theme with `--theme path.rasi` or set `[general] theme_rasi`. A Rofi `config.rasi` can be used directly; `@import` and `@theme "name"` are resolved. Theme lookup order:

1. `FOTO_ROFI_THEME_DIRS` (colon-separated extra directories)
2. `$XDG_CONFIG_HOME/rofi/themes` (default `~/.config/rofi/themes`)
3. `~/.local/share/rofi/themes`
4. `$XDG_DATA_DIRS/rofi/themes`
5. `/usr/share/rofi/themes`

Supported mappings include:

- Colors: `background-color`, `text-color`, `border-color`, `@define-color`, `@theme` / `@import` variables.
- Font family and size (`font: "Family 15"`), padding, margins and element spacing.
- Borders (`border`, `border-color`, `border-radius`), window `width` / `height`, `lines`.
- `element selected` / `element-text selected` selection colors.
- Widget-tree blocks such as `window`, `mainbox`, `inputbar`, `prompt`, `entry`, `listview`, `element`, `element-text`, `mode-switcher`, `textbox` and `icon-current-entry` are accepted.

Unsupported properties (for example `background-image`, `modi`, `show-icons`, `columns`, `orientation`, `children`) are ignored with one warning each. `.rasi` support is a style-mapping subset, not a complete Rofi layout engine. Theme files are fingerprinted into the compiled theme cache, so editing a theme or an imported file invalidates the cache.

## Wallpaper backends

| Backend | Invocation | Notes |
| --- | --- | --- |
| `auto` | probes processes and sockets | order: `awww`/`swww-daemon` → `hyprpaper` → `wally` → `swaybg` → `wbg` → `mpvpaper` |
| `awww` | `awww img <path>` + options | falls back to `swww` when `awww` is absent |
| `swww` | `swww img <path>` | alias of the same option set |
| `swaybg` | `swaybg -i <path> -m <mode> [-o <output>] [-c <color>]` | spawn-and-replace; `wait_ms` grace period |
| `wally` | `wally [-o <output>] -i <path> -m <mode> [-b <color>]` | Rust `swaybg`-style setter; same lifecycle as swaybg |
| `hyprpaper` | `hyprctl hyprpaper ...` | legacy reload/compat requests; automatic fallback to hyprpaper ≥ 0.8 `wallpaper ,<path>` |
| `wbg` | `wbg` + `wbg_args` | extra argv appended before the path |
| `mpvpaper` | `mpvpaper` + `mpvpaper_args` | output name / `all` appended after options |
| `custom` | `[wallpaper] command` | shell template or argv array |

Empty `awww`/`swww` fallbacks, missing binaries and failed `awww`/`hyprctl` commands surface a non-zero exit with the adapter error. Spawn-and-replace backends start the replacement in its own session, wait `wait_ms`, then SIGTERM only older matching processes in the same Wayland session and target output.

`wally` is a foreground process like `swaybg`, so `auto` detects it only when an instance is already running. Set `backend = "wally"` in `[wallpaper]` to use it as the wallpaper setter. `config.color` maps to wally `-b` (padding color for `fit`/`center`); wally `-c` replaces the image with a solid color.

## Window and compositor support

- `foto` requires `zwlr_layer_shell_v1`: Sway, Hyprland, Niri, River 0.2.x / wlroots 0.16, Labwc and similar compositors.
- `window` mode lists toplevels via `zwlr_foreign_toplevel_manager_v1`. Activation requires the wlr manager; compositors exposing only `ext-foreign-toplevel-list-v1` can list windows but not activate them. Neither protocol exposes an urgent flag.
- River ≥ 0.5 uses `river_layer_shell_v1` and is not supported by the current wlr-layer-shell backend.
- X11, GNOME/Mutter and non-layer-shell desktops are not supported.

## Tested compatibility

The repository includes `scripts/compat-smoke.py`, a self-contained suite with mock executables that covers 35 scenarios: Rofi/Fuzzel dmenu flags, multi-select, custom placeholders, image-preview and `images -` pipelines, `images`/`wallpaper` subcommands, `default_mode`, `--show wallpaper`, run/ssh/combi/mode switching, script selection and custom input, `.rasi` compile and cache hits, every wallpaper adapter, auto-detection priority, failure surfacing and filebrowser `xdg-open`.

Live checks are also part of development: real `swaybg` and `wally` under nested Sway, real `hyprpaper` 0.8.5 under nested Hyprland, Rofi config/theme selection, and window activation on wlroots and Hyprland.
