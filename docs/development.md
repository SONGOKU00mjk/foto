# Development

This guide covers building `foto`, running the test and compatibility suites, cutting release assets, and keeping the documentation accurate. It is written for contributors working from a checkout.

## Requirements

- Linux with a Wayland compositor exposing `zwlr_layer_shell_v1` for live testing (Sway, Hyprland, Niri, River 0.2.x, Labwc, ...).
- Rust **1.88 or newer** and Cargo.
- `pkg-config` and a C compiler.
- `libxkbcommon` development headers.
- `libdav1d` development headers for `codec-avif` / `full`.
- On Debian/Ubuntu: `sudo apt-get install pkg-config libxkbcommon-dev libwayland-dev libdav1d-dev build-essential`.

`scripts/ci.sh` and the installer scripts honor a workspace-local `.cargo-home` directory if one exists (`CARGO_HOME` is set to it when unset), which is useful in sandboxes. Otherwise standard Cargo caching applies.

## Build

```sh
cargo build --release --locked --features full
./target/release/foto --version
```

Features:

| Feature | What it adds |
| --- | --- |
| default (core) | launcher modes, dmenu, images/wallpapers, filebrowser, window, ssh, combi, script |
| `rasi` | Rofi `.rasi` themes and configs |
| `config-kdl` | KDL configuration parser |
| `svg-text` | SVG text and embedded raster images |
| `codec-avif` | AVIF decoding through system `libdav1d` |
| `codec-jxl` | JPEG XL decoding (pure Rust) |
| `rtl` | Arabic/RTL shaping and bidi (rustybuzz + unicode-bidi) |
| `full` | all of the above |

Packaging builds use `--features full`. CI enforces two release-binary size budgets: the core release binary must not exceed 6,000,000 bytes, and the full-feature release binary must not exceed 10,000,000 bytes. Run the gate with `./scripts/ci.sh`; it builds the core binary first and records its size, then builds `--features full --bin foto` and measures that, so the core size is captured before the full build overwrites `target/release/foto`. Do not hard-code measured binary sizes or test counts in documentation unless you measured them on the final tree.

For a quick build without release optimization:

```sh
cargo run -- --version
```

## Tests and checks

