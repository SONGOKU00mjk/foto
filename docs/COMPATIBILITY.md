# Compatibility reference

`foto` is designed as a drop-in replacement for common Rofi `dmenu` and Fuzzel picker workflows, with extra modes for images, wallpapers, files, windows, SSH hosts, and scripts. This page lists flags, modes, input/output protocols, script callbacks, theme mappings, wallpaper backends, and compositor support. For task-oriented instructions, see [Scripting and protocols](scripting.md), [Themes](themes.md), and [Wallpapers](wallpapers.md).

## Modes

| Mode | Notes |
| --- | --- |
| `drun` | Applications from XDG application directories, frecency-ranked. |
| `run` | Executables from `$PATH`, cached. |
| `dmenu` | Stdin picker; one-shot, never in the Tab cycle. |
| `images` | Image browser; `Enter` applies a wallpaper, `s` toggles the slideshow (in inspect; outside inspect a plain `s` types in the query unless remapped to a modified chord), `Ctrl+F`/`Ctrl+Shift+F` add/remove favorites (persisted overlay merged with `[images] favorites`; `★` badge on favorite rows). |
| `wallpaper` | Alias for `images`. `--show wallpaper` / `default_mode = "wallpaper"` open the picker. |
| `filebrowser` | Directory browser; files open with `xdg-open`. |
| `window` | Foreign-toplevel list, activation, close, and minimize (wlr; ext lists only). MRU order, desktop-entry icons, and `[app_id]` badges. |
| `ssh` | Hosts from `~/.ssh/config` and `known_hosts`. |
| `combi` | Combined search over configured modes. |
| `script` | External Rofi `modi`-style script. `modi` is accepted as a mode-name alias. |
| `history` | Input history recorded by previous accepts, most recent first. Default-on; disabled by `[history] enabled = false`. |

Every mode can be selected with `--show <mode>` and as `default_mode`. `dmenu` is a one-shot stdin picker: `--dmenu`, `--show dmenu`, and `default_mode = "dmenu"` all run the stdin path, and `dmenu` is never in the Tab cycle. `general.modes` sets the Tab order; `history` is appended before `script` by default while enabled, and `script` is appended when configured and `general.modes` is unset. `history` is a regular mode (`--show history`, `default_mode = "history"`, `Tab`), cannot be combined with `--dmenu`, and cannot be listed in `combi.modes`; when `[history] enabled = false`, selecting it fails with a clear error and nothing is recorded. `[history] recents = true` pins matching recent entries at the top of empty-query lists in the non-dmenu, non-script modes. Mode switching is disabled for `--dmenu`, `--image-preview`, `dmenu`, and the `images`/`wallpaper` subcommands.

## Flags

Both Rofi-style single-dash and Fuzzel-style double-dash flags are accepted. Unknown flags are rejected with a message.

