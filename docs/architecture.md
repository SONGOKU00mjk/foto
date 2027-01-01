# Architecture

`foto` is a single-shot Wayland client written in Rust. Each launch creates one layer-shell surface, handles input and rendering until the user accepts, cancels, navigates, or switches mode, and then exits. There is no daemon and no resident process; the only persistent state is a handful of small cache, state, and config files.

This document explains how the pieces fit together and why they are arranged this way. For exact options, see [Configuration](configuration.md) and the [compatibility reference](COMPATIBILITY.md); for build and test commands, see [Development](development.md).

## Goals and constraints

- **One binary, no runtime service.** Everything — Wayland client, UI renderer, image decoding, thumbnail cache, wallpaper adapters, Rofi theme parser, and script protocol — ships in one executable. Selecting something or pressing `Escape` ends the process; idle background memory is zero.
- **Fast first frame and small footprint.** The core build must stay under the 6 MB CI guard and the full-feature build under the 10 MB guard. A single embedded font subset, a compact CPU renderer, and lazily loaded optional features keep startup and resident memory low.
- **Rofi/Fuzzel-compatible where it matters.** Picker flags, dmenu stdin metadata and headers, multi-select, script callbacks, and a useful subset of `.rasi` themes are supported without pretending to be Rofi's full layout engine. Clipboard copy uses the compositor's data-control protocol when one is available.
- **A real image browser.** Thumbnails, split preview, fullscreen inspect with zoom/pan and a context menu, animation playback, sorting, favorites, slideshow, and wallpaper application are first-class, not bolted onto a text launcher.
- **Pointer and keyboard parity.** One shared layout and hit-test module (`src/hit.rs`) drives both rendering and `src/pointer.rs`, so clicks, hover, double-clicks, wheel scrolling, scrollbar drags, and inspect gestures match exactly what is on screen. Keyboard control remains complete.
- **Arabic and right-to-left support.** The optional `rtl` feature adds bidi text, Arabic shaping through rustybuzz, and system font fallback; the chrome layout can mirror for RTL locales while images are never mirrored. The core build stays free of the shaping dependencies.
- **Safe by default with external state.** The only processes `foto` terminates are older wallpaper processes that match program, session, and output rules. Daemon-style wallpaper adapters and script invocations are run and waited on; spawn-and-replace setters and custom actions are launched detached. Cache, history, and favorites persistence is atomic and corrupt-tolerant; cache and connector failures degrade gracefully.