Run the standard gate before handing off:

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo clippy --all-targets --features full -- -D warnings
cargo test --locked
cargo test --locked --features full
./scripts/ci.sh
```

- `cargo test --locked` runs the core unit tests (library and binary targets).
- `cargo test --locked --features full` additionally covers Rofi theme parsing/cache, KDL config, SVG text, RTL shaping tests, AVIF, and JPEG XL code paths.
- `scripts/ci.sh` is the authoritative local gate: it runs `scripts/test-install.sh`, `cargo fmt --check`, clippy for core and full, tests for core and full, a core release build with the 6 MB size guard, and a full-feature release build with the 10 MB size guard. Do not bypass the guards by changing them; reduce size or justify the change.

Tests are colocated with their modules and use `target/test-tmp` under the manifest directory for temporary files, keeping system `/tmp` cleaners out of test runs. Feature-gated tests are compiled only with their feature.

### Installer tests

`scripts/test-install.sh` runs `scripts/install.sh` completely offline:

```sh
./scripts/test-install.sh
```

It copies the installer to a temporary directory, puts fake `git`, `curl`, `wget`, `pacman`, `ldconfig`, `cargo`, `rustc`, `pkg-config`, `cc`, `ldd`, and `uname` commands first on `PATH`, and uses OS-release fixtures for Arch and Debian. Every call is logged, so the tests assert both output plans and that no unexpected command ran. Coverage includes:

- syntax checks (`bash -n`) for the installer, this test script, the Arch/release packaging scripts, PKGBUILD, and `sh -n scripts/ci.sh`;
- help output and removed options (`--yes`, `-y`, `--full`) rejected with status 2;
- dry-run source and auto-fallback installs: fetch plan printed, placeholder checkout used, no `git` or `curl` call;
- `--package` on Arch (dry-run plans `pacman -U`, no fetch/clone), on Debian (status 2 with family explanation), with `--method cargo` (status 2), and with a missing file (status 2);
- `--no-deps` with missing runtime libraries on Arch: a warning plus the prebuilt Arch plan, not a fallback to Cargo;
- no network, clone, package manager, or filesystem changes outside the temporary directory.

It runs first in `scripts/ci.sh`.

### Compatibility smoke suite

`scripts/compat-smoke.py` exercises a real build under a live Wayland session using the virtual-keyboard helper and mock tools:

```sh
# Builds target/release/foto with --features rasi and target/debug/examples/vkbd.
python3 scripts/compat-smoke.py
```

Requirements: `WAYLAND_DISPLAY` set, Python 3, a compositor supporting `zwp_virtual_keyboard_v1`, and network access for the first Cargo build. It creates fixtures and fake wallpaper tools under `target/compat-smoke/`; it never touches a real wallpaper daemon. Use `FOTO_SMOKE_FEATURES=full` to test all features or `FOTO_SMOKE_FEATURES=` for core. It is not part of CI because it needs a compositor.

The suite prints `PASS`/`FAIL` per check and a final total. It covers Rofi/Fuzzel dmenu flags, multi-select with Shift+Enter, custom placeholders and direct/picker wallpaper behavior, image pipelines, default mode and aliases, run/ssh/combi/mode switching, script selection and custom input, `.rasi` compile and cache hits, every wallpaper adapter, auto-detection priority and failure surfacing, and filebrowser `xdg-open`. See [Compatibility](COMPATIBILITY.md#tested-compatibility) for the scenario groups.

### Benchmarks and virtual input

```sh
./scripts/bench.sh
```

`scripts/bench.sh` builds the release binary and the `bench` example and runs it. The harness measures spawn-to-first-frame for `drun`, `run`, and `dmenu`, active RSS, filter/redraw timing with 10,000 entries, binary size, and the full render path without a compositor (`MediaSession::prepare` cache-hit timing, `Renderer::render`, damage diff, and the shm RGBA→ARGB8888 copy). Set `FOTO_BENCH_IMAGES_DIR=<folder>` (with a warm `XDG_CACHE_HOME`) to also measure the cached image-grid startup. The harness prints medians, min/max, p95, and samples, and writes a machine-readable summary to `target/bench-<timestamp>.json` (override or disable it with `FOTO_BENCH_JSON_OUT`). It also carries the budget targets (for example ≤ 20 ms cold start, ≤ 25 MiB RSS for launchers, ≤ 8 ms filter/redraw, ≤ 35 ms cached grid, ≤ 128 MiB image-mode RSS). Compare like-for-like environments: compositor, display server (native vs nested), and x86_64 hardware all affect results. Do not put unmeasured numbers into documentation.

The virtual input helpers are examples:

```sh
cargo build --example vkbd --example vptr
# Keyboard: text=..., key=Return, chord=ctrl+p, sleep=200
./target/debug/examples/vkbd text=bet key=Return
# Pointer: abs=X,Y, click, scroll=STEPS (positive = down), sleep=MILLIS
./target/debug/examples/vptr abs=400,300 click
```

`vkbd` uses `zwp_virtual_keyboard_v1`; `vptr` uses `zwlr_virtual_pointer_v1`. Both require a compositor that exposes those protocols. The compatibility suite uses `vkbd`; `vptr` is useful for manually checking grid clicks and scrolling.

`scripts/smoke-install.sh /path/to/foto` checks `--version`/`--help` for an installed binary and, when a Wayland session and `vkbd` are available, runs a live `--dmenu` selection.

## Release packaging

`scripts/package-release.sh` builds everything on the Releases page into `target/release-assets/`:

- the Arch package (via `scripts/package-arch.sh`, staged in `target/arch-pkg/`),
- the portable tarball `foto-<version>-x86_64-unknown-linux-gnu.tar.gz` (binary, README, LICENSE, config examples, docs, font assets, `scripts/modi-demo.sh`, Rofi examples),
- `.deb` and `.rpm` built with nfpm from `packaging/nfpm.yaml`,
- `SHA256SUMS`.

The script reads the version from `Cargo.toml` and fails if it does not match `DEFAULT_VERSION` in `scripts/install.sh`. nfpm 2.x is downloaded into `target/nfpm/` when missing and verified against the embedded `NFPM_SHA256` pin before it is extracted; override the binary with `NFPM=/path/to/nfpm`, the version with `NFPM_VERSION`, or the digest with `NFPM_SHA256`. At the end it prints the SHA-256 of the generated `SHA256SUMS`; embed that value as `RELEASE_SHA256SUMS_SHA256` in `scripts/install.sh` and commit it before publishing the tag, assets, and `gh release create`. See [Packaging](PACKAGING.md) for formats, contents, and options.

Before a release, check that version values agree in `Cargo.toml`, `scripts/install.sh` (`DEFAULT_VERSION`), `packaging/arch/PKGBUILD` (`pkgver`), and `packaging/nix/default.nix` (`version`). `package-release.sh` checks only the first two.

## Continuous integration

`.github/workflows/ci.yml` runs on push and pull request on `ubuntu-latest`:

1. checkout and stable Rust with `rustfmt` and `clippy`;
2. `apt-get install pkg-config libxkbcommon-dev libwayland-dev libdav1d-dev`;
3. `./scripts/ci.sh` (installer tests, fmt, clippy core + full, tests core + full, core release build + 6 MB guard, full release build + 10 MB guard).

Live Wayland compatibility tests and benchmarks are not in CI; run them locally when changing the Wayland, input, media, or wallpaper code.

## Nix

`flake.nix` exposes `packages.<system>.foto` (and `default`) and `apps.default` for `x86_64-linux` and `aarch64-linux`; `packaging/nix/default.nix` is the derivation.

```sh
nix build github:SONGOKU00mjk/foto
nix profile install github:SONGOKU00mjk/foto
```

The Nix expressions are provided as a convenience and are **not** built in CI. The derivation builds with `full`, sets `doCheck = false` (the build sandbox has no Wayland session or desktop fonts; unit tests run in CI), and installs docs, font assets, Rofi examples, and licenses. If you change build features, dependencies, or installed assets, update the derivation and note that it is untested in CI unless you build it with Nix locally.

## Documentation structure

The docs follow Diátaxis, with the existing reference pages kept at their established paths:

| Document | Type | Purpose |
| --- | --- | --- |
| [README.md](../README.md) | Hub | What `foto` is, highlights, quick install, quick start, modes, docs index. |
| [Getting started](getting-started.md) | Tutorial | Install and try each major workflow end to end. |
| [Configuration](configuration.md) | Reference + how-to | Discovery, every config section and default, keybindings, recipes. |
| [Scripting and protocols](scripting.md) | How-to + reference | dmenu stdin, script mode, custom actions. |
| [Wallpapers](wallpapers.md) | How-to | Direct apply vs picker, backends, placeholders, replacement safety, compositor startup. |
| [Themes](themes.md) | How-to | `.rasi` lookup, imports, cache, mappings, specificity, non-ASCII. |
| [Architecture](architecture.md) | Explanation | Module map, event loop, media pipeline, packaging flow, constraints. |
| [Development](development.md) | How-to | Build, tests, compatibility suite, packages, CI, docs maintenance. |
| [Compatibility](COMPATIBILITY.md) | Reference | Flags, modes, dmenu/script protocol, wallpapers, compositors, tested matrix. |
| [Packaging](PACKAGING.md) | Reference | Install channels, installer options, package contents, release process. |
| [config.example.toml](../config.example.toml), [config.example.kdl](../config.example.kdl) | Reference | Annotated configuration examples. |

Maintenance notes:

- `config.example.toml` and `config.example.kdl` are parsed by unit tests (`example_config_is_valid`, `example_kdl_config_is_valid_and_matches_defaults`). Keep them valid; add new keys with defaults and comments.
- Keep relative links valid. README image links must resolve inside the installed package layout too: packages install `docs/` and `assets/fonts/` under `/usr/share/doc/foto/` so links like `docs/...` work from the installed README.
- Update [Compatibility](COMPATIBILITY.md), [Configuration](configuration.md), and [Packaging](PACKAGING.md) whenever flags, config keys, defaults, installer options, or package contents change.
- Do not state test counts or binary sizes unless measured on the final tree; prefer describing what is covered.
- Terminology: `foto` lowercase; Rofi and Fuzzel capitalized; modes lowercase (`drun`, `run`, ...); key names as in the config (`Up`, `ctrl+p`, `shift+Enter`).

To check links locally, a quick script can extract Markdown links and verify relative targets exist. At minimum, check any link you add or rename, including anchors referenced from other docs (for example `COMPATIBILITY.md#flags`, `configuration.md#anchor-values`, `development.md#troubleshooting`).