| Purpose | Rofi-style | Fuzzel-style | Notes |
| --- | --- | --- | --- |
| Stdin dmenu | `-dmenu` | `--dmenu` | Reads lines; `--` is not required. |
| Prompt | `-p PROMPT`, `-prompt PROMPT` | `--prompt PROMPT` | A `prompt` header can replace it later. |
| Lines | `-lines N` | `--lines N` | Visible rows; N ≥ 1. |
| Width | `-width PX` or `%` | `--width PX` or `%` | Positive pixels or percentage of the output. |
| Anchor | `-location 0..8`, `-anchor NAME` | `--anchor NAME`, `--location NAME` | Numeric Rofi locations and names are accepted (see [Configuration](configuration.md#anchor-values)). |
| Theme | `-theme PATH` | `--theme PATH` | `.rasi` file or Rofi `config.rasi`; needs the `rasi` feature. |
| Image preview | `-image-preview` | `--image-preview` | Stdin entries are image paths; opens the image browser. |
| Print index | `-index`, `-format i` | `--index`, `--format i` | `s` prints selected text; last of index/format wins. |
| Accept Nth field | `-accept-nth N` | `--accept-nth N` | N-th whitespace-separated field of the display text (1-based); takes precedence over `--index`. |
| Multi-select | `-multi-select` | `--multi-select` | `Shift+Enter`, `Ctrl+Space`, `Ctrl+click` mark/unmark; `Shift+click` marks a range; `Enter` applies/opens all marked rows in row order (or prints them one per line in `dmenu`/`script`). |
| Case handling | `-i` | `--ignore-case` | Forces case-insensitive matching for the run. |
| Only match | `-no-custom`, `-only-match` | `--only-match`, `--no-custom` | Enter requires an existing row; custom input disabled. |
| Normalize match | `-normalize-match` | `--normalize-match` | Fold Unicode variants and diacritics for fuzzy, prefix, and exact matching (see [Normalization](#normalization)). Regex matching is unaffected. |
| Selected row | `-selected-row N` | `--selected-row N` | 0-based index into the filtered rows; clamped to the list. A non-selectable row falls forward to the next selectable row, else the last selectable. Non-numeric or negative values are errors. In `--dmenu` it applies to the first non-empty batch. |
| Hover select | `-hover-select` | `--hover-select` | Move the selection with the pointer, like `[mouse] hover_select = true`. CLI only turns it on; the config key is still honored. |
| Auto select | `-auto-select` | `--auto-select` | When the query is non-empty and exactly one selectable row remains, select it automatically. Does not accept. |
| Header message | `-mesg STR` | `--mesg STR` | Right-aligned message in the header's trailing area, before tabs and the counter. |
| Preselect text | `-select TEXT` | `--select TEXT` | Preselect the first selectable filtered row whose text equals TEXT exactly. When absent, warns on stderr and keeps the normal selection. |
| Initial filter | `-filter TEXT` | `--filter TEXT` | Start with TEXT as the input query, then filter normally. Also applies to `--dmenu`. |
| Placeholder | `-placeholder STR` | `--placeholder STR` | Hint drawn in the empty input; visual only. |
| Match counter | `-counter` | `--counter` | Show `matched/total` in the header: visible rows after filtering / loaded entries. |
| Password | `-password` | `--password` | Masks typed input. |
| Sort | `-sort MODE` | `--sort MODE` | **Different from Rofi:** takes a sort mode: `name`, `name-desc`, `newest`, `oldest`, `largest`, `smallest`, `random`. |
| Config | `-config PATH` | `--config PATH` | Read a specific config file. |
| Mode | `-show NAME` | `--show NAME` | Open a specific mode. |
| Help / version | `-h`, `-v` | `--help`, `--version` | `--help` lists every mode and the direct-wallpaper rule. |

`--flag=value` / `-flag=value` forms are accepted for value options. `--` ends option parsing; remaining arguments are positional. `--lines 0`, `--accept-nth 0`, non-numeric or negative `--selected-row` values, and unknown sort/anchor/format values are errors.

The new parity flags are independent and may be combined. `--filter` runs first; `--select` then matches only among the filtered rows (so a row hidden by the filter is treated as absent and warns). `--selected-row` picks by row index after filtering and sorting; `--select` picks by exact text; if both are given, `--selected-row` is applied first and `--select` overrides it when it matches. `--auto-select` runs after each filter update and never accepts.

`--clipboard-owner` is an internal, undocumented flag used by `foto` to re-exec itself as the clipboard selection owner; it is not part of the public CLI and rejects being combined with other arguments.

Subcommands:

```sh
foto images [PATH...]      # image browser; "-" reads image paths from stdin
foto wallpaper [PATH...]   # direct apply for one file; picker otherwise
foto favorites list [--config <path>]  # effective favorites, one path per line
foto favorites add <path>  # add PATH to the favorites overlay
foto favorites remove <path>  # hide PATH with a tombstone
```

- `foto wallpaper PATH` applies `PATH` **directly** only when it is the single path, is not `-`, and is not a directory. It exits 0 on success and prints the adapter error on failure. No window opens, so there is no focused output; `{output}` requires `[wallpaper] output`.
- With no path, a directory, multiple paths, or `-`, `foto wallpaper` opens the image picker.
- Flags may appear before or after paths; relative paths are resolved from the current directory.
- `foto favorites ...` is dispatched before mode selection and needs no compositor. `list` prints the effective favorites (config `[images] favorites` merged with the overlay at `$XDG_STATE_HOME/foto/favorites`) one per line and exits 0; `add` and `remove` update the overlay atomically (private permissions), print nothing, and exit 0. `PATH` is normalized like the UI (`~` expansion and relative-to-current-directory). Errors (overlay unreadable/corrupt, config failure, bad usage) print `foto: favorites: ...` or a usage message on stderr and exit 1; `--help` exits 0. A corrupt overlay fails `favorite` CLI commands instead of being silently replaced, while the GUI ignores it with a stderr warning and keeps config favorites.

Intentional differences from Rofi/Fuzzel:

- Rofi's boolean `-sort` (sort matches) is not supported; `foto --sort` requires a sort mode and applies to image/file ordering.
- Rofi's `-show-icons`, `-markup-rows`, and `-matching` flags are not accepted; icons come from row metadata/mode logic, and `.rasi` is a style subset.
- Rofi `-normal-window` / X11 window modes do not exist; `foto` is Wayland layer-shell only.
- Rofi `-location` 0–8 follows Rofi's numeric positions; centered axes ignore margins.

Out of scope (not implemented and rejected as unknown options):

| Flag | Why it is out of scope |
| --- | --- |
| `-theme-str` | `.rasi` is a style subset; there is no live theme override parser. |
| `-dump-theme` | No theme writer; `--theme` only reads `.rasi`. |
| `-dump-config` | No config writer; config is TOML/KDL only. |
| `--dmenu0` | `--dmenu` already reads NUL-delimited row metadata and headers; plain lines remain the default. |
| `--with-nth` | Output field selection is covered by `--accept-nth`. |
| `--no-sort` | `--sort` takes a sort mode, and dmenu ties keep source order. |

Clipboard behavior:

- `ctrl+c` (action `copy`, remappable) copies the current selection payload to the Wayland clipboard via `ext_data_control_manager_v1`, falling back to `zwlr_data_control_manager_v1` (wlr-data-control). It does not close the window and shows a short header toast (`Copied path`, `Copied command`, `Copied 3 lines`, ...).
- Payloads: formatted selection for `dmenu`/`history`/`script` (honoring `--index` and `--accept-nth`), executable command line for `drun`/`run`/`combi` command entries (shell-quoted for `sh -c` templates; the configured terminal wrapper is not included), bare path(s) for `images`/`filebrowser`/wallpaper entries, host for `ssh`, raw title for `window`. Multi-select joins marked entries with newlines in current row order.
- On compositors without either data-control protocol the toast reports `clipboard not supported by compositor`; the window stays open. No external `wl-copy`/`wl-clipboard` is required.

## Normalization

`-normalize-match` / `--normalize-match` folds Unicode variants and diacritics on both the query and the entry text before fuzzy, prefix, and exact matching. Highlight positions still refer to the original entry text, so highlighting stays aligned.

- Arabic: alef with hamza/madda/wasla (above or below) and alef wasla fold to plain alef (`أ إ آ ٱ` → `ا`); alef maqsura folds to ya (`ى` → `ي`); ta marbuta folds to ha (`ة` → `ه`); tatweel, tashkeel/harakat, superscript alef, Quranic marks, and generic combining marks (U+0300–U+036F) are ignored, so `محمد` matches `مُحَمَّد`.
- Latin: precomposed Latin-1 Supplement and Latin Extended-A letters fold to their base ASCII letter with case preserved (`àáâãäå` → `a`, `é` → `e`, `ü` → `u`, `ñ` → `n`, `ç` → `c`, and uppercase forms); `ß` → `ss`, `æ` → `ae`, `œ` → `oe` (and uppercase ligatures), so `cafe` matches `café` and `uber` matches `über`.
- Zero-width and bidi format characters (U+200B–U+200F, U+202A–U+202E, U+2060–U+2069) are ignored.
- Case handling is unchanged: `-i`/`--ignore-case` forces case-insensitive matching, and smart-case still keys off uppercase characters in the raw query. Normalization is independent of case: with case sensitivity on, `CAFÉ` folds to `CAFE` and does not match `cafe`.
- Regex mode is **not** normalized: the raw query is compiled and matched against the raw entry text.
- The flag only affects matching; output and selection behavior are unchanged. The default is off.

## Combi prefixes and caps

In `combi` mode only, a query may start with a scope prefix that restricts results to one source mode. The query may have optional leading spaces, the prefix token (case-insensitive), and optional spaces before the remainder. The token must be followed by whitespace or the end of the query.

| Prefix token | Mode |
| --- | --- |
| `dr`, `drun` | `drun` |
| `run` | `run` |
| `img`, `images`, `wallpaper` | `images` |
| `win`, `window` | `window` |
| `ssh` | `ssh` |
| `files`, `fb`, `filebrowser` | `filebrowser` |

- Matching applies to the remainder, with leading spaces after the prefix trimmed; the prefix itself is not matched against entry text.
- An unknown word, or a token not followed by whitespace (for example `dr>foo`), is treated as literal query text. `dr >foo` is a scope prefix with query `>foo`.
- A backslash immediately before `>` escapes it: `dr\>foo` is literal (no prefix), and after a prefix `\>` in the remainder becomes a literal `>` (so `dr \>foo` scopes to `drun` and searches for `>foo`). Other backslashes are literal.
- While a prefix is active, the header shows a read-only scope chip such as `[drun]` after the prompt. Removing the prefix, clearing the input, or switching to another mode clears the chip. Combi entries keep their own origin badges when `badges = true`.
- `[combi] caps` limits how many entries each source mode loads before merging and sorting: a non-negative integer keyed by mode name or alias, `0` (or an absent key) = unlimited. Truncation happens on each source's loaded order, before sorting, so a capped mode can drop an entry that would otherwise sort to the top. See [Configuration](configuration.md#combi).
- `window` is accepted in `combi.modes`, but window toplevels are only collected in the standalone `window` mode today, so a combi `win >` scope matches zero rows.

## dmenu protocol

Input is newline-delimited; rows are streamed as they arrive (an unterminated last line is a row; `\r\n` is accepted). The first screen appears before EOF.

### Row metadata

Append NUL-separated `key\x1fvalue` records after the display text:

```text
Launch Firefox\0icon\x1ffirefox\0info\x1fsecret\0meta\x1fweb browser\0nonselectable\x1ftrue
```

| Record | Meaning |
| --- | --- |
| `\0icon\x1f<name>` | Icon-theme icon name resolved at runtime (fallback generic icon). |
| `\0info\x1f<text>` | Opaque value returned with the row for protocol consumers; not printed by dmenu. |
| `\0meta\x1f<text>` | Extra searchable keywords; multiple records are joined with spaces. |
| `\0nonselectable\x1ftrue` | Row is shown but skipped by navigation and acceptance. |

`nonselectable` with any value other than `true` leaves the row selectable. Unknown keys are ignored. `icon`, `info`, `meta`, and `nonselectable` are the same row fields used by script mode.

### Control headers

A line whose first byte is NUL is a header, not a row (headers never create empty rows and do not advance source indexes). Supported keys in dmenu mode:

| Header | Effect |
| --- | --- |
| `\0prompt\x1fText` | Set or replace the prompt label. |
| `\0no-custom\x1ftrue` | Same as `--only-match`: disable custom input. |

Unknown headers are ignored. Headers may arrive at any point in the stream and update the live window:

```sh
printf '\000prompt\037Choose a project\n\000no-custom\037true\nalpha\nbeta\ngamma\n' | foto --dmenu
```

### Output and exit codes

| Case | Output | Exit |
| --- | --- | --- |
| Accept a row | Display text, its source index (`--index`/`--format i`), or the Nth field (`--accept-nth`), one per line. | 0 |
| Multi-select | Marked rows in current row order, one per line; with no marks, the selected row. | 0 |
| Custom input (non-empty query with no selectable row selected, Enter, custom input allowed) | Typed text; `--index` falls back to the text; `--accept-nth` still applies. | 0 |
| `Escape` / cancel | Nothing. | 1 |
| `custom-N` action key | Current selection, if any (respecting the output flags). | `10 + N` (custom-1 → 10, ... custom-19 → 28) |
| Unreadable stdin / write error | Error on stderr. | 1 |

Source indexes are 0-based and count only rows, not headers. `--only-match` / `-no-custom` or a `no-custom` header disables custom-input acceptance. In script mode, Enter opens the custom-input callback only when the query matches no row at all; a matching `nonselectable` row still counts as a match, so it does not open the callback.

### Image pipelines

`--image-preview` (with or without `--dmenu`), `foto images -`, and `foto wallpaper -` read image paths from stdin (64 MiB list cap) and open the browser; `Enter` applies the wallpaper. `foto images PATH...` and `foto wallpaper PATH1 PATH2...` open the browser on those paths; directories are scanned per `[images]` recursion settings. A single file with `foto wallpaper FILE` applies immediately (no window).

## Script protocol (`modi`)

`[script] command` runs once per callback and must exit; `foto` waits for it and parses stdout. It is not a long-running Rofi modi process. Only one invocation runs at a time: selection changes are suppressed during an invocation and re-checked after the result; an `Enter` for custom input while a callback is in flight is dropped.

### Environment

| Variable | Alias | Value |
| --- | --- | --- |
| `ROFI_RETV` | `FOTO_RETV` | `0` initial, `1` selection changed, `2` custom input |
| `ROFI_INFO` | `FOTO_INFO` | Selected row's `info` on callback 1 (unset if none) |
| `ROFI_INPUT` | `FOTO_INPUT` | Typed query on callback 2 |
| `ROFI_DATA` | `FOTO_DATA` | Stored opaque `data` from an earlier response |

Before each invocation the optional variables (`ROFI_INFO`/`FOTO_INFO`, `ROFI_INPUT`/`FOTO_INPUT`, `ROFI_DATA`/`FOTO_DATA`) are removed from the environment. `ROFI_RETV`/`FOTO_RETV` are always cleared and then set to the current callback value, so inherited or stale values from the caller never leak through. The script's stdin is `/dev/null`; stderr is captured and included in the error if the process exits non-zero.

### Callbacks

- **0 (initial):** run before the first frame. Rows replace the list. If the selected row has `info`, callback 1 follows immediately.
- **1 (selection):** run when the selected row's `info` value changes. If the response has rows, they replace the list and the prompt updates; with no rows, only the prompt can update and the current list stays. `keep-selection` restores the previous row by display text and `info`.
- **2 (custom input):** run when `Enter` is pressed with a non-empty query that matches no row, unless custom input is disabled (`--only-match`/`-no-custom` or a `no-custom` header). The query is `ROFI_INPUT`/`FOTO_INPUT`; for argv templates it is inserted immediately after the program and before configured arguments; for shell templates it is appended shell-quoted at the end.

### Custom-input response handling

- No rows and no `prompt` header: accept the typed text, print it per output rules, exit 0. A `data` header alone does not keep the window open.
- Rows present: replace the list, clear the query, keep the window open so a row can be confirmed.
- `prompt` header without rows: update the prompt and keep the window open with the query intact.

### Output headers and rows

Rows use the dmenu metadata format. A NUL-leading line is a header:

| Header | Meaning |
| --- | --- |
| `\0prompt\x1fText` | Prompt label. Omitted means keep the current prompt. |
| `\0data\x1f<opaque>` | Store state for later invocations. Never assigned to the query, never printed. Omitted preserves the stored value; an empty value clears it (later exported as an empty string). |
| `\0no-custom\x1ftrue` | Disable custom input (sticky for the session). |
| `\0keep-selection\x1ftrue` | Restore the previous selection after callbacks 1/2 when the row still exists. |
| `\0markup-rows\x1ftrue` | Accepted with a warning: plain text is drawn, Pango markup is not rendered. |

Unknown script headers warn on stderr (`foto: unsupported script header '...'`) and are ignored. Rows may use `icon`, `info`, `meta`, and `nonselectable` as in dmenu.

### Output and exit codes

Accepting a row (or custom input) prints with the same rules as dmenu: display text by default, `--index`/`--format i` for row index (custom input falls back to text), `--accept-nth` for a field, and `--multi-select` marks (marked rows are printed in current row order, one per line). `foto --show script` exits 0 on accept and on `Escape`; it prints only on accept. An initial script failure shows a `Script error: ...` notice row; later failures print to stderr and leave the list usable. A missing `[script] command` is a startup error.

See [Scripting and protocols](scripting.md#script-mode-modi) for a complete stateful example.

## Rofi `.rasi` themes and configs

Pass a theme with `--theme path.rasi` or set `[general] theme_rasi` (`--theme` wins). A Rofi `config.rasi` can be used directly. Requires the `rasi` feature; in a core build, setting a theme is an error.

Lookup order for `@theme "name"`:

1. `FOTO_ROFI_THEME_DIRS` (colon-separated extra directories, searched first)
2. `$XDG_CONFIG_HOME/rofi/themes` (default `~/.config/rofi/themes`)
3. `$XDG_DATA_HOME/rofi/themes` (default `~/.local/share/rofi/themes`)
4. `$XDG_DATA_DIRS/rofi/themes` (defaults `/usr/local/share/rofi/themes`, `/usr/share/rofi/themes`)
5. `/usr/share/rofi/themes`

`@import "path"` resolves relative to the importing file (or absolute / `~`). Imports are deduplicated by canonical path; nesting is limited to 8 levels. A missing imported theme/file warns and is skipped; a missing main theme file is fatal.

Supported mappings (full table and selector order in [Themes](themes.md#supported-mappings)):

- Colors: window background, text/foreground (element-text/element/window), selected-row background/text, window border color, prompt/highlight, `@define-color` variables.
- Style: font family/size, window padding, element padding + list spacing (derived row height), border width (numeric `border`), border radius, `lines`, `width`, `height`.
- Direction: `direction` and `text-align` on `window`/`*` map to the layout direction and text alignment keys (same values as the config).
- Selectors: `window`, `mainbox`, `inputbar`, `prompt`, `entry`, `listview`, `element`, `element-text`, `element selected`, `mode-switcher`, `textbox`, `icon-current-entry`, comma lists, and variants with `.`/trailing `normal`.

Precedence:

- A rule matching a more specific selector beats a later rule matching a broader selector (`window` beats a trailing `*`; `element selected` beats `*`).
- Equal specificity: the later rule wins.
- Within a rule, the later declaration wins.

The compiled cache lives at `$XDG_CACHE_HOME/foto/themes/<sha256>.bin` and is invalidated when the main file or any imported file changes (mtime/size fingerprint). A corrupt cache is ignored. Theme warnings are printed to stderr as `foto: theme: ...`.

Non-ASCII: comment parsing is UTF-8-safe; non-ASCII text in comments, font names, and `@import` paths is preserved. `//` and `/* */` markers inside quoted strings are not treated as comments.

Unsupported properties (for example `background-image`, `modi`, `show-icons`, `columns`, `orientation`, `children`) are ignored with one warning per property; unsupported `@`-rules warn once and are skipped. `margin` and `cursor` are accepted without effect. `.rasi` support is a style-mapping subset, not a complete Rofi layout engine; see [Themes](themes.md#limitations).

## Layout direction (RTL)

The `[layout]` keys `direction = "auto"|"ltr"|"rtl"` and `text_align = "auto"|"left"|"right"|"center"` (or the KDL equivalents) control the chrome layout direction and per-string alignment. `auto` resolves to RTL when the locale language is RTL. The chrome is mirrored for RTL: header prompt/input, tabs, list rows, grid columns, preview panes, scrollbars, and menus; image content is never mirrored. Text uses per-string first-strong bidi with the resolved alignment, and grid arrow navigation follows visual left/right.

There are no CLI flags for these settings. RTL shaping requires a build with the `rtl` feature (included in `full`). In a core build, startup fails with a clear error when the resolved direction is RTL, naming `layout.direction` and the `rtl` feature; set `direction = "ltr"` or rebuild with `--features rtl`. An explicit `text_align` is allowed with LTR chrome.

## Wallpaper backends

| Backend | Invocation | Notes |
| --- | --- | --- |
| `auto` | probes `/proc` and sockets in `$XDG_RUNTIME_DIR`/`/tmp` | order: `awww`/`swww-daemon` → `hyprpaper` → `wally` → `swaybg` → `wbg` → `mpvpaper`; errors if none |
| `awww` | `awww img PATH [options]` | falls back to `swww` when `awww` is absent; waits and reports failure |
| `swww` | `swww img PATH [options]` | falls back to `awww` when `swww` is absent |
| `swaybg` | `swaybg -i PATH -m MODE [-o OUTPUT] [-c COLOR]` | spawn-and-replace; `wait_ms` grace |
| `wally` | `wally [-o OUTPUT] -i PATH -m MODE [-b COLOR]` | swaybg-style setter; same lifecycle; `color` maps to `-b` |
| `hyprpaper` | `hyprctl hyprpaper ...` | `reload` or `compat`; automatic fallback to `hyprctl hyprpaper wallpaper ,PATH` when the legacy reload/preload request is rejected on hyprpaper ≥ 0.8 |
| `wbg` | `wbg [-o OUTPUT] <wbg_args...> PATH` | spawn-and-replace; `wbg_args` expanded; `mode`/`color` are not injected |
| `mpvpaper` | `mpvpaper <mpvpaper_args...> OUTPUT PATH` | spawn-and-replace; output is the focused/configured output or `all` |
| `custom` | `[wallpaper] command` | shell string or argv list; takes precedence over `backend` |

Slideshow (`images`/`wallpaper` browser, `s`, `[images] slideshow_interval`, clamped 500 ms–3600 s, default 5 s) applies each selected image through the same wallpaper backend/command path on a detached worker thread, advancing once per interval and wrapping at the end of the list; it is stopped by manual navigation/accept/cancel/mode switch/text edit/pointer selection. The default `s` binding dispatches only in inspect; outside inspect a plain `s` types in the query unless remapped to a modified chord (for example `ctrl+s`, which is taken by `sort-next`). A higher-resolution inspect zoom re-decodes from the same thumbnail cache in the background (200 ms debounce, at most one outstanding request, up to the 8192 bucket) and falls back to upscaling the current preview while it loads.

Placeholders for `command`, `[custom]`, and `wbg_args`/`mpvpaper_args`: `{path}`, `{raw_path}`, `{filename}`, `{dir}`, `{output}`, `{width}`, `{height}` (shell-quoted in shell templates, raw in argv; `{path}` raw in argv). Missing `{output}` or unreadable dimensions fail before running the command.

Failure behavior: missing binaries, empty/invalid options, failed `awww`/`swww`/`hyprctl` requests, and spawn errors surface a non-zero exit with the adapter's error (including stderr when available). The only automatic retry is the hyprpaper legacy-to-new request fallback.

Spawn-and-replace safety: after starting the new process detached (`setsid`) and waiting `wait_ms` (default 120 ms), `foto` SIGTERMs only older processes in the same Wayland session (`WAYLAND_DISPLAY`, `XDG_RUNTIME_DIR`) whose identity matches the backend program — kernel `comm`, `argv[0]` basename, or an `sh`/`bash` interpreter script (`argv[1]`) basename — and whose output matches (or that have no output flag; `mpvpaper` must mention the output or `all`). Arguments that merely mention a backend name (`man swaybg`, `ssh host wbg`) are ignored. The new PID and `foto` itself are excluded; old instances get up to 400 ms to exit.

## Image formats

| Format | Availability |
| --- | --- |
| PNG, JPEG, WebP, GIF, BMP, ICO, SVG | always (core) |
| SVGZ (gzip-compressed SVG) | always; gzip is inflated with a 64 MiB cap; raw gzip payloads are also sniffed as SVG after raster decode fails |
| AVIF | `codec-avif` / `full` (system `libdav1d`); ignored in core |
| JPEG XL | `codec-jxl` / `full`; ignored in core |

Animated GIF and WebP play in split preview and inspect. Animation decoding is bounded: dimension limit 16,384 px, allocation limit 512 MiB, at most 512 frames and 64 MiB decoded frames per animation; static WebP is decoded once and used as its own preview. GIF and still images use the same dimension/allocation limits. SVG text and embedded raster images require `svg-text`/`full`; vector SVG renders in core. Hidden entries are skipped in image walks; symlinked files/directories are followed and deduplicated, and symlink loops are skipped via canonical-directory tracking. In the file browser, unsupported files are still listed and can be opened with `xdg-open`.

## Windows and compositors

- Requires `zwlr_layer_shell_v1`: Sway, Hyprland, Niri, River 0.2.x (wlroots 0.16), Labwc, and similar.
- River ≥ 0.5 uses `river_layer_shell_v1` and is not supported by the current layer-shell backend.
- X11, GNOME/Mutter, and other non-layer-shell desktops are not supported.
- `window` mode lists toplevels via `zwlr_foreign_toplevel_manager_v1` and activates, closes, and minimizes through it. Compositors exposing only `ext_foreign_toplevel_list_v1` can list windows, but activation exits with an explanatory error and close/minimize print the same error and keep the launcher open. Neither protocol exposes an urgent flag; `foto` marks active (`●`), minimized (`[min]`), and fullscreen (`[full]`) states. Rows are ordered with the active window first, then by in-process MRU recency; each row carries a desktop-entry icon (matched by app_id/StartupWMClass, falling back to `application-x-executable`) and an `[app_id]` badge (app_id truncated to 24 characters with `…`). Double-click activates like `Enter`. `Delete`/`Ctrl+W` close and `Ctrl+M` minimizes the selected row (all marked rows in multi-select); close refuses entries whose title names a session/logout/reboot action (`foto: refusing to close session/logout entry`).
- Multi-output: output names come from `zxdg_output_manager_v1`; fractional scaling uses `wp_fractional_scale_v1` + `wp_viewporter` when available, otherwise integer buffer scale.
- Pointer: the pointer uses the same `FrameLayout`/hit-test geometry as rendering (`src/hit.rs`, `src/pointer.rs`). Left-click selects the row or the clicked grid cell (including captions and scrolled rows; gaps, the header, the input, the inspect HUD, and clipped rows select nothing). A second click on the same selectable row within `[mouse] double_click_ms` (default 400 ms) accepts it, like `Enter` (double-click activates a window in `window` mode through the same accept path). With `--multi-select`, `Ctrl+click` toggles a row's mark (and selects it) and `Shift+click` marks the range from the anchor row; without `--multi-select` those modifier clicks only select the row. Hover highlights a selectable row without changing selection unless `[mouse] hover_select = true`. The vertical wheel scrolls the viewport: `[mouse] wheel_rows` list rows per notch (default 3) or `wheel_grid_rows` grid rows per notch (default 1); grid rows are `grid_columns` entries. Scrolling clamps at the ends and moves the selection to the nearest visible selectable row only when the selected row leaves the viewport. See [Configuration](configuration.md#mouse) for the `[mouse]` keys. The scrollbar is draggable (thumb drag; clicking the track centers the thumb on the pointer and drags it), and clicking a visible mode tab switches to that mode when mode switching is enabled. Clicking the preview pane or its metadata strip enters inspect in browser modes (when the selected entry is an image); it never selects a row. Right-click dispatches the `context-menu` action: in inspect it opens an in-surface context menu anchored at the pointer (Copy path, Open, Apply wallpaper, Add/Remove from favorites, Custom slots, Close; the menu is clamped to the inspect canvas and is drawn in-surface rather than as a compositor popup), and it is a no-op elsewhere. In inspect, the wheel over the image zooms 1x-8x around the pointer, dragging pans a zoomed image, double-clicking resets the zoom, the HUD shows a zoom percentage when zoomed, and clicking the HUD toggles it. Cursor shapes use `wp_cursor_shape_manager_v1` when the compositor advertises it (text over the input, pointer over tabs/rows/preview/HUD, grab over the inspect canvas, grabbing while dragging the scrollbar, default elsewhere); without it no cursor is set.
- Key map: xkbcommon; `Tab`/`Shift+Tab` switching, key repeat from the compositor's rate/delay.

## Tested compatibility

What is covered in CI:

- Unit tests for CLI parsing (including `foto favorites list|add|remove`), config/KDL (including `slideshow_interval` parsing/clamping), Rofi theme imports/cache/selectors/non-ASCII, dmenu headers/metadata, script callbacks/data/custom-input placement, drun/run cache invalidation, keybindings, app navigation/grid math/favorites overlay/slideshow/inspect, HUD mtime formatting, zoom/pan LOD bucket selection and debounce/cache reuse, wallpaper args/detection/process matching/slideshow worker thread, favorites CLI, media decoding (SVGZ, animation limits/cancellation, static WebP), cache LRU/TTL, scheduler generations, symlink loops, fit-path pixel identity, and Wayland helpers (window MRU ordering, toplevel entry building and icons, request errors, session-entry close refusal, mark helpers, and badge/mark rendering).
- `scripts/test-install.sh` runs offline and verifies installer syntax, removed options, dry-run plans without clone/fetch, `--package` validation, and `--no-deps` handling.

What the live compatibility suite covers (`scripts/compat-smoke.py`, run manually in a Wayland session with `wp_virtual_keyboard` support and mock wallpaper tools):

- Rofi/Fuzzel dmenu flags and `--format i`/`--index`; multi-select with `Shift+Enter` and `Ctrl+Space` (Enter prints marked rows one per line in row order); `--filter`, `--counter`, `--selected-row`, `--select` (including the missing-text warning), `--mesg`, and `--placeholder`.
- `combi` scope prefixes (`dr alpha`, `run awww`) and `[combi] caps` truncation with action preservation.
- Custom placeholders; direct `foto wallpaper FILE`; `--dmenu --image-preview`, `images -`, `images PATH...`, `wallpaper PATH...`, `wallpaper` with no path, `default_mode = "wallpaper"`, and `--show wallpaper`.
- `run` launch and `Shift+Enter` terminal launch; `ssh` terminal launch; `combi` action preservation; `Tab`/`Shift+Tab` state; script selection callback and custom input (`ROFI_RETV=2`); `.rasi` first compile and cache hit.
- Every wallpaper adapter (awww, swww, hyprpaper reload and compat preload/wallpaper/unload, swaybg, wally, wbg, mpvpaper), auto-detection priority (awww-daemon, swww socket, swaybg over wbg, wally over swaybg), actionable no-daemon error, adapter failure surfacing, and filebrowser `xdg-open`. It also covers multi-mark custom actions in `images` (`{paths}` in row order and argv `{paths_nul}`) and window closing via `Delete` on a wlr compositor (skipped when no wlr protocol or `foot` is available).

The suite prints its own pass/fail count; it is not pinned in this document. It is not part of CI because it needs a live compositor. Run it when changing Wayland, input, media, theme, or wallpaper code; use `FOTO_SMOKE_FEATURES=full` to cover optional features.

## Known limitations

- `.rasi` is a style subset; Pango markup, widget layout, images, icon rows, and `modi` config semantics are not implemented.
- `window` activation, close, and minimize require the wlr foreign-toplevel manager; the ext protocol is list-only (close/minimize print an explanatory error and keep the launcher open, and the list carries no active/minimized/fullscreen state).
- `combi.modes` accepts `window`, but window toplevels are only collected in the standalone `window` mode; a combi query or `win >` scope therefore matches no window entries yet.
- Script mode is callback-per-invocation, not a long-running modi process; selection updates are coalesced while a callback runs and custom input during a callback is dropped.
- Custom actions run only in `images`/`filebrowser` (detached, browser stays open) and `dmenu` (exit code + optional selection); they are no-ops in other modes.
- Direct `foto wallpaper FILE` has no focused output; set `[wallpaper] output` for `{output}`/`-o`.
- Prebuilt releases are x86_64 only; other architectures use the source/package paths.
- Nix expressions are provided as a convenience and are not built in CI.
- Pango markup, Rofi urgent rows, and Rofi icon-row settings are not rendered; row `icon` metadata is resolved from the icon theme.