The current code targets wlroots-style compositors exposing `zwlr_layer_shell_v1`. It is not an X11 or GNOME Shell client, and the `.rasi` support is deliberately a style mapping (see [Themes](themes.md#limitations)).

## Source map

`Cargo.toml` defines one binary (`src/main.rs`) and a library (`src/lib.rs`) so unit tests and the benchmark/virtual-input examples can use the same modules.

| Module | Responsibility |
| --- | --- |
| `src/main.rs` | CLI dispatch, config/theme load, mode resolution, direct wallpaper apply, per-session mode loop and caching, dmenu stdin wiring, selection output and launch/wallpaper side effects, media setup. |
| `src/cli.rs` | Flag/subcommand parsing for Rofi single-dash and Fuzzel double-dash forms, mode detection, `HELP`, direct-wallpaper-path rule. |
| `src/config.rs` | TOML schema, resolved `Config` (layout, colors, matching, images, mouse, wallpaper, combi, script, custom, keymap, mode order, history), validation, per-mode layout resolution, Rofi theme application. |
| `src/kdl.rs` | KDL subset parser producing the same `ConfigFile` (`config-kdl` feature). |
| `src/rasi.rs` | `.rasi` comment stripping, `@import`/`@theme` resolution, selector mapping, compiled cache (`rasi` feature). |
| `src/entry.rs` | `ModeId`, `Entry`, `Action` (launch, open directory, wallpaper, window, dmenu), `MediaInfo`, `SortMode`, `CommandSpec`. |
| `src/app.rs` | Mode-agnostic list state: filtering, sorting, navigation, grid/list movement, inspect/HUD, marks, acceptance, favorites (config base + overlay, effective list), slideshow state machine, HUD mtime cache, custom slots, script command. |
| `src/matcher.rs` | Fuzzy, prefix, exact, and regex matching with highlight positions and smart-case. |
| `src/keybind.rs` | Chord parsing, action names, default bindings, XKB keysym-to-key mapping. |
| `src/hit.rs` | Shared frame geometry and hit-testing (`FrameLayout`, `Hit`, `hit_test`, grid and inspect geometry) consumed by rendering and pointer input. |
| `src/pointer.rs` | Pure pointer state machine: click selection, double-click accept, hover, wheel viewport scroll, scrollbar drag, tab clicks, ctrl/shift-click marks, right-click/context-menu dispatch, cursor shapes. |
| `src/desktop.rs`, `src/drun.rs` | `.desktop` parsing/localization and the cached application index with frecency bias. |
| `src/run.rs` | Cached `$PATH` executable index. |
| `src/ssh.rs` | Host extraction from `~/.ssh/config` and `known_hosts`. |
| `src/frecency.rs` | Launch counts/recency persisted to the state directory and turned into ranking bias. |
| `src/exec.rs` | Detached process launch with `setsid`; terminal wrapping for terminal entries. |
| `src/wallpaper.rs` | Backend adapters, auto-detection, placeholder expansion (including multi-mark `{paths}`/`{paths_nul}`), spawn-and-replace process matching, slideshow worker thread (`spawn_apply`). |
| `src/clipboard.rs` | Clipboard payload resolution and detached `--clipboard-owner` helper (data-control protocols). |
| `src/history.rs` | Persistent input history and opt-in recents pinning (`$XDG_STATE_HOME/foto/history.bin`, magic `FOTOHIS1`). |
| `src/favorites.rs` | Favorites overlay (`$XDG_STATE_HOME/foto/favorites`, magic `FOTOFAV1`): atomic private save, corrupt-tolerant load, config+overlay merge, CLI path normalization. |
| `src/script.rs`, `src/dmenu.rs` | `modi` callback execution/parsing and streaming dmenu stdin parsing with headers/metadata. |
| `src/media/decode.rs` | Raster, SVG/SVGZ, animated GIF/WebP, AVIF, and JPEG XL decoding with dimension/allocation limits. |
| `src/media/cache.rs` | Persistent thumbnail cache with TTL and LRU pruning. |
| `src/media/scheduler.rs` | Worker pool, visible/lookahead/preview priorities, generation cancellation, deduplication. |
| `src/media/session.rs` | Viewport-driven media state: grid thumbs, preview, icons, animation playback, failed/in-flight tracking, inspect zoom LOD (debounced higher-bucket re-decode). |
| `src/media/sources.rs` | Image folder walking (symlink-loop safe), filebrowser listings, stdin image lists, entry construction. |
| `src/media/icons.rs` | Icon-theme lookup and fallback (folders, MIME, executables). |
| `src/ui.rs`, `src/ui_media.rs` | Layout geometry, CPU renderer (tiny-skia + fontdue), text, list/grid/inspect/preview drawing. |
| `src/text.rs` | Font loading with fallback, glyph atlas, and optional RTL/bidi shaping (`rtl` feature). |
| `src/shm.rs` | Shared-memory buffer creation and mmap access. |
| `src/wayland.rs` | Wayland globals, layer surface, event loop, input dispatch, rendering/commit/damage, script callbacks, dmenu streaming, window mode, focused output. |
| `src/xdg.rs`, `src/util.rs`, `src/binio.rs` | XDG paths, small utilities, binary cache encoding. |

Optional Cargo features: `rasi` (Rofi themes), `config-kdl` (KDL config), `svg-text` (SVG text and embedded raster images via resvg features), `codec-avif` (system `libdav1d`), `codec-jxl` (pure-Rust JPEG XL), `rtl` (Arabic/RTL shaping and bidi via rustybuzz + unicode-bidi), and `full` (all of them). The core build always includes PNG, JPEG, WebP, GIF, BMP, ICO, and vector SVG.

## Process and mode loop

`main` does the following:

1. Parse the CLI; handle `--help` and `--version` without loading configuration.
2. Load `Config` (`--config` or discovery) and, if `--theme` or `theme_rasi` is set, load and apply the Rofi theme. A `--theme`/theme in a build without `rasi` is a startup error.
3. If `foto wallpaper PATH` refers to a single non-directory file, resolve the wallpaper action and exit. Config, theme, and `[wallpaper]` settings apply; no window is opened.
4. Resolve the mode: `--dmenu`/`image-preview`/subcommand/`--show` wins over `default_mode`, with `wallpaper` an alias for `images`. `dmenu` has its own short path (`run_dmenu`); everything else uses `run_session`.
5. In `run_session`, build the mode's `App` and layout, then call `wayland::run_window` with the layout, colors, image settings, and media scheduler. `run_window` returns a `WindowOutcome` plus the updated `App`:
   - **Accept** — launch, apply a wallpaper, activate a window, or print dmenu output. Frecency is recorded for launches with a frecency key.
   - **Cancelled** — exit 0 for session modes, 1 for dmenu.
   - **Navigate** — replace the entry set and re-open a window. In `filebrowser` this lists the new directory; a directory from a combi filebrowser entry switches to `filebrowser`; other cases load images from the path and switch to `images`. The query is cleared for the new view.
   - **SwitchMode** — `Tab`/`Shift+Tab`. The current `ModeInstance` is cached by `ModeId`; the next mode is built or restored, then a new window starts. Caching keeps query, selection, and loaded entries per mode across switches.

Each mode switch or navigation destroys the Wayland surface and starts a new `run_window`. That is intentional: it keeps one window/state machine and gives a fresh first frame for the new view. Mode instances are kept in a `HashMap<ModeId, ModeInstance>`; a mode opened for the first time is built on demand (drun/run/ssh scans, image walk, combi aggregation). Combi loads its configured sub-modes sequentially, skipping ones that fail, and preserves each entry's original `Action` and `origin`.

Layout resolution happens in `build_mode_instance` via `Config::layout_for`: global layout + theme, browser defaults (`images` → `grid-split`, `filebrowser` → `list-split`, 80% width, 70% height, 6 lines where not explicit), then `[modes.<name>]`, then CLI layout flags. The layout is immutable for the lifetime of a window.

## The Wayland window and event loop

`wayland::run_window` connects to the compositor, binds globals, creates one layer surface, and runs a `calloop` event loop with three sources: the Wayland event queue, an optional stdin channel (`DmenuBatch` for dmenu), and an optional thumbnail-result channel.

**Surface and sizing.** `foto` requests the `overlay` layer with exclusive keyboard interactivity and exclusive zone 0. It anchors at most one edge per axis (center axes are left to the compositor), applies margins only to anchored edges, and asks for a logical size derived from `[layout]` and the sizing output's logical dimensions (with a 1920×1080 fallback). The compositor's `configure` (including a size it chooses) becomes `configured_size`; rendering uses `geometry_for_size` on that actual size. `wp_viewporter` + `wp_fractional_scale_v1` are used when available, otherwise integer `wl_surface.set_buffer_scale`; output scale comes from `wl_output`/first preferred fractional scale. If the output target from `[layout] output` is missing, startup fails with the list of available outputs.

**Rendering.** The renderer is a CPU pixmap (tiny-skia) with a glyph atlas (fontdue). `render_if_ready` recomputes geometry, creates a new `Renderer` when size/rows/scale change, tells the app the visible capacity and grid columns, calls `MediaSession::prepare` for the current viewport, renders the current state, diffs against the last committed frame to compute dirty rectangles, and writes the pixmap into a shared-memory `wl_buffer`. Up to three buffers per size are kept; a busy buffer is retired and a `wl_buffer.release` marks it reusable. If all buffers are in flight, the window stays dirty and retries on release. A `wl_callback.frame` is armed after commit; its `Done` event polls animation state and schedules the next frame. The benchmark hook `FOTO_READY_FD` receives one byte after the first committed frame.

**Input.** Keyboard input is translated through xkbcommon: key presses are mapped to a printable `Key` plus modifiers, then to a configured `Action` through the `KeyMap`. `apply_input` runs mode-specific handling before generic actions:

- `Escape` in inspect leaves inspect; otherwise cancels.
- `Tab`/`Shift+Tab` return `SwitchMode` when cycling is enabled.
- `custom-N` in dmenu finishes with exit code `10 + N`; in browser modes it runs the slot detached and keeps the window open.
- `accept`/`accept-terminal` in script mode go through the script custom-input logic.
- Inspect-only actions (`inspect-up`, `inspect-down`, `inspect-hud`, `inspect-zoom-in`, `inspect-zoom-out`, `inspect-zoom-reset`, `inspect-pan-left`, `inspect-pan-right`, `inspect-pan-up`, `inspect-pan-down`) fall through to text input when inspect is not active. In inspect, typing is consumed and only bound actions work. Inspect zoom is clamped to 1x-8x in 1.25x steps; pan moves by 5% of the canvas; while the context menu is open only menu navigation (`up`/`down`), `accept`, `cancel`, and `context-menu` act and every other bound action is consumed.
- `Backspace` with an empty query in `filebrowser` navigates to the parent. `Left` with an empty query does the same, but through the remappable `left` action in `App`.
- Plain text inserts into the query (control characters are dropped).
- **Pointer.** The frame's `hit::FrameLayout` (built by the renderer from the same geometry it draws) is also the hit-test source: `hit::hit_test` maps the pointer position to a region, and `src/pointer.rs` turns pointer events into actions (`Select`, `Accept`, `ToggleMark`, `MarkRange`, `ContextMenu`, `SwitchMode`, `ScrollRows`, `ScrollTo`, `Hover`, `EnterInspect`) that `wayland.rs` applies to `App`. Left-click selects the row or grid cell under the cursor; a second click on the same selectable row within `mouse.double_click_ms` (default 400 ms) accepts it through the same path as `Enter`. In multi-select mode `Ctrl+click` toggles the row's mark and `Shift+click` marks the range from the anchor row; without `--multi-select` both modifier clicks only select. Gaps, the header, the input, the inspect HUD, and clipped rows select nothing. Hover highlights a selectable row at reduced opacity without changing selection; with `mouse.hover_select = true`, motion over a row selects it (outside inspect). In list and grid views the wheel accumulates partial scroll values into whole notches and scrolls the viewport by `mouse.wheel_rows` list rows (default 3) or `mouse.wheel_grid_rows` grid rows (default 1); scrolling clamps at the ends and moves the selection to the nearest visible selectable row only if it would leave the viewport. Pressing the scrollbar thumb drags it; pressing the track centers the thumb on the pointer and drags it. Clicking a visible mode tab switches to that mode when mode switching is enabled. Clicking the preview pane or its metadata strip enters inspect in browser modes when the selected entry is an image. Right-click dispatches the `context-menu` action: it opens the inspect context menu in inspect (anchored at the pointer, or centred when opened from the keyboard, clamped to the canvas) and is a no-op elsewhere. In inspect, the wheel zooms around the pointer over the image canvas (1x-8x), dragging pans a zoomed image, double-clicking the canvas resets to fit, and clicking the HUD toggles it. The in-surface menu offers Copy path, Open, Apply wallpaper, Add/Remove from favorites, Custom 1-19, and Close; Up/Down wrap, Enter activates, Esc or a click outside dismisses, and only Close leaves inspect. `[mouse]` settings live in `src/config.rs` and are parsed from KDL in `src/kdl.rs`.
- **Cursor shapes.** When the compositor advertises `wp_cursor_shape_manager_v1`, pointer enter and hit changes request a shape through `wp_cursor_shape_device_v1::set_shape`: text over the input, pointer over tabs, rows, preview, preview metadata, HUD, and scrollbar, grab over the inspect canvas, grabbing while dragging the scrollbar, default elsewhere. Without the protocol (or before a pointer enter serial exists), no cursor is set.

Key repeat is implemented by the runtime: a handled key schedules a repeat from the compositor's rate/delay, and repeats reuse the same input until release.

**Timers.** `next_timeout` is the minimum of: next key-repeat instant, 5 ms while icons are pending, the next animation frame deadline, 5 ms while an animation is still loading, and 5 ms while a script callback is in flight. On each wakeup `tick` repeats keys, polls script output and selection callbacks, polls icons and animation frames, renders when dirty, flushes the connection, and honors the ready-FD. The loop runs while `running` is true.

**Outputs and window mode.** Outputs are tracked by name, logical size, mode size, and scale; `zxdg_output_manager_v1` provides names/logical geometry where available. The focused output for wallpapers is the output the pointer entered, else the configured layout target. In `window` mode, `foto` additionally binds `zwlr_foreign_toplevel_manager_v1` (list, activation, close, minimize) and `ext_foreign_toplevel_list_v1` (list-only fallback), rebuilds entries on title/app-id/state changes, and orders windows by MRU (the active window first, then most recently used). Entries show desktop-entry icons resolved by `app_id`/`StartupWMClass` and an `[app_id]` badge truncated to 24 characters; rows carry state markers (`●` active, `[min]`, `[full]`). Double-click activates a window; `Delete`/`Ctrl+W` close it and `Ctrl+M` minimizes it; close/minimize are sent through wlr only, so with only the ext protocol they print an explanatory error and keep the launcher open (activation exits with the error). Session/logout/reboot entries are refused by close. Marks and selection survive rebuilds by window key.

## Media pipeline

The image engine is split so that decoding never blocks the UI thread and cache bookkeeping is independent of the window.

### Sources and entries

`media::sources` turns paths into `Entry` values with `MediaInfo` (path, kind, size, mtime, format, random rank). `load_images` walks directories recursively up to `max_depth`, skips hidden entries, follows symlinks that resolve to readable files/directories, deduplicates files by canonical path, and tracks canonical directories so symlink loops are skipped. Large image sets (64+ files) build entries on a scoped thread pool and then sort by name; the `App` applies the chosen sort order. `list_directory` orders directories, then images, then other files, and assigns image entries the `xdg-open` launch action and directory entries the navigation action. `images` entries get the `Wallpaper` action; stdin image lists (`images -`, `--image-preview`) go through `load_images_from_lines` non-recursively.

### Cache

`media::cache::ThumbCache` stores raw premultiplied RGBA blocks under `$XDG_CACHE_HOME/foto/thumbs`, keyed by a hash of canonical path, source metadata (mtime/size), and bucket size. Cache headers record dimensions and source dimensions so the UI can show natural sizes; entries are validated on load and corrupt files are removed. Loading a thumbnail refreshes its mtime, so pruning is LRU: expired entries (older than `cache_ttl_days`) are removed first, then the oldest mtimes are evicted until the total is under `cache_size_mb`. Pruning runs every 64 stores (best effort) and never fails browsing.

### Decoding and limits

`decode_file_fit` reads a file and fits it into a bucket (`bucket` for grid, `preview_bucket` for preview/inspect), downscaling raster images with Lanczos via `fast_image_resize`. It supports raster formats through the `image` crate, SVG through `resvg` rendered directly at the target size, raw gzip-compressed SVG (`.svgz` or a gzip payload sniffed after raster decode fails, inflated with a 64 MiB cap), AVIF behind `codec-avif`, and JPEG XL behind `codec-jxl`. Raster decoding uses image limits: max dimension 16,384 px and max allocation 512 MiB; SVG output is checked against the same allocation limit. Animated GIF/WebP go through `decode_animation`: GIF uses the same limits, WebP dimensions are checked before frame allocation, frames are capped at 512 and 64 MiB total, and a static WebP is decoded once and returned as a single frame so it can serve as its own preview. Decoding polls a cancellation flag between frames.

### Scheduling

`media::scheduler::ThumbScheduler` owns a small worker pool (1–4 threads, from available parallelism), a priority heap, and two maps: `queued` (the latest queued job per `ThumbId`) and `running` (ids being decoded). Priorities are `Visible` (0), `Preview` (1, never dropped as stale), and `Lookahead` (2). Requests bump a monotonically increasing sequence; a newer request for the same id replaces the queued entry, so a worker popping the older heap entry sees a stale sequence and skips it without decoding. Running jobs are never cancelled and still deliver results; a request for a running id is deduplicated. `advance_generation` invalidates queued visible/lookahead work from older viewport generations; preview jobs survive. This resolves the old failure mode where a fast scroll left a stale queued id blocking a new request for the same thumbnail.

### Session state

`MediaSession` is owned by the window runtime. On each prepare it computes scaled buckets (power-of-two rounding) and clears in-memory thumbnails if buckets changed. It hashes mode, preset, inspect state, buckets, selected path, and the visible rows into a signature; when it changes it advances the scheduler generation and clears in-flight ids. It retains only thumbnails/dimensions/failures for visible, lookahead, and selected entries. Visible grid cells get `Visible` requests (synchronous cache load attempted first); lookahead cells get asynchronous `Lookahead` requests; the selected item gets a `Preview` request unless it is an animated GIF/WebP that the animation worker handles (or a known-static/failed animation). Results from old selections still populate grid thumbnails but only update the preview if they match the current selection; failures are remembered and not retried every frame.

Icons for rows are resolved by a dedicated icon worker: it maps an icon name through the icon theme (with fallbacks for executables, generic files, and folders), decodes the icon through the same cache/bucket path, and delivers pixmaps back to the session.

### Animation

Animated preview is driven by a single persistent animation worker, not a thread per preview. Starting an animation stops and cancels the previous one (cancel flag checked before and between frames), then queues a job. The worker decodes one job at a time with the cancellable decoder, converts frames to premultiplied pixmaps, and sends them on a per-job channel. The session ignores results for a path that is no longer loading. Animation frames advance on the frame callback/tick until the next deadline; the runtime polls every 5 ms while a decode is pending so playback starts as soon as frames arrive, without extra input. Static or failed animations are recorded and fall back to the normal preview thumbnail; switching from an animation to a still image stops the animation before the early return, so old frames do not keep playing.

## Modes, matching, and state

All pickers share `Entry` and `App`. An entry has display text, extra searchable text (keywords, metadata), optional info for scripts, optional icon, selectable flag, source index, action, frecency bias/key, origin mode, and optional media info. Actions are `Launch(CommandSpec)`, `OpenDirectory(path)`, `Wallpaper(path)`, `Window(key)`, `Dmenu`, or `None`.

`App::recompute` builds rows from the query using `QueryMatcher`: fuzzy subsequence with boundary/consecutive bonuses, prefix, exact, or regex; smart case; `meta`/extra text is matched at a slight penalty without highlighting. Rows sort by frecency bias when the query is empty (drun), by score when filtering, or by the selected sort order in media browsers (name, newest, oldest, largest, smallest, random with a stable session rank). `append_entries` merges streamed dmenu rows while preserving the query and selection. The selection always lands on a selectable row; nonselectable rows are skipped by movement and acceptance. Multi-select maintains a set of marked entry indexes and prints them in current row order on accept.

Mode-specific behavior lives in `App` methods and the mode loader rather than in separate UI code paths:

- **drun** scans application directories (`$XDG_DATA_HOME/applications` then `$XDG_DATA_DIRS/applications`), resolving localized `Name`/`GenericName`/`Keywords` and `OnlyShowIn`/`NotShowIn`/`TryExec`/`Hidden`/`NoDisplay`/`Type=Application`, shadowing by desktop ID. Its binary cache key includes locale, current desktops, and per-file fingerprints, so editing a `.desktop` file in place invalidates it. Entries borrow frecency bias by desktop ID.
- **run** scans `$PATH` directories for non-hidden executable files, deduplicates by name (first path wins), and caches the list keyed by directory and per-file fingerprints (path, mtime, size, permission mode), so chmod/edits/additions invalidate it.
- **ssh** extracts plain host aliases from `~/.ssh/config` and `known_hosts` (skipping wildcards and hashed entries), launches `ssh HOST` in a terminal.
- **images** entries apply wallpapers on accept; `filebrowser` entries open files with `xdg-open` and navigate directories. The filebrowser supports hidden-file toggling, directory-relative prompt labels, and parent navigation.
- **window** orders open toplevels by MRU (active first, then recency), renders active/minimized/fullscreen markers, `[app_id]` badges, and desktop-entry icons, and supports activate (Enter/double-click), close (`Delete`/`Ctrl+W`), and minimize (`Ctrl+M`) through wlr toplevel requests; on ext-only compositors, close/minimize print an error and keep the window open. **combi** and **script** are described above and in [Scripting and protocols](scripting.md).
- **history** lists recorded accepted text, newest first, with opt-in recents pinning.

`App::handle_action` owns the semantics of every remappable action, including inspect navigation, `accept-terminal` and `toggle-mark` (mark toggle in multi-select, terminal launch for run/combi-run entries, otherwise accept), `window-close`/`window-minimize` (window mode only, without inspect), favorites, and the filebrowser `Left`-to-parent rule. The Wayland runtime only handles input policy that needs UI context (typing, mode switching, custom slots, script callbacks, inspect input consumption).

## Script and wallpaper integration

**Script mode.** The runtime starts an initial script invocation when the window is created (if a command is configured), polls its result on the tick, and stores opaque `data` separately from the query. Selection changes are derived from the selected row's `info`; custom input runs callback 2 from the query. The parser/lifecycle details are in [Scripting and protocols](scripting.md). The runtime keeps at most one script invocation in flight; selection callbacks are re-checked after a result, and custom-input presses during an invocation are dropped.

**Wallpaper.** `wallpaper::apply` builds a placeholder context (canonical path, output from `[wallpaper] output` or the window's focused output, dimensions from the image header), then either runs a custom template detached or invokes the selected backend. Daemon backends (`awww`/`swww`, `hyprpaper`) are driven through CLI tools and their exit status is checked; long-running setters use the spawn-and-replace algorithm with session/program/output matching described in [Wallpapers](wallpapers.md#spawn-and-replace-safety). Auto-detection scans `/proc` and runtime/tmp sockets in fixed priority order.

## Build, install, and packaging flow

- **Build.** `cargo build --release --locked --features full` builds the packaged feature set. The core build (`--features` absent) is what the 6 MB CI budget measures; the full build is measured against a 10 MB budget. `scripts/ci.sh` runs installer tests, formatting, clippy for core and full, tests for core and full, a core release build with the 6 MB guard, and a full release build with the 10 MB guard.
- **Installer (`scripts/install.sh`).** A bash script that detects the distribution family from `/etc/os-release` and the architecture, chooses a channel (`arch`, `deb`, `rpm`, `portable`, `nix`, `cargo`), installs missing runtime libraries through the distribution package manager unless `--no-deps`, downloads the matching release asset, verifies it against `SHA256SUMS`, authenticates `SHA256SUMS` itself against an embedded digest for the default release (or `FOTO_RELEASE_SHA256SUMS_SHA256`, or `--allow-unverified-sum` with a warning for other versions), and installs it. `--dry-run` prints the plan without downloading, cloning, or installing. `--package PATH` installs a local Arch package directly on Arch-family systems and rejects other families or methods. If a release install fails in `auto` mode, it falls back to a local package or a source install; source installs ensure system build dependencies, install Rust ≥ 1.88 via a checksum-verified rustup-init download when needed, fall back to `rasi,config-kdl,svg-text` if `libdav1d` headers are missing, and write a starter config if none exists.
- **Release packaging.** `scripts/package-arch.sh` stages a source tarball, runs `makepkg`, and copies the package to `target/arch-pkg/`. `scripts/package-release.sh` builds the full binary, the Arch package, a portable tarball (binary, README, LICENSE, config examples, docs, font assets, `scripts/modi-demo.sh`, Rofi examples), `.deb`/`.rpm` through a SHA-256-pinned nfpm download, and `SHA256SUMS` into `target/release-assets/`; it verifies `Cargo.toml` and `DEFAULT_VERSION` in the installer agree. Package manifests install the binary, licenses, docs, font assets, and examples.
- **Nix.** `flake.nix` exposes `foto` for x86_64-linux and aarch64-linux and forwards to `packaging/nix/default.nix`. The derivation builds with `full`, disables checks (no Wayland session/fonts in the sandbox), and installs docs, font assets, Rofi examples, and licenses. It is not built in CI.
- **CI.** GitHub Actions on Ubuntu installs `pkg-config`, `libxkbcommon-dev`, `libwayland-dev`, and `libdav1d-dev`, then runs `scripts/ci.sh`. Installer tests run offline against fake commands/fixtures; the compatibility smoke suite and benchmarks are manual because they need a live Wayland session.

## Testing strategy

- **Unit tests** live beside each module. They cover CLI parsing, config/KDL validation, theme parsing/imports/cache/specificity, dmenu/script protocols, desktop/index parsing and cache invalidation, matching, keymaps, app navigation/inspect/favorites/sorting/grid math, wallpaper argument/placeholder/detection/process matching, media decode/cache/scheduler/session/source behavior (including SVGZ, animation limits/cancellation, symlink loops, LRU, and stale-request handling), and Wayland helpers (anchors, damage, script decisions).
- **Compatibility smoke suite** (`scripts/compat-smoke.py`) runs the built binary under a Wayland session using virtual keyboard input and mock wallpaper tools. It covers Rofi/Fuzzel dmenu, multi-select, image pipelines, direct/picker wallpaper, modes, Tab switching, script callbacks and custom input, `.rasi` compile/cache, every wallpaper adapter, auto-detection priority, failure surfacing, and filebrowser `xdg-open`. See [Compatibility](COMPATIBILITY.md#tested-compatibility).
- **Installer tests** (`scripts/test-install.sh`) are offline and side-effect-free: fake `git`/`curl`/`pacman`/`ldconfig`/`cargo`/`rustc` record calls so dry-run plans, removed options, `--package`, and `--no-deps` behavior are verified without network or system changes. They run in CI.
- **Benchmarks** (`scripts/bench.sh` + `examples/bench.rs`) measure spawn-to-first-frame, RSS, filter/redraw timing with 10k entries, and binary size. `examples/vkbd.rs` and `examples/vptr.rs` inject keyboard/pointer input for live tests. See [Development](development.md#benchmarks-and-virtual-input).

## Why these choices

- **One window per navigation/mode switch** keeps state ownership simple and avoids complex incremental mode transitions; the cost is a new layer surface and first-frame render, which the benchmarks keep within budget.
- **A tiny CPU renderer** (tiny-skia + fontdue) avoids a GPU/EGL stack and keeps the binary and dependencies small; the tradeoff is that very large images are decoded on CPU, so decode is bucketed, async, and bounded.
- **A single-shot process with on-disk caches** makes idle cost zero and avoids a daemon to manage; the tradeoff is that each launch pays index/cache validation and surface setup, which are kept small via binary caches, fingerprints, and the embedded font subset.
- **A style-mapping `.rasi` layer** gets real Rofi themes working for the common case without importing a full layout engine; unsupported properties warn instead of failing, and specificity is a documented, predictable subset.
- **Conservative process matching** for wallpaper replacement trades the rare case of an unusual process wrapper for never killing an unrelated process that mentions `swaybg` or `wbg` in its arguments.