## Troubleshooting

| Problem | Cause / fix |
| --- | --- |
| `foto: cannot connect to Wayland: ...` | `WAYLAND_DISPLAY` is unset or the socket is unreachable. Run inside a Wayland session. |
| `compositor does not support zwlr_layer_shell_v1` | The compositor is not wlr-layer-shell compatible (for example River ≥ 0.5, GNOME/Mutter, or X11). Use a supported compositor/session. |
| `output 'DP-1' not found (available: ...)` | `[layout] output` or `[wallpaper] output` names an output that does not exist. Use one of the listed names or unset it. |
| `Rofi .rasi themes require building foto with the 'rasi' feature` | The binary is a core build. Rebuild with `--features rasi` or `--features full`, or remove `--theme`/`theme_rasi`. |
| `layout.direction = "rtl" requires the 'rtl' feature` (or the locale-resolved RTL variant) | The binary is a core build and the resolved layout direction is RTL. Rebuild with `--features rtl` or `--features full`, or set `layout.direction = "ltr"`. |
| `no system fonts found for '...'` | No usable system font matched and the generic fallback failed (minimal container). Install a font package or use the embedded default family. |
| Arabic text shows as tofu or boxes | The default embedded font has no Arabic glyphs. `rtl` builds scan installed system fonts for coverage, and `layout.font_fallback` pins a specific installed family or file (for example `"Scheherazade New"` or `"Noto Naskh Arabic"`); a core build needs `font_fallback` because it does not scan system fonts. Build with `--features full` for shaping and bidi. |
| `clipboard not supported by compositor` toast | The compositor exposes neither `ext_data_control_manager_v1` nor `zwlr_data_control_manager_v1`. Copying still works in compositors with either protocol; nothing else is affected. |
| `history mode is disabled ([history] enabled = false)` | `--show history` or `default_mode = "history"` was used while recording is off. Set `[history] enabled = true` or pick another mode. |
| `no pinned SHA256SUMS digest` during install | A custom version/repo or mirror needs `FOTO_RELEASE_SHA256SUMS_SHA256=<sha256-of-SHA256SUMS>`, or `--allow-unverified-sum` to accept the unauthenticated checksum with a warning. |
| `Cannot read config ...` / `invalid TOML config` | A config file is unreadable or malformed. `--config` and discovery errors include the file path; check bracket/section syntax and value ranges. |
| `script mode requires [script] command = ...` | `--show script` (or `default_mode = "script"`) was used without `[script] command`. Add a command or remove script from the mode list. |
| `Script error: ...` row in the window | The initial script invocation failed (non-zero exit or spawn error). The row includes the error/stderr; check the command and permissions. |
| `foto: theme: unsupported ...` warnings | Rofi properties/rules outside the mapped subset are ignored. Theme still applies; see [Themes](themes.md#supported-mappings). |
| `no supported wallpaper daemon detected` | Nothing in the auto-detect order is running. Start the daemon/setter or set `backend`/`command`; see [Wallpapers](wallpapers.md#auto-detection). |
| `foto wallpaper FILE` opens a window instead of applying | `FILE` was a directory, multiple paths were given, or `-` was used; the picker opens instead. Direct apply requires exactly one non-directory path. |
| Old wallpaper process survives | It belongs to another Wayland session/output or does not match the program identity rules; `foto` deliberately avoids killing unrelated processes. See [Spawn-and-replace safety](wallpapers.md#spawn-and-replace-safety). |
| Live smoke test fails to inject keys | The compositor does not expose `zwp_virtual_keyboard_v1` / `zwlr_virtual_pointer_v1`, or `WAYLAND_DISPLAY` is missing. Use a nested Sway/Hyprland session. |
| Cargo build fails on `libdav1d` | Install the dav1d development package, or build without AVIF using `--features rasi,config-kdl,svg-text`. |
| Core binary exceeds the 6 MB guard (or full binary exceeds 10 MB) | Check that optional features are not enabled by default and review new dependencies/assets; the guards are intentional. |
| `... cannot start ... runtime libraries may be missing` after install | Install `libxkbcommon` (`libxkbcommon0` on Debian) and `libdav1d7` for full builds, or rerun the installer without `--no-deps`. |

For diagnostics, `FOTO_DEBUG=1` prints surface sizing, `FOTO_DEBUG_MEDIA=1` prints media scheduling/preview state, and `FOTO_DEBUG_TIMING=1` prints theme cache and source walk timings to stderr.
