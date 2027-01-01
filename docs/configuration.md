# Configuration

`foto` is configured with a TOML file. Optionally, builds with the `config-kdl` feature accept KDL instead. The annotated examples [config.example.toml](../config.example.toml) and [config.example.kdl](../config.example.kdl) cover the supported sections and most keys with their defaults; see the tables below for the full list.

## Configuration discovery

Without `--config`, `foto` looks in `$XDG_CONFIG_HOME/foto` (usually `~/.config/foto`):

1. `config.toml`
2. `config.kdl`, only when built with the `config-kdl` feature (included in `full`); without that feature discovery ignores `config.kdl`
3. built-in defaults

`--config PATH` (or `-config PATH`) reads `PATH` instead. A `.kdl` file given with `--config` is parsed as KDL only in a `config-kdl` build; in other builds it is parsed as TOML and reported as an error. `config.toml` always wins when both files exist.

Config values are validated while loading. Invalid values are reported with the section/key name, for example:

```text
foto: /home/me/.config/foto/config.toml: general.default_mode: unknown mode 'launcher' (expected drun, run, dmenu, images, filebrowser, wallpaper, window, ssh, combi, script, history)
```

Unrecognized keys are ignored. `--version` and `--help` do not load the config.

## KDL form

KDL builds use the same section and key names as TOML. A section is a block; a scalar is `key value`; a list repeats values as arguments:

```kdl
general {
    default_mode "drun"
    terminal "foot"
    // modes "drun" "run" "images" "filebrowser" "window" "ssh" "combi"
}

layout {
    width "50%"
    lines 8
    anchor "center"
    preset "list"
    margins {
        top 0
        right 0
        bottom 0
        left 0
    }
}

colors {
    background "#1e1e2e"
    foreground "#cdd6f4"
}

images {
    favorites "~/Pictures/Wallpapers" "~/Pictures/Screenshots"
    columns 4
    aspect "1:1"
}

mouse {
    hover_select false
    double_click_ms 400
    wheel_rows 3
    wheel_grid_rows 1
}

keybindings {
    up "Up" "ctrl+p" "ctrl+k"
    accept "Enter"
}

modes {
    images {
        preset "grid-split"
        lines 4
    }
}
```

`//` and `/* ... */` comments are supported. See [config.example.kdl](../config.example.kdl) for a complete file. KDL and TOML feed the same configuration model; KDL supports an empty `general.modes` list to disable the mode cycle, and rejects an empty `combi.modes` list like TOML. Invalid `layout.preset`, `matching.mode`, and `matching.case` values are rejected with a clear error.

## Precedence

For a single run, settings are layered in this order (later wins):

1. Built-in defaults.
2. The config file: `[layout]`, `[colors]`, and the feature sections.
3. A Rofi theme loaded with `--theme` or `[general] theme_rasi`, for the fields the theme maps (colors and global layout values).
4. Per-mode overrides in `[modes.<name>]`.
5. Command-line layout flags: `--width`, `--anchor`, `--lines`, `--prompt`.

The Rofi/Fuzzel parity flags are CLI-only: `--selected-row`, `--hover-select`, `--auto-select`, `--mesg`, `--select`, `--filter`, `--placeholder`, and `--counter` (see [Compatibility](COMPATIBILITY.md#flags) for semantics). `--hover-select` turns on `[mouse] hover_select` for the run (it is ORed with the config value and never turns it off).

`--theme` beats `theme_rasi`; `--config` beats discovery; an explicit `--show`/subcommand mode beats `default_mode`. A config file is parsed and validated before the theme and CLI flags are applied.

The browser modes `images` and `filebrowser` have browser-friendly defaults that apply when the corresponding field was not set explicitly in `[layout]`, by the theme (where mapped), or in `[modes.<name>]`:

| Field | `images` default | `filebrowser` default |
| --- | --- | --- |
| `preset` | `grid-split` | `list-split` |
| `width` | `80%` | `80%` |
| `height` | `70%` | `70%` |
| `lines` | `6` | `6` |

Other modes keep the `[layout]` defaults (`list`, `50%`, height derived from `lines`, `8` lines).

## `[general]`

| Key | Type | Default | Description |
| --- | --- | --- | --- |
| `default_mode` | mode name | `"drun"` | Mode opened when no mode is requested. Accepts `drun`, `run`, `dmenu`, `images`, `filebrowser`, `wallpaper`, `window`, `ssh`, `combi`, `script`, `history`. `"wallpaper"` is an alias for `"images"` (entries apply wallpapers). This does **not** make a single file apply directly; it only selects the mode. |
| `terminal` | string | `$TERMINAL`, else `"foot"` | Terminal command used for terminal launches (desktop entries with `Terminal=true`, SSH hosts, and `accept-terminal`). Split like a command line, so `terminal = "foot --hold"` is valid. Launches use `TERMINAL -e program args`. |
| `modes` | list of mode names | `drun, run, images, filebrowser, window, ssh, combi, history` (`script` added when configured; `history` only while enabled) | Order for `Tab` / `Shift+Tab`. `[]` disables mode switching. `dmenu` never participates in the cycle. If the initial mode is not listed, it is inserted. |
| `mode_switcher` | bool | `false` | Draw the optional mode-switcher strip in the header when more than one mode is available. |
| `theme_rasi` | path | unset | Rofi `.rasi` file or Rofi `config.rasi`; `~` is expanded. Requires a `rasi` build (included in `full`). `--theme` overrides it. See [Themes](themes.md). |

Mode switching is also disabled when `foto` is opened through `--dmenu`, `--image-preview`, or the `images` / `wallpaper` subcommands.

## `[layout]`

| Key | Type | Default | Description |
| --- | --- | --- | --- |
| `preset` | `list`, `grid`, `list-split`, `grid-split` | `list`; browser defaults above | `list` shows rows, `grid` shows thumbnail cells, `list-split` / `grid-split` add a preview pane for the selected entry. |
| `width` | dimension | `50%`; browser default `80%` | Pixel width (`700`, `700px`) or percentage of the targeted output. |
| `height` | dimension | unset (derived) | Optional fixed height. When omitted, height is `padding * 2 + header + lines * row_height`, capped to the output. Browser default is `70%`. |
| `lines` | integer ≥ 1 | `8`; browser default `6` | Visible rows (or grid capacity) requested. With a fixed `height`, fewer rows may fit. |
| `anchor` | name or `0`–`8` | `"center"` | Placement on the output. See [Anchor values](#anchor-values). |
| `margins` | table `{top,right,bottom,left}` | all `0` | Logical pixels from the output edges. Only edges that the anchor pins use their margin; axes without an anchor are centered by the compositor. |
| `font` | string | `"JetBrainsMono Nerd Font"` | Font family. The default is an embedded JetBrains Mono Nerd Font subset (Latin text, punctuation, symbols, box drawing); other families load from system fonts with a generic monospace/sans-serif fallback. |
| `font_fallback` | list of strings | `[]` | Extra fallback faces tried in order (family name, generic family, or font file path) for glyphs the primary font does not cover. Entries are trimmed; an empty entry is a configuration error. |
| `font_size` | number (> 0, at most 200) | `16` | Logical pixels. Rows are `font_size * 1.55` tall unless `row_height` is set. |
| `direction` | `auto`, `ltr`, `rtl` | `auto` | Chrome layout direction. `auto` picks `rtl` when the locale language is right-to-left (read from `LC_ALL`, `LC_CTYPE`, `LC_MESSAGES`, then `LANG`; languages `ar`, `he`, `iw`, `fa`, `ur`, `ps`, `sd`, `ug`, `yi`, `dv`, `ckb`, `nqo`, `syr`). RTL requires a binary built with the `rtl` feature; in a core build, starting with RTL fails with an error naming the setting and feature. Images are never mirrored. |
| `text_align` | `auto`, `left`, `right`, `center` | `auto` | Alignment of each text string inside its box. `auto` = start edge (left in LTR, right in RTL); `left`/`right` are geometric edges and are allowed with either direction. |
| `row_height` | number (> 0) | unset | Row height in logical pixels; also used as the header height. |
| `padding` | number ≥ 0 | `12` | Inner padding in logical pixels. |
| `border_width` | number ≥ 0 | `1` | Window border width in logical pixels; `0` removes the border. |
| `border_radius` | number ≥ 0 | `8` | Corner radius in logical pixels. |
| `background_opacity` | number 0–1 | `0.95` | Multiplies the alpha of `colors.background`. |
| `output` | output name | unset | Target a named Wayland output (for example `"DP-1"`) instead of the focused/entered output. If the name does not exist, `foto` exits with the available output names. |
| `prompt` | string | mode-specific | Prompt label. Also settable per mode and with `--prompt` / `-p`. |

### Anchor values

| Value | Names accepted |
| --- | --- |
| `0` | `center`, `centre` |
| `1` | `top-left`, `topleft`, `northwest`, `nw` |
| `2` | `top`, `top-center`, `north`, `n` |
| `3` | `top-right`, `topright`, `northeast`, `ne` |
| `4` | `left`, `left-center`, `west`, `w` |
| `5` | `right`, `right-center`, `east`, `e` |
| `6` | `bottom-left`, `bottomleft`, `southwest`, `sw` |
| `7` | `bottom`, `bottom-center`, `south`, `s` |
| `8` | `bottom-right`, `bottomright`, `southeast`, `se` |

`foto` anchors at most one edge per axis; the compositor centers the window on an axis with no anchor. This avoids compositors stretching a surface when both opposite edges are anchored. For example, `anchor = "top"` uses `margins.top` and ignores the other margins.

## `[colors]`

| Key | Default | Used for |
| --- | --- | --- |
| `background` | `"#1e1e2e"` | Window fill, composited with `background_opacity`. |
| `foreground` | `"#cdd6f4"` | Primary text and icons. |
| `selection_background` | `"#45475a"` | Selected row/cell fill and preview/inspect background elements. |
| `selection_foreground` | `"#cdd6f4"` | Text on the selected row. |
| `border` | `"#45475a"` | Window border and separators. |
| `highlight` | `"#f9e2af"` | Matched characters, preview metadata accents, prompt accent. |

Colors accept `#rgb`, `#rgba`, `#rrggbb`, and `#rrggbbaa` (the `#` is optional). A Rofi theme can override these; see [Themes](themes.md).

## `[matching]`

| Key | Values | Default | Description |
| --- | --- | --- | --- |
| `mode` | `fuzzy`, `prefix`, `exact`, `regex` | `fuzzy` | Query matching. `regex` uses a small regex engine; an invalid expression matches nothing but custom input still works in dmenu. |
| `case` | `smart`, `insensitive`, `sensitive` | `smart` | `smart` is case-insensitive until the query contains an uppercase character. `--ignore-case` / `-i` forces insensitive for a run. |

Row metadata from dmenu and script modes (`meta`) is matched as extra searchable text without highlighting. Frecency bias applies to `drun` entries; `--only-match` / `-no-custom` disables accepting raw custom input.

## `[images]`

| Key | Type | Default | Description |
| --- | --- | --- | --- |
| `favorites` | list of paths | `[]` | Directories opened by `foto images` / `foto wallpaper` with no path; `~` is expanded. Also the targets of `Alt+1`..`Alt+9` (`favorite-1`..`favorite-9`) in `images` and `filebrowser`. A non-directory favorite (file or missing path) opens its parent directory in `filebrowser`; a parentless relative path is ignored. |
| `root` | path | unset | Fallback directory for `images` when `favorites` is empty, and the starting directory for `filebrowser` (before `favorites[0]`, then the current directory). |
| `recursive` | bool | `true` | Scan subdirectories when loading image folders. |
| `max_depth` | integer 0–64 | `8` | Maximum subdirectory depth for recursive scans. |
| `columns` | integer 1–16 | `4` | Preferred grid columns; the actual count is reduced when the window is too narrow for readable cells. |
| `aspect` | ratio | `"1:1"` | Grid cell width/height ratio, such as `"16:9"`, `"4:3"`, `"1:1"`, or a decimal. Range 0.05–20. |
| `show_captions` | bool | `true` | Draw file names under grid cells. |
| `sort` | sort name | `"name"` | `name`, `name-desc`, `newest`, `oldest`, `largest`, `smallest`, `random`. `Ctrl+S` cycles at runtime; `--sort` overrides for a run. |
| `cache_size_mb` | integer | `512` | Persistent thumbnail cache size limit in MiB. |
| `cache_ttl_days` | integer ≥ 1 | `90` | Cache entries not used for longer than this are pruned (age is measured from the last cache load, which refreshes the entry mtime). |
| `bucket` | integer 64–4096 | `512` | Thumbnail size bucket (longest edge) for grid cells; rounded up to a power of two after display-scale adjustment. |
| `preview_bucket` | integer 64–8192 | `2048` | Thumbnail size bucket for split preview and inspect. |
| `slideshow_interval` | integer seconds or duration | `5` | Wallpaper slideshow interval in `images`/`wallpaper` (integer seconds, or a duration string like `"5s"`, `"500ms"`, `"1m"`). Clamped to 500 ms–3600 s. |

`cell_width` is parsed and validated (minimum 16 px) for compatibility with older configs, but the current grid derives cell width from `columns`, the window width, and a minimum readable cell width; changing `cell_width` does not alter the layout.

Image discovery skips hidden entries, deduplicates files reached through symlinks, and skips symlink loops by tracking canonical directories. Supported formats and codec features are listed in the [compatibility reference](COMPATIBILITY.md#image-formats).

## `[mouse]`

| Key | Type | Default | Description |
| --- | --- | --- | --- |
| `hover_select` | bool | `false` | Move the selection to the row under the pointer as it moves over selectable rows (outside inspect). When `false`, hover only highlights the row and does not change the selection. `--hover-select` / `-hover-select` turns this on for a run. |
| `double_click_ms` | integer 100–2000 | `400` | Maximum delay between two clicks on the same selectable row for the second click to accept it, like `Enter`. Clicks on different rows or after the window start a new click sequence. Out-of-range values are clamped. |
| `wheel_rows` | integer 1–50 | `3` | List rows scrolled per wheel notch in list views (`list`, `list-split`). The wheel scrolls the viewport rather than moving the selection by itself; if the selected row scrolls out of view, the selection moves to the nearest visible selectable row. Out-of-range values are clamped. |
| `wheel_grid_rows` | integer 1–50 | `1` | Grid rows scrolled per wheel notch in grid views (`grid`, `grid-split`); one grid row is one grid column's worth of cells, i.e. `columns` entries. Out-of-range values are clamped. |

The pointer uses the same geometry as rendering: a click selects the row or grid cell under the pointer, a click on the preview pane or its metadata enters inspect in browser modes, and gaps, the scrollbar track, and clipped rows do not select. The scrollbar is draggable. In multi-select mode, `Ctrl+click` toggles the row's mark and `Shift+click` marks the range from the anchor row; without `--multi-select` both modifier clicks just select. In `window` mode a double-click activates the window under the pointer. In inspect, clicking the canvas double-click-resets the fit, dragging pans a zoomed image, the wheel zooms around the pointer over the canvas, and clicking the HUD toggles it. Right-click dispatches the `context-menu` action (see [Actions and defaults](#actions-and-defaults)): in inspect it opens the context menu anchored at the pointer; elsewhere it is a no-op.

```toml
[mouse]
hover_select = true
double_click_ms = 400
wheel_rows = 3
wheel_grid_rows = 2

[keybindings]
context-menu = ["Menu"]
```

## `[wallpaper]`

| Key | Type | Default | Description |
| --- | --- | --- | --- |
| `backend` | name | `"auto"` | `auto`, `awww`, `swww`, `swaybg`, `wally`, `hyprpaper`, `wbg`, `mpvpaper`, or `custom`. `auto` probes running daemons/processes and sockets. |
| `command` | string or argv list | unset | Custom command. When set, it takes precedence over `backend`. A string runs through `sh -c`; a list is executed as argv. `backend = "custom"` requires a command. |
| `output` | string | unset | Target output override; otherwise the focused Wayland output is used. |
| `transition_type` | string | unset | `awww`/`swww` `--transition-type`. |
| `transition_step` | integer ≤ 255 | unset | `--transition-step`. |
| `transition_fps` | integer 1–240 | unset | `--transition-fps`. |
| `transition_duration` | seconds, (0, 60] | unset | `--transition-duration`. |
| `transition_bezier` | string | unset | `--transition-bezier`. |
| `resize_mode` | string | unset | `--resize-mode`. |
| `outputs` | list of output names | `[]` | `awww`/`swww` `--outputs` (joined with commas). |
| `mode` | `fill`, `fit`, `stretch`, `center`, `tile` | `"fill"` | Scaling mode for `swaybg` and `wally`. `wbg` gets its options from `wbg_args`; `foto` does not inject `-m` for it. |
| `color` | 6- or 8-digit hex | unset | `swaybg -c`; for `wally` this is passed as `-b` (padding color). |
| `wait_ms` | integer ≤ 5000 | `120` | Delay before terminating older spawn-and-replace instances. |
| `hyprpaper_mode` | `reload` or `compat` | `"reload"` | Request style for `hyprpaper`; both fall back to the hyprpaper ≥ 0.8 `wallpaper ,PATH` request when the legacy reload/preload request is rejected. |
| `wbg_args` | argv list | `[]` | Extra options inserted before the image path; placeholders are expanded. |
| `mpvpaper_args` | argv list | `[]` | Extra options inserted before the output and path; placeholders are expanded. |

Placeholders for `command` and `[custom]` commands: `{path}` (canonical path; shell-quoted in shell templates), `{raw_path}` (unquoted path), `{filename}`, `{dir}`, `{output}` (focused output or `[wallpaper] output`), `{width}`, `{height}` (natural image dimensions). In argv lists no shell quoting is applied and placeholders expand inside each argument. Missing `{output}` or unreadable dimensions produce a clear error instead of an empty replacement. With `--multi-select` marks, `{paths}` (shell-quoted list in shell templates, or one argv argument per path when it is a whole argv argument) and `{paths_nul}` (argv whole-argument only; an error in shell templates) expand to every marked path in row order. See [Wallpapers](wallpapers.md) for backend details and examples.

## `[combi]`

| Key | Type | Default | Description |
| --- | --- | --- | --- |
| `modes` | list of mode names | `["drun", "run", "images"]` | Modes searched together. Cannot include `combi`, `dmenu`, `script`, or `history`; must not be empty. `window` is accepted but contributes no entries yet (toplevels are only collected in the standalone `window` mode). `wallpaper` is accepted as an alias for `images`. |
| `badges` | bool | `true` | Prefix each result with its source mode badge. |
| `caps` | table of mode name/alias → integer ≥ 0 | `{}` (unlimited) | Maximum entries loaded from each source mode. `0` or an absent key means unlimited. Each source's loaded order is truncated **before** merging and sorting, so a cap can drop an entry that would otherwise rank high. Keys accept the same names and aliases as the combi prefixes (`drun`, `run`, `images`/`wallpaper`/`img`, `window`/`win`, `ssh`, `filebrowser`/`files`/`fb`); unknown modes, negative/non-integer values, and two keys for the same mode are configuration errors naming the key. |

```toml
[combi]
modes = ["drun", "run", "ssh", "images", "filebrowser"]
badges = true

[combi.caps]
drun = 50
run = 0        # unlimited
```

```kdl
combi {
    modes "drun" "run" "ssh" "images" "filebrowser"
    badges true
    caps {
        drun 50
        run 0
    }
}
```

### Combi scope prefixes

Only in `combi` mode, the query may begin with optional spaces, a scope token, and optional spaces; the rest of the query is matched against entries from that source mode only. Tokens are case-insensitive and must end at whitespace or the end of the query:

| Token | Source mode |
| --- | --- |
| `dr`, `drun` | `drun` |
| `run` | `run` |
| `img`, `images`, `wallpaper` | `images` |
| `win`, `window` | `window` |
| `ssh` | `ssh` |
| `files`, `fb`, `filebrowser` | `filebrowser` |

`dr >foo` scopes to `drun` and searches `>foo`; `dr>foo` is literal text (no prefix) because `>` is not whitespace. A backslash before `>` makes it literal: `dr\>foo` is a literal query, while after a scope prefix `\>` in the remainder unescapes to `>` (`dr \>foo` searches `>foo`). Unknown words are literal query text.

While a prefix is active, a read-only chip such as `[drun]` is drawn in the header after the prompt. Removing the prefix, clearing the input, or switching to another mode clears it (returning to a cached combi tab with the prefix still in its preserved query re-shows it). Source badges and entry actions are unchanged.

Each combi entry keeps its original action: a run entry launches in a terminal on `accept-terminal`, an image applies a wallpaper, a directory from a filebrowser combi entry switches to `filebrowser` at that directory. Tab switching caches each mode's state.

## `[script]`

| Key | Type | Default | Description |
| --- | --- | --- | --- |
| `command` | string or argv list | unset | External Rofi `modi`-style program. A string runs through `sh -c` (so `~` and `$VARS` expand); an argv list runs directly without shell expansion. `script` mode errors if no command is configured. |
| `prompt` | string | `"Script"` (or `[modes.script] prompt`) | Initial prompt; the script's `prompt` header can replace it. |

`script` mode is appended to the default Tab cycle when `[general] modes` is unset and a command is configured. The protocol — callback values, environment variables, headers, custom input argument placement, and persisted `data` — is documented in [Scripting and protocols](scripting.md).

## `[custom]`

Keys `custom-1` through `custom-19` map action slots to command templates (string for shell, argv list for direct execution). Bind keys in `[keybindings]` with `custom-1 = ["ctrl+o"]`. Placeholders and quoting are the same as `[wallpaper] command`.

- In `images` and `filebrowser`, the command runs detached for the selected entry and the browser stays open. With `--multi-select` and marks it receives the marked paths in row order (`{paths}`/`{paths_nul}`).
- In `dmenu`, the configured key exits with status `10 + slot` (for example `custom-1` → 10, `custom-19` → 28) and prints the current selection, if any (marked rows, one per line in row order).
- In other modes the key does nothing.

See [Custom actions](scripting.md#custom-actions).

## `[history]`

Input history records the text you accepted so it can be reused. Every successful accept
records the same text that the `copy` action puts on the clipboard, one entry per output
line, most recent first, deduplicated by exact text. Empty lines and password input
(`--password`) are never recorded. Entries store the text, the mode that produced them,
the last-used time, and a use count.

| Key | Type | Default | Description |
| --- | --- | --- | --- |
| `enabled` | bool | `true` | Record history and expose the `history` mode. `false` stops recording and removes `history` from the Tab cycle; `--show history` / `default_mode = "history"` then fail with a clear error. |
| `recents` | bool | `false` | Show matching recent entries pinned at the top of the list when a non-dmenu mode opens with an empty query. Only entries recorded from the same mode match; typing searches the full list normally. |
| `max_entries` | integer | `100` | Maximum stored entries, clamped to 10–1000; `0` restores the default. |

`history` is a regular mode: select it with `--show history`, `default_mode = "history"`, or
`Tab`. It lists stored entries most recent first and `Enter` prints the selected text (with
the same `--index` / `--accept-nth` behavior as `dmenu`). `--dmenu` and `history` cannot be
combined, and `history` cannot be listed in `[combi] modes`. `[history] recents` applies to
`drun`, `run`, `ssh`, `images`, `filebrowser`, `combi`, and `window`; it does not apply to
`dmenu`, `history` itself, or `script`.

History is stored at `$XDG_STATE_HOME/foto/history.bin` (default
`~/.local/state/foto/history.bin`). Writes are atomic and private to the user; a corrupt,
truncated, or oversized file is ignored safely and treated as empty.

```toml
[history]
enabled = true
recents = true
max_entries = 200
```

## `[modes.<name>]`

Each profile accepts the same keys as `[layout]`. Per-mode overrides are layered on top of the global layout and a loaded Rofi theme. Mode names are `drun`, `run`, `dmenu`, `images`, `filebrowser`, `window`, `ssh`, `combi`, `script`, and `history`. Because `wallpaper` is an alias that resolves to the `images` mode, configure the image browser with `[modes.images]`; a `[modes.wallpaper]` block would not be selected.

```toml
[modes.images]
preset = "grid-split"
width = "80%"
height = "70%"
lines = 4

[modes.filebrowser]
preset = "list-split"
width = "70%"

[modes.drun]
prompt = "Applications"
```

Prompt priority depends on the mode:

- For regular modes: `--prompt` > `[modes.<name>] prompt` > `[layout] prompt` > built-in mode prompt (`Applications`, `Run`, empty for `dmenu`, `Images`, `Files`, `Windows`, `SSH`, `Search`, `History`).
- For `script` mode: the script's `prompt` header (at runtime) > `[script] prompt` > `--prompt` > `[modes.script] prompt` > `[layout] prompt` > `Script`.

For `filebrowser`, the default label includes the current directory (`Files  ~/Pictures`).

## `[keybindings]`

Bindings map an action name to a key chord string, or to a list of chords. Binding a list **replaces all default bindings** for that action; an empty list unbinds it. All actions, including navigation, inspect, `accept-terminal`, `Tab` switching, favorites, and custom slots, are remappable.

```toml
[keybindings]
accept = ["Enter", "ctrl+Return"]
up = ["Up", "ctrl+p"]
inspect = ["Space"]
accept-terminal = ["shift+Enter"]
custom-1 = ["ctrl+o"]
```

Chords are case-insensitive. Modifiers: `ctrl` (also `control`, `ctl`), `shift`, `alt` (also `mod1`), `super` (also `mod4`, `logo`, `win`). Key names: single characters, `up`, `down`, `left`, `right`, `pageup`/`prior`, `pagedown`/`next`, `home`, `end`, `enter`/`return`, `escape`/`esc`, `tab`, `backspace`/`bs`, `delete`/`del`, `space`, `insert`/`ins`, `menu` (aliases `context-menu`, `compose`), `f1`–`f24`. Examples: `ctrl+p`, `shift+Tab`, `alt+1`, `ctrl+Return`.

### Actions and defaults

| Action | Config name (aliases) | Default keys | Behaviour |
| --- | --- | --- | --- |
| Up | `up` (`previous`, `prev`) | `Up`, `ctrl+p`, `ctrl+k` | Move up / previous. In a grid, one row up; in inspect, previous image. |
| Down | `down` (`next`) | `Down`, `ctrl+n`, `ctrl+j` | Move down / next. In a grid, one row down. |
| Left | `left` | `Left` | Grid: one cell left. List/inspect: previous. In `filebrowser` with an empty query (and not inspecting): parent directory. |
| Right | `right` | `Right` | Grid: one cell right. List/inspect: next. |
| Page up | `page-up` (`pageup`, `page-prev`) | `PageUp` | Move one viewport up. |
| Page down | `page-down` (`pagedown`, `page-next`) | `PageDown` | Move one viewport down. |
| Home | `home` (`first`) | `Home` | First row. |
| End | `end` (`last`) | `End` | Last row. |
| Accept | `accept` (`confirm`) | `Enter` | Launch an application/executable, open a directory, apply a wallpaper, activate a window, or print the selected dmenu/script row. |
| Cancel | `cancel` (`close`) | `Escape` | Leave inspect if open; otherwise close. A cancelled dmenu exits with status 1; other modes exit 0. |
| Accept terminal | `accept-terminal` | `shift+Enter` | In multi-select, toggle a mark and advance. For `run` entries and run entries in `combi`, launch in `$TERMINAL`. In `script` mode, act like Accept (including the custom-input callback). Otherwise act like Accept. |
| Copy | `copy` | `ctrl+c` | Copy the current selection payload to the Wayland clipboard and show a short status toast in the header; the window stays open. Works in list, grid, and inspect. Payload: the formatted selection (`dmenu`/`history`/`script` rows, including `--index` and `--accept-nth`), the command line for `drun`/`run`/`combi` command entries, the host for `ssh`, the bare path for browsers (multi-select: one path per line), or the window title for `window`. On a compositor without data-control protocols the toast reports `clipboard not supported by compositor`. |
| Mode next | `mode-next` | `Tab`, `ctrl+Tab` | Switch to the next configured mode (when switching is available). |
| Mode previous | `mode-prev` | `shift+Tab`, `ctrl+shift+Tab` | Switch to the previous configured mode. |
| Inspect | `inspect` | `Space` | Toggle fullscreen inspect for an image in `images`/`filebrowser`. Outside browser modes, Space types a space. |
| Inspect up | `inspect-up` | `h`, `k` | Inspect-only: previous image. Ignored outside inspect, so `h` and `k` type normally. |
| Inspect down | `inspect-down` | `j`, `l` | Inspect-only: next image. Ignored outside inspect. |
| Inspect HUD | `inspect-hud` (`toggle-hud`, `hud`) | `t` | Inspect-only: toggle the information HUD. Ignored outside inspect. |
| Inspect zoom in | `inspect-zoom-in` (`zoom-in`) | `=`, `+`, `shift+plus` | Inspect-only: zoom the image 1.25x toward the canvas centre (max 8x). Ignored outside inspect. |
| Inspect zoom out | `inspect-zoom-out` (`zoom-out`) | `-` | Inspect-only: zoom out 1.25x (min 1x, at which the image is fitted and centred). Ignored outside inspect. |
| Inspect zoom reset | `inspect-zoom-reset` (`zoom-reset`) | `0` | Inspect-only: reset the zoom and pan to fit. Ignored outside inspect. |
| Inspect pan left | `inspect-pan-left` (`pan-left`) | `shift+Left` | Inspect-only: pan a zoomed image left by 5% of the canvas. Ignored outside inspect. |
| Inspect pan right | `inspect-pan-right` (`pan-right`) | `shift+Right` | Inspect-only: pan a zoomed image right by 5% of the canvas. Ignored outside inspect. |
| Inspect pan up | `inspect-pan-up` (`pan-up`) | `shift+Up` | Inspect-only: pan a zoomed image up by 5% of the canvas. Ignored outside inspect. |
| Inspect pan down | `inspect-pan-down` (`pan-down`) | `shift+Down` | Inspect-only: pan a zoomed image down by 5% of the canvas. Ignored outside inspect. |
| Sort next | `sort-next` (`sort-cycle`) | `ctrl+s` | Cycle the image/file sort order. |
| Toggle hidden | `toggle-hidden` (`hidden`) | `ctrl+h` | Show/hide dotfiles in `filebrowser`. |
| Context menu | `context-menu` (`contextmenu`, `menu`) | `Menu` | Opens the inspect context menu in inspect (Copy path, Open, Apply wallpaper, Add/Remove from favorites, Custom slots, Close), centred when opened from the keyboard; a no-op elsewhere. Right-click dispatches the same action anchored at the pointer. While the menu is open, only `up`/`down`, `accept`, `cancel`, and `context-menu` act. |
| Favorite 1–9 | `favorite-1` … `favorite-9` | `alt+1` … `alt+9` | Jump to `[images] favorites[N-1]` in `images`/`filebrowser`. Ignored in other modes. A non-directory favorite in `filebrowser` opens its parent directory. |
| Slideshow | `slideshow` (`slideshow-toggle`, `slide-show`) | `s` | Start/stop the wallpaper slideshow in `images`/`filebrowser` (browser modes only; in inspect, only for an image). Outside inspect a plain `s` types in the query/input; a modified remapping (for example `ctrl+s`, which is taken by `sort-next`) dispatches the action. Stops on manual navigation, accept, cancel, mode switch, text edit, or pointer selection. While active, the HUD and preview metadata strip show `slideshow`. |
| Favorite add | `favorite-add` (`favorites-add`) | `ctrl+f` | Add the selected path to the persistent favorites overlay. Acts in `images`/`filebrowser` and while inspecting an image (selection and inspect stay open). |
| Favorite remove | `favorite-remove` (`favorites-remove`) | `ctrl+shift+f` | Remove the selected path from favorites (config favorites become tombstones; overlay additions are dropped). |
| Custom 1–19 | `custom-1` … `custom-19` | unbound | Run the matching `[custom]` slot. A slot without a command does nothing. |
| Toggle mark | `toggle-mark` (`mark`, `mark-toggle`) | `ctrl+Space` | Multi-select only: toggle the current row's mark and move down to the next row. A no-op without `--multi-select`. |
| Window close | `window-close` (`close-window`) | `Delete`, `ctrl+w` | In `window` mode (outside inspect), close the selected window (or every marked window in row order). Requires `zwlr_foreign_toplevel_manager_v1`; on an ext-only compositor an explanatory error is printed and the launcher stays open. Session/logout/reboot entries are refused. |
| Window minimize | `window-minimize` (`minimize`) | `ctrl+m` | In `window` mode (outside inspect), minimize the selected window (or every marked window in row order). Same wlr requirement and error behavior as `window-close`. |

In inspect, the regular navigation actions (`up`, `down`, `left`, `right`, `page-up`, `page-down`, `home`, `end`, `accept`) also apply; `h`/`k`/`j`/`l`/`t` are simply the default inspect bindings. The image zooms from 1x (fit) to 8x in 1.25x steps; at 1x the image is always centred. The context menu opened by `Menu` or right-click offers Copy path, Open, Apply wallpaper, Add/Remove from favorites, `custom-1`-`custom-19`, and Close; only Close leaves inspect. Typing is disabled in inspect, so remapping inspect actions is optional. With the default keymap, `Backspace` with an empty query in `filebrowser` goes to the parent directory; there is no dedicated Backspace action, but binding `Backspace` to another action overrides that behavior.

Favorites only jump in the two browser modes. In `drun`, `run`, `ssh`, `window`, `combi`, `dmenu`, `script`, and `history`, favorite keys do nothing.

### Favorites overlay and slideshow

`favorite-add` / `favorite-remove` (also the inspect context menu's Add/Remove from favorites) write to `$XDG_STATE_HOME/foto/favorites`; the overlay is merged with `[images] favorites` at startup and after every change. Effective favorites keep config order minus removed (tombstoned) entries, then overlay additions in the order they were added; duplicates are collapsed. `favorite-1`..`favorite-9` index the effective list, and favorite rows show a `★` badge in list/grid. The overlay is rewritten atomically with private permissions; a corrupt overlay is ignored with a warning on stderr and the config favorites still apply.

The slideshow (`slideshow`, default `s`) advances the selection every `[images] slideshow_interval` (default 5 s) and applies each image through the configured `[wallpaper]` backend or command on a detached worker thread, so the UI never blocks. It wraps at the end of the list and skips non-image rows (a directory row moves the selection without applying a wallpaper). Any manual navigation/accept/cancel/mode switch/text edit/pointer selection stops it. Toggling `s` in inspect while an image is shown starts or stops it; zooming, panning, or toggling the HUD does not.

## Files and environment

| Path / variable | Purpose |
| --- | --- |
| `$XDG_CONFIG_HOME/foto/config.toml` (or `config.kdl`) | User configuration. |
| `$XDG_CACHE_HOME/foto/drun-index.bin` | Cached application index. Invalidated when a `.desktop` file's path, size, or modification time changes (or when entries are added/removed). |
| `$XDG_CACHE_HOME/foto/run-index.bin` | Cached `$PATH` executable index. Invalidated when directory contents or executable bits change. |
| `$XDG_CACHE_HOME/foto/thumbs/` | Persistent thumbnail cache (LRU eviction and TTL pruning). |
| `$XDG_CACHE_HOME/foto/themes/` | Compiled Rofi theme cache (`<sha256>.bin`). |
| `$XDG_STATE_HOME/foto/frecency.bin` | Launch counts and recency used to rank `drun` entries. |
| `$XDG_STATE_HOME/foto/history.bin` | Input history: accepted text per mode, MRU first (see `[history]`). Corrupt files are ignored safely. |
| `$XDG_STATE_HOME/foto/hyprpaper-wallpaper` | Last wallpaper applied through `hyprpaper` `compat` mode, used to unload the previous image. |
| `$XDG_STATE_HOME/foto/favorites` | Favorites overlay (`FOTOFAV1` binary: added paths and removed/tombstone paths). Managed by `favorite-add`/`favorite-remove`, the inspect menu, and `foto favorites list|add|remove`; merged with `[images] favorites`. |
| `~/.ssh/config`, `~/.ssh/known_hosts` | Host list for `ssh` mode. |
| `$XDG_DATA_HOME/applications`, `$XDG_DATA_DIRS/applications` | Application directories scanned by `drun` (higher-priority directories shadow lower ones by desktop ID). |
| `$TERMINAL` | Default terminal when `[general] terminal` is unset; fallback `foot`. |
| `FOTO_ROFI_THEME_DIRS` | Colon-separated extra directories searched first for `@import` / `@theme`. |
| `FOTO_DEBUG_TIMING` | Print theme cache status and image-loading timings to stderr. |
| `FOTO_DEBUG_MEDIA` | Print media scheduling/result diagnostics to stderr. |
| `FOTO_DEBUG` | Print layer-surface sizing diagnostics to stderr. |

`$XDG_CONFIG_HOME` defaults to `~/.config`, `$XDG_CACHE_HOME` to `~/.cache`, `$XDG_DATA_HOME` to `~/.local/share`, and `$XDG_STATE_HOME` to `~/.local/state`.

## Common recipes

**Bigger image browser with a preview pane and a light theme**

```toml
[general]
default_mode = "images"
terminal = "foot --hold"

[layout]
width = "85%"
height = "75%"
border_radius = 12

[colors]
background = "#eceff4"
foreground = "#2e3440"
selection_background = "#d8dee9"
selection_foreground = "#2e3440"
border = "#4c566a"
highlight = "#bf616a"

[images]
favorites = ["~/Pictures/Wallpapers", "~/Pictures/Screenshots"]
columns = 5
aspect = "16:9"
sort = "newest"
show_captions = true
```

**Rofi theme instead of inline colors**

```toml
[general]
theme_rasi = "~/.config/rofi/config.rasi"
```

**A custom action and favorite jump in the image browser**

```toml
[custom]
custom-1 = "wl-copy {path}"
custom-2 = ["foot", "-e", "imv", "{raw_path}"]

[keybindings]
custom-1 = ["ctrl+y"]
custom-2 = ["ctrl+o"]
favorite-1 = ["alt+1"]
```

**Browse ~/Pictures and apply wallpapers with aww**

```toml
[images]
favorites = ["~/Pictures"]

[wallpaper]
backend = "awww"
transition_type = "grow"
transition_duration = 0.6
```

**Default to the image browser while keeping the wallpaper picker as a direct command**

```toml
[general]
default_mode = "images"
```

Then `foto` opens the image browser, while `foto wallpaper /path/to/file.png` still applies that one file directly.

## Validation and troubleshooting

- Unknown action names in `[keybindings]` and invalid chords fail at load time with the key name.
- Unknown modes in `default_mode`, `general.modes`, and `combi.modes` fail with the accepted list.
- `combi.modes` cannot contain `combi`, `dmenu`, `script`, or `history`. Selecting `history` while `[history] enabled = false` fails with a clear error.
- `[combi.caps]` keys must be mode names or aliases (`drun`, `run`, `images`/`wallpaper`/`img`, `window`/`win`, `ssh`, `filebrowser`/`files`/`fb`). Unknown keys, negative or non-integer values, and two keys that resolve to the same mode fail at load time naming the key (for example `combi.caps.dr: duplicate cap for mode 'drun'`); KDL caps take one bare integer per entry.
- Out-of-scope Rofi flags (`-theme-str`, `-dump-theme`, `-dump-config`, `--dmenu0`, `--with-nth`, `--no-sort`) are rejected as unknown options; see the [compatibility reference](COMPATIBILITY.md#flags).
- `[history] max_entries` is clamped to 10–1000 (0 restores 100); `enabled` and `recents` must be booleans.
- `images.columns` must be 1–16, `max_depth` ≤ 64, `cache_ttl_days` ≥ 1, `bucket` 64–4096, `preview_bucket` 64–8192.
- `wallpaper.color` must be 6 or 8 hex digits; `wallpaper.mode` must be `fill`, `fit`, `stretch`, `center`, or `tile`; `wait_ms` ≤ 5000; `transition_fps` 1–240; `transition_step` ≤ 255; `transition_duration` in (0, 60].
- `background_opacity` must be between 0 and 1; dimensions must be positive; `lines` at least 1.
- `[mouse]` values out of range are clamped rather than rejected: `double_click_ms` 100–2000, `wheel_rows` and `wheel_grid_rows` 1–50. A wrong type (for example `hover_select = "yes"` or a negative number) fails at load time.
- Empty `wallpaper.command`, `script.command`, or `custom-*` values are rejected; an argv list must start with a program.
- If `--theme` / `theme_rasi` is set in a build without the `rasi` feature, `foto` exits with a message naming the feature. Rebuild with `--features rasi` or `--features full`, or unset the theme.

For run-time errors (wallpaper failures, missing fonts, no layer shell), see [Troubleshooting](development.md#troubleshooting).
