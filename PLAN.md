# foto v0.3 Implementation Plan

Status: complete — v0.3.0 implemented, reviewed, and released.
Owner: lead. Subagents execute work packets; the lead reviews every diff and is the only one who decides or commits.

## 1. Mission and non-negotiables

Deliver, in this order:
1. Typos/docs fixes, removal of the `.desktop` entry, logo/icon assets, `dist/`, `docs/BRAND.md` and `contrib/niri-rice/`, security fixes for all Medium+High findings, and performance/size work with measured before/after numbers.
2. Mouse foundation (shared hit-testing, hover, click/double-click, wheel viewport scroll, scrollbar drag, clickable tabs, cursor shapes).
3. Arabic/RTL support behind the `rtl` cargo feature (default core stays dependency-light; `full` includes `rtl`).
4. UX features A–H: clipboard + history, rofi/fuzzel parity, metadata + zoom/pan with LOD, slideshow + favorites, combi prefixes + caps, multi-select, window-mode improvements.

Hard rules:
- Plan first, then execute in reviewable phases. No subagent may run `git commit`, `git push`, `git tag`, or rewrite history. Only the lead commits, after its own review of the full diff and a green gate.
- Subagents make no product/design decisions. If a spec is ambiguous or a required change falls outside the packet write scope, stop and report to the lead instead of improvising.
- The lead writes/updates this file. Subagents read it and the task brief they receive; they may not edit it.
- Model routing: all subagents currently run on the parent route `openrouter/deepseek/deepseek-v4.1-flash-1214` because the host subagent model-selection setting only permits the parent route (verified m00222; `meta/muse-ember-1.1`, `tencent/hy4-flash`, `tencent/hy4.1-flash` are rejected with MODEL_ROUTE_NOT_ALLOWED). Use reasoning effort `low` for mechanical, well-specified edits and `high` only for complex work (RTL/text engine, mouse integration, perf, security code changes). Never hand a low-effort agent a design decision.
- Every packet must leave the tree compiling and tests passing (`cargo test`, `cargo clippy --all-targets -- -D warnings`, and for full-feature work `--features full`). Run `cargo fmt` on touched files.
- Do not add new direct dependencies unless the packet explicitly says so. Allowed new direct deps are exactly: `rustybuzz = "=0.20.1"`, `unicode-bidi = "=0.3.18"`, optionally `unicode-script = "=0.5.9"` (all already in Cargo.lock), gated behind feature `rtl`.
- Binary budgets: core release <= 6,000,000 bytes (CI gate, scripts/ci.sh); full release <= 10,000,000 bytes (new gate). Full currently 7,802,912 B; core was 4.76 MB at v0.2.0 — measure, do not assume.
- No commits per packet. Lead reviews diff, requests fixes, reruns gate, then commits the phase.

## 2. Environment and baseline

Baseline recorded at `target/bench-baseline.md` (2027-01-01): core 4,761,992 B; full 7,800,832 B; 186 tests; 10k filter median 2.074 ms, filter+redraw median 2.647 ms; cold-start child launch failed in this sandbox (needs live Wayland session) — must be measured in a live session.

- Working dir `/mnt/Movies/Obs/Foto`; git branch `main`; last commit `5931895` (release 0.2.0); cargo/rustc 1.100.0; MSRV 1.88 documented.
- Existing benchmarks and gates: `scripts/ci.sh`, `scripts/bench.sh`, `examples/bench.rs`, `examples/vkbd.rs`, `examples/vptr.rs`, `scripts/compat-smoke.py` (needs compositor; not CI).
- Phase 0 baseline (lead, before any code changes): record in this file or `target/bench-baseline.md`:
  - `cargo test` and `cargo test --features full` pass counts
  - core release binary size and full release size (use the exact ci.sh commands)
  - `scripts/bench.sh` numbers: cold start (median of 20), idle RSS, 10k filter+redraw p95, cached grid, and any missing full-render-path measurements
  - `target/release/foto --version`

## 3. Acceptance contract (from Q28)

All measured on the same machine/session, same build flags, after warm-up; before/after recorded:
- Cold start: median of 20 <= 20 ms (no regression > 5%).
- Idle RSS <= 25 MiB (image mode <= 128 MiB).
- 10k-entry filter + redraw p95 <= 8 ms.
- Cached grid render <= 35 ms.
- Full render path (`MediaSession::prepare` + `render_if_ready`/damage/shm/frame copy) no regression > 5% vs Phase 0 baseline.
- Core release <= 6,000,000 bytes; full release <= 10,000,000 bytes.
- `scripts/ci.sh` green; `scripts/compat-smoke.py` documented as compositor-only.

## 4. Work packets

Packet IDs are stable; the lead dispatches each with this card plus current baseline numbers. `Effort` is the subagent reasoning effort. `Write scope` is advisory but enforced by the lead when dispatching: one writer per file at a time.

### Phase 0 — Baseline and safety net (lead)
- P0.1 Record baseline numbers and CPU/host identity; create a throwaway baseline binary copy for size comparison.
- P0.2 Confirm CI gate commands and current pass state before edits.
- Output: baseline section filled; no source changes.

### Phase 1 — Docs/typos, removals, security, performance

#### P1-A Typo and documentation fixes (effort low)
Scope: `src/cli.rs` HELP text only (no behavior change), `docs/COMPATIBILITY.md`, `docs/scripting.md`, `docs/PACKAGING.md`, `docs/development.md` typo lines only, `README.md` typo lines only.
Findings to fix:
- `src/cli.rs` HELP: missing value placeholders after `-config`, `-theme`, `-width`; document accepted single-dash `-anchor`, `-accept-nth`, `-only-match`, `--no-custom`; keep help text aligned with parser (check parser lines 120–230).
- `docs/scripting.md`: says six variables but eight `ROFI_*`/`FOTO_*` variables are cleared/exported; fix count/list to match `src/script.rs`. Also remove/avoid exposing internal `handle_script_accept` in `docs/COMPATIBILITY.md:113` unless it is a public flag.
- `docs/PACKAGING.md`: fix malformed icon glob (actual dirs 32x32..512x512, scripts/install.sh:294 / PKGBUILD:33).
- `docs/BRAND.md` is deleted in P1-B, so do not edit it here.
- Add `rust-version = 1.88` to `Cargo.toml`? That task belongs to P1-B (packaging) — the docs claim MSRV 1.88; lead decides whether to add the field. Do not touch Cargo.toml in P1-A.
- Sweep touched docs for British/American spelling consistency only where it is clearly a typo; do not restyle prose.
Acceptance: `cargo test` unchanged; `cargo clippy --all-targets -- -D warnings` clean; no behavior change; list each changed file and line in the report.

#### P1-B Removals, packaging, installer and supply chain (effort high for script logic; spans multiple files)
Scope: delete `packaging/foto.desktop`, `assets/logo/`, `docs/BRAND.md`, `dist/` (tracked), `contrib/niri-rice/` (whole `contrib/` if empty); update `packaging/arch/PKGBUILD`, `packaging/nfpm.yaml`, `packaging/nix/default.nix`, `scripts/package-release.sh`, `scripts/install.sh`, `scripts/test-install.sh`, `scripts/smoke-install.sh` (only if referencing removed items), `scripts/compat-smoke.py` (only references), `README.md` (header/lockup, highlights, install, links), `docs/PACKAGING.md`, `docs/development.md`, `docs/architecture.md`, `docs/themes.md`, `docs/wallpapers.md`, `docs/getting-started.md`, `flake.nix`, `.gitignore` if needed; add `rust-version = "1.88"` to `Cargo.toml`.
Requirements:
- Remove all packaging/install references to the desktop entry, hicolor icons, logo, `dist/` fallback and `contrib/niri-rice/`. Keep `assets/fonts/`, `LICENSE`, docs/screenshots.
- Installer: `install.sh` must not `curl | sh` unpinned; download rustup-init, verify against a pinned SHA256 (env override documented), then execute locally. No `sh -c` pipelines with network input. Keep existing options/flags and update `--help`/docs.
- Release script: pin nfpm tarball SHA256, download, verify, extract; no executing unverified download. Package metadata (nfpm/PKGBUILD/nix) updated to the new payload.
- README lockup header currently includes the logo/icon assets: replace with text-only header and keep screenshots.
- `scripts/test-install.sh` dry-run assertions updated; syntax checks drop `contrib/`.
Acceptance: `bash -n` on all touched scripts; `scripts/test-install.sh` passes; `cargo fmt --check`; no references left (grep for `foto.desktop`, `assets/logo`, `niri-rice`, `dist/` in packaging/scripts/docs, allowing intentional mentions in compatibility/history).
Dependencies: none; can run parallel with P1-A? It touches README/docs, so sequence P1-A then P1-B, or give P1-B docs files after P1-A lands. Lead will serialize README/docs edits.

#### P1-C Security code fixes (effort high)
Scope: `src/media/decode.rs`, `src/media/sources.rs`, `src/media/cache.rs`, `src/media/icons.rs`, `src/wallpaper.rs`, `src/exec.rs`, `src/ssh.rs`, `src/dmenu.rs`, `src/script.rs`, `src/rasi.rs`, `src/run.rs`, `src/frecency.rs`, `src/xdg.rs`, `src/util.rs`; docs only if behavior is documented. Do not touch `src/wayland.rs`, `src/ui*.rs`, `src/app.rs`, `src/text.rs`, `src/matcher.rs`.
Requirements (from Q11):
- Replace unbounded `fs::read` for user-controlled image/theme files with a bounded, non-regular-rejecting reader (metadata check + read up to 256 MiB compressed cap; apply before alloc; keep format-specific caps). Reject non-regular files (FIFO/socket/device) and report error cleanly.
- Symlinks: allow but validate canonical target stays inside allowed roots for image sources; do not follow into `/proc`/`/sys` or arbitrary files; avoid TOCTOU by opening once and reading from the same handle.
- PATH resolution: pass validated absolute path when spawning wallpaper command instead of re-resolving bare name (wallpaper.rs:582–631, exec.rs:22).
- SSH: reject hostnames/options starting with `-` in `is_plain_host` (ssh.rs:14–21, :94).
- dmenu: per-line cap 1 MiB, total 64 MiB, bounded reader; no unbounded `read_until`.
- script: cap captured stdout/stderr at 64 MiB (bounded wait/read, kill on overflow with clear error).
- Temp files: use `create_new(true)` mode 0600 in rasi/run/frecency/cache; never `fs::write` over a predictable path that follows symlinks; use atomic temp+rename where applicable.
- XDG paths: require absolute, reject empty/relative (`xdg.rs:15–29`); document behavior in code comment.
- rasi `@import`/`@theme`: count/depth/byte caps with clear errors; avoid cycles; keep relative resolution inside config dir.
- Process kill: match exact process/PID identity rather than broad kill (`wallpaper.rs:505–530`); be conservative and test on Linux.
- mmap SIGBUS in cache (`cache.rs:100–101`): validate length/read fallback or handle truncation; document.
- Socket autodetect (`wallpaper.rs:303–333`): validate `XDG_RUNTIME_DIR`/socket ownership and only connect to `$XDG_RUNTIME_DIR/wayland-*`; avoid `/tmp` guessing.
- `src/media/icons.rs`: reject crafted desktop icon paths that escape theme dirs (`..`/absolute) and keep lookup deterministic.
Acceptance: unit tests for each fix where feasible (bounded readers, leading-dash SSH, caps, symlink escape, temp perms); `cargo test`, `cargo test --features full`, both clippy runs clean. Report file:line for each finding.

#### P1-D Performance baseline harness + fixes (effort high for fixes; bench harness can be a separate low effort packet)
- P1-D1 Bench harness (effort low): extend `examples/bench.rs` and `scripts/bench.sh` to cover full render path: `MediaSession::prepare` decode/cache hit, `Renderer::render`/damage/shm path, frame copy if measured without compositor; document how each number is collected and units; keep existing metrics. Output: `target/bench-*.json`/md.
- P1-D2 Hot-path fixes (effort high), after P1-C so security writes do not collide:
  - `src/wayland.rs`: stop full-frame pixmap clear/copy/diff and `last_frame.to_vec` clone on every render where damage tracking can be used; keep correctness for animations/video; measure render path.
  - `src/app.rs` + `src/matcher.rs`: avoid per-keystroke `Vec<char>` and `to_lowercase`/String allocs; precompute lowercase/case-fold at entry build or cache; rebuild regex only when query/pattern changes.
  - `src/text.rs`: avoid per-pixel `/255`, O(n²) input truncation and avoidable allocations; cache advances/metrics.
  - `src/media/session.rs`: reduce UI-thread hashing + synchronous cache loads if safely movable/async; do not destabilize scheduler.
  - `src/media/icons.rs`: replace brute-force icon lookup with indexed lookup (coordinate with P1-C: P1-C owns correctness; P1-D2 may optimize after P1-C lands).
  - Do not change benchmark semantics or weaken tests. Every optimization must show a before/after measurement on the same host; revert anything within noise.
Acceptance: baseline vs after table; full render path no regression >5%; targets above; all tests/clippy; size deltas recorded.

#### P1-E Size and CI guards (effort low)
Scope: `scripts/ci.sh`, `docs/development.md` (gate/budget section), `README.md` only if budget documented there.
- Keep core <= 6,000,000 bytes gate; add full `--features full` <= 10,000,000 bytes gate. Make failure messages report actual bytes. Do not hard-code unmeasured sizes in docs.
- If RTL later pushes core over 6 MB, that is a lead decision: re-baseline with numbers under Q10, do not silently raise.

### Phase 2 — Mouse foundation

Design (approved Q15/Q16): one shared layout/hit-test source, pointer state machine, hover, click vs double-click, wheel viewport scroll, scrollbar drag, clickable tabs, cursor shape, in-surface context menu in inspect; fix list-fallback bug where clicks behind preview/ListSplit/scrollbar select rows.

- P2-A Pure layout + hit-test module (effort high): new `src/hit.rs` with `FrameLayout`, `Rect`, `Hit` enum (Header/Input/Tab(i)/Row(i)/Preview/PreviewMeta/Scrollbar{track,thumb,draggable}/InspectHud/InspectCanvas/Menu(id)/Outside), pure `hit_test(&FrameLayout, x, y)`, grid metrics shared with ui/ui_media; unit tests covering list, grid, inspect, ListSplit, header/tabs, scrollbar thumb. Refactor `ui.rs`/`ui_media.rs` geometry to consume this module (no visual change). Add `mod hit;` in `main.rs`.
- P2-B Pointer integration (effort high; depends on P2-A): `src/wayland.rs` pointer state machine (Enter/Motion/Leave/Button/Axis/Frame; press/motion/release; click select, second click same row within ~400 ms accept; Ctrl/Shift click multi-select in Phase 4; wheel scrolls viewport 3 list rows / 1 grid row per notch, selection clamped; scrollbar drag maps to app scroll; tab click switches mode; hover highlight default on motion + dirty); `src/app.rs` APIs (`select_row_at`, `scroll_to`, viewport rows/grid columns, hover state, `-hover-select` opt-in, menu state); `src/main.rs` mode switch by index; `src/keybind.rs` `ContextMenu` action; `src/config.rs` mouse section (`hover_select`, `double_click_ms` default 400, `wheel_rows`, `wheel_grid_rows`) with KDL/rasi parsing; `wp_cursor_shape_manager_v1` optional; cursor shape on hit change.
- P2-C In-surface menu + inspect interaction (effort high; depends on P2-B): right-click menu in inspect with Copy, Open, Apply wallpaper, Favorite add/remove, Custom actions, Close/Cancel; keyboard navigation (Up/Down/Enter/Esc); click-outside dismiss; wheel zoom at cursor fit→8x, drag pan, double-click reset fit; HUD click toggle; all rendered in `ui_media.rs`.
- P2-D Tests + docs (effort low): unit tests for hit math and app selection/scroll; `examples/vptr.rs` extended scenarios if feasible; docs `architecture.md:87`, `COMPATIBILITY.md:236`, `getting-started.md:85`, `configuration.md` mouse keys.
Acceptance: existing pointer select behavior preserved or improved; no click behind preview selects a row; list/grid/inspect/ListSplit tested; tests/clippy; docs updated. Lead reviews diff and manually reasons through coordinate scaling/2x and mode switches.

### Phase 3 — RTL and Arabic (feature `rtl`)

Config: `[layout] direction = auto|ltr|rtl`, `text_align = auto|left|right|center` (KDL + rasi); default `auto`. Auto = mirror chrome from locale + per-string first-strong bidi. Left/Right movement in RTL is visual. Ellipsis trailing.

- P3-A Text engine (effort high; scope `src/text.rs`, `Cargo.toml`, `Cargo.lock`, `tests/fixtures/fonts/`, `src/entry.rs` only if needed): font chain primary → `font_fallback` config → system coverage (fontdb); `FontSet` with bytes/Face/fontdue font/Arabic capability; rustybuzz shaping for Arabic runs with per-(font,script,direction) plan cache; unicode-bidi visual runs for mixed LTR/RTL; whole Arabic word (base+marks) one font; per-glyph coverage fallback and tofu+warn if no font; glyph cache keyed by shaped glyph/cluster, not char; `draw_text` supports direction/alignment and keeps highlight positions mapping to byte offsets; no new deps in core; `rtl` feature gates rustybuzz/unicode-bidi (optional deps). Fixture font: repo-only OFL Arabic font under `tests/fixtures/fonts/` (not embedded, not packaged); tests skip if absent? Prefer committed fixture so CI runs them, but do not include in binary. Confirm license file included.
- P3-B Matcher normalization (effort high; scope `src/matcher.rs`, `src/cli.rs`, `src/app.rs` settings line only, `docs/COMPATIBILITY.md`): `-normalize-match` flag; Unicode fold: alef/hamza/madda/wasla → alef, alef maqsura ↔ ya, ta marbuta ↔ ha, strip tashkeel/tatweel; apply to entry text and query for fuzzy/prefix/exact; regex case is decided by lead in the dispatch (subagent makes no decision). Tests incl. Arabic pairs and Latin accented folds. Do not touch `src/text.rs`.
- P3-C Layout direction integration (effort high; scope `src/config.rs`, `src/kdl.rs`, `src/rasi.rs`, `src/ui.rs`, `src/ui_media.rs`, `src/app.rs`, `src/wayland.rs`, `src/main.rs`, `src/keybind.rs`, `docs/configuration.md`, `docs/themes.md`): direction/align config parse/validate/default; mirror prompt/input/tabs/markers/icons/badges/scrollbar/HUD/grid; Left/Right navigation visual in RTL (filebrowser parent logic preserved); mirror hit-testing (P2-A) accordingly; direction=rtl without `rtl` feature errors clearly at startup rather than silently mirroring.
Ordering: P3-A and P3-B start in parallel (disjoint files after lead freezes `app.rs` settings line); P3-C starts after P3-A reports its `FontSet`/draw_text API and after P2 mouse has landed (shares hit-testing and UI).
Acceptance: unit tests for bidi runs, Arabic shaping clusters, normalization, mirroring geometry; integration test with fixture font; core build (without rtl) stays <=6MB and has no new deps; full build <=10MB; docs updated; manual/visual check notes.

### Phase 4 — UX features A–H

Sequential waves to avoid write conflicts on the shared core (`app.rs`, `wayland.rs`, `main.rs`, `ui.rs`, `config.rs`). Each wave: high-effort implementer, low-effort tests/docs helper if useful, lead review + commit.

#### Wave 4.1 — Clipboard + history (P4-A)
- `src/clipboard.rs` (~150–250 LOC): self-re-exec `foto --clipboard-owner` helper using `ext_data_control_manager_v1` with `zwlr_data_control_manager_v1` fallback; helper exits when selection cancelled; no new deps (wayland-protocols already present).
- `KeyAction::Copy` / Ctrl+C; copy keeps window open and shows toast `App::status`; payload per mode: dmenu formatted output, browsers paths, drun/run command line, window title, ssh host.
- `src/history.rs`: `$XDG_STATE_HOME/foto/history.bin` magic `FOTOHIS1`, MRU (text, last_used, count), cap ~100; record at same funnel as frecency (main.rs run_dmenu and run()); new `history` mode default-on; opt-in empty-query recents (config key to be frozen by lead before dispatch).
- Scope: new files, `src/main.rs`, `src/wayland.rs`, `src/keybind.rs`, `src/app.rs`, `src/config.rs` (history section), `src/xdg.rs`, `docs/configuration.md`, `docs/COMPATIBILITY.md`.
Acceptance: unit tests for history round-trip/cap/corruption, payload generation; helper tested for build; copy path tested with fake socket/own compositor if possible; no hang when compositor lacks data-control (error/toast).

#### Wave 4.2 — Rofi/Fuzzel parity + combi (P4-B)
- Parity: `-selected-row`, `-hover-select`, `-auto-select`, `-mesg`, `-normalize-match` (if not already from P3-B), `--select`, `--filter`, `--placeholder`, `--counter`; document out-of-scope `-theme-str`, `-dump-theme`, `-dump-config`, `--dmenu0`, `--with-nth`, `--no-sort`.
- Combi: prefixes `dr >`, `run >`, `img >`, `win >`, `ssh >`, `files >`/`fb >` (case-insensitive, optional spaces; backslash escapes `>`); scope chip; cleared on mode switch; combi only; `[combi]` caps map, 0 = unlimited, applied before sort.
- Scope: `src/cli.rs`, `src/app.rs`, `src/matcher.rs`, `src/ui.rs`, `src/config.rs`, `src/main.rs`, `docs/COMPATIBILITY.md`, `docs/configuration.md`.
Acceptance: tests for every new flag (positive/negative), prefix parsing/escape/case, caps/sort order, selected-row/auto-select semantics; existing compat tests updated.

#### Wave 4.3 — Metadata + zoom/pan LOD and slideshow + favorites (P4-C)
- Metadata: HUD adds mtime (manual local formatter, no chrono), header-only dimensions; MediaInfo fields used consistently.
- Zoom/pan: transform current bucket, async re-decode higher bucket when zoom passes native resolution, debounced/capped, reset on selection; fit→8x; mouse zoom at cursor in inspect (P2-C); keyboard keys frozen by lead before dispatch.
- Slideshow: toggle action; `[images] slideshow_interval = 5s`; async wallpaper apply; stops on manual nav/accept/cancel; status indicator.
- Favorites overlay: `$XDG_STATE_HOME/foto/favorites` merged over config with add/remove tombstone; `favorite-add`/`favorite-remove` actions; star badge; `foto favorites` CLI v1 (list/add/remove, exact syntax in spec).
- Scope: `src/entry.rs`, `src/media/sources.rs`, `src/media/session.rs`, `src/media/scheduler.rs` (cancellation), `src/ui_media.rs`, `src/ui.rs`, `src/wayland.rs`, `src/app.rs`, `src/wallpaper.rs`, `src/config.rs`, `src/kdl.rs`, `src/rasi.rs`, `src/cli.rs`, `src/main.rs`, `docs/`.
Acceptance: metadata formatter tests; LOD bucket requests and debounce tests (scheduler mock); slideshow state machine tests; favorites merge/tombstone round-trip; CLI tests; no blocking apply on UI thread.

#### Wave 4.4 — Multi-select + window improvements (P4-D)
- Multi-select: Ctrl+Space, Shift+Enter, Ctrl+click, Shift+click; marker UI; Enter applies/opens all marked; `{paths}`/`{paths_nul}` placeholders; no delete/move v1; marks cleared on mode switch/cancel as before.
- Window: double-click activate; Delete/Ctrl+W close (wlr only, graceful ext-only); minimize action; MRU ordering; app icons from desktop entries; `app_id` badge; ext-only fallback works.
- Scope: `src/app.rs`, `src/wayland.rs`, `src/main.rs`, `src/ui.rs`, `src/keybind.rs`, `src/entry.rs`, `src/exec.rs` (placeholders), `src/drun.rs`, `src/config.rs`, `docs/`.
Acceptance: tests for marker toggling/navigation/placeholder expansion, window close/activate event paths, ext-only fallback; compat/CLI docs updated.

### Phase 5 — Final documentation, QA and release readiness
- P5-A Docs: update every doc affected by new flags/config/actions/features; ensure `config.example.toml`/`kdl` match parser; update COMPATIBILITY table, architecture, themes, wallpapers, scripting, development, README. Remove stale references to deleted assets/features.
- P5-B Full gate: `cargo fmt --check`; clippy both feature sets; tests both; release builds; size guards; bench numbers vs baseline; `scripts/test-install.sh`; shell syntax checks; `scripts/compat-smoke.py` only if compositor available (otherwise note).
- P5-C Final lead review of `git diff main...HEAD` and `git log`; confirm no subagent commits/leftovers; commit message summary; present plan + results to user.

## 5. Subagent brief template (the lead includes these in every dispatch)

```
Role: implementer for packet <ID>. Work on parent route, reasoning effort <low|high>.
Workspace: /mnt/Movies/Obs/Foto (git branch main, clean except prior reviewed packets).
Read: PLAN.md sections <...>, files <list>, and the task-specific spec below.
Write scope: ONLY <files>. Do not edit PLAN.md, do not run git commit/push/tag, do not revert others' changes.
Task: <spec with exact requirements, file:line hints, and acceptance tests>.
No design decisions: if the spec is ambiguous or you need to change a file outside write scope, stop and send_message to lead with the question and the exact line.
Deliverable: code changes + tests; run <commands>; report: files changed with line ranges, commands run and results, open questions, anything not done.
```

Every subagent result is reviewed by the lead: read the diff, spot-check code and tests, run the gate, then either send fixes or accept. Only the lead commits.

## 6. Risk register

- **RTL text engine + 6 MB core budget**: rustybuzz/unicode-bidi may push core over. Mitigation: feature-gate `rtl` (core build excludes deps), measure; full <=10 MB; if core >6 MB, lead reports re-baseline to user before raising the gate (Q10).
- **Font availability in CI**: no system fonts on ubuntu-latest; use committed OFL fixture under tests/fixtures/fonts for tests; skip glyph tests gracefully when fixture absent; do not embed Arabic font.
- **Mouse/layout duplication**: must land P2-A hit-test module before P2-B/C; otherwise clicks diverge from rendering. Enforce one geometry source and tests.
- **Write conflicts on shared files**: `app.rs`, `wayland.rs`, `main.rs`, `ui.rs`, `config.rs` are touched by many packets. Waves are sequential; lead sequences packets and verifies each diff before dispatching the next.
- **Model routing limitation**: subagents cannot use muse/hy routes; all run on parent deepseek route. Use low effort for mechanical work, high for complex; lead owns decisions. This deviates from user requested routing only because host policy rejects those routes; report this in final answer.
- **Rasi/KDL cache compatibility**: new config fields must default cleanly; rasi cache validation must not serve stale Layout; bump cache magic if needed.
- **Installer/supply-chain edits**: test scripts with fake tools (`scripts/test-install.sh`), no network in CI; ensure dry-run remains deterministic.
- **Existing latent bug**: list fallback in `pointer_select_row` selects rows when grid_columns == None (inspect/ListSplit). Fix in P2-B with regression test.
- **Performance measurement noise**: pin to same host/session; median/p95; do not land optimizations within noise; store baseline.
- **Transient script test flake (root cause found 20:20)**: `script::tests::failing_script_reports_stderr` / `oversized_script_output_is_killed_and_reported` intermittently fail under parallel `--features full` runs with `cannot start script: Text file busy (os error 26)` (src/script.rs:353 / :368). Cause: write_script writes + chmods the script then immediately executes it while another test-run thread/process can still hold the file open for write (ETXTBSY), classic test race in `script::tests` helper. Passes isolated and in 7/8 clean HEAD worktree runs. Fixed in P4-D hardening: `script.rs` retries spawn on ETXTBSY up to 10 times with 10 ms backoff; not a product bug.

## 7. Decision log and open questions

Resolved (Q1–Q32, m00074/m00179/m00180): key points:
- Keep docs/screenshots, remove desktop/logo/dist/BRAND/niri; no fallback dist path.
- History mode default-on, recents opt-in; favorites overlay + tombstone; slideshow stops on manual nav; CLI v1.
- RTL/Arabic behind `rtl`; full includes `rtl`; core excludes new deps.
- Mouse: click select, second-click-in-400ms accepts, hover default, -hover-select opt-in, wheel viewport scroll, draggable scrollbars, clickable tabs, cursor shape, in-surface context menu.
- Acceptance numbers Q28 (above).
Open until each packet spec is frozen by lead:
- Exact config key names for `[mouse]`, `[history]`, `[combi]`, `[images]` slideshow/favorites CLI syntax, keybind action names.
- Whether `-normalize-match` affects regex (P3-B spec).
- Whether `rust-version` in Cargo.toml is added (P1-B).
- Full-build size guard exact number 10,000,000 (confirm after build).

### Phase 4 design answers frozen by lead (17:52)

P4-A (target/briefs/p4a-design.md): Q1–Q15 accepted as recommended (payload text; recents bias +10_000; recents modes Drun/Run/Ssh/Images/Filebrowser/Combi/Window; history honors --index/--accept-nth; dedupe by text; 2.5s toast owned by P4-A via App::status; P2-C CopyPath calls Runtime::copy_text_to_clipboard once wired; wlr min(2); precheck + 500 ms grace; no SIGTERM handler; terminal wrapper excluded from command line; History in default Tab cycle before Script; no-compositor smoke only; recents not re-applied after Navigate; --show history --dmenu rejected). Implement after P3-C.

P4-B (target/briefs/p4b-design.md): Q1–Q13 accepted as recommended (auto-select idempotent invariant; combi+window zero entries documented known limitation; derived scope chip; duplicate caps error; placeholder allowed in password mode; verify P2-C toast/status placement at go). Implement after P3-C.

P4-C (target/briefs/p4c-design.md) Q1–Q13 decisions:
1. Plain `s` falls through to type-to-filter in list/grid; slideshow starts only in inspect unless remapped to a modified chord.
2. favorite-add/remove work on the selected image everywhere, including inspect (stay in inspect).
3. Slideshow skips non-image/directory rows up to one full cycle; timer continues, no wallpaper applied when none.
4. P4-A lands before P4-C; slideshow errors go through App::status (fallback eprintln when absent).
5. New module `src/favorites.rs` approved (+1 mod in lib.rs).
6. Implement P4-C after P2-C + P3-C + P4-A + P4-B; design frozen now.
7. Example configs (config.example.toml/kdl) and README/architecture notes are IN P4-C scope (one line each).
8. Overlay caps: MAX_ENTRIES 1024 per list, path <= 4096 bytes, file bounded read 8 MiB; synchronous save on explicit user action only.
9. Startup merges overlay into effective favorites and passes them to the images source.
10. Star badge uses `★` via the text engine (fallback ASCII `*` if manual check shows miss).
11. Slideshow stops while the context menu is open (P4-C owns poll_slideshow guard `app.menu.is_some()`); P2-C needs no hook.
12. P2-C appends the HUD zoom pct after info_line in the HUD caller; P4-C adds the `with_mtime` parameter and slideshow indicator.
13. Accepted (recompute/only_match note).

P4-D (target/briefs/p4d-design.md) Q1–Q12 accepted as recommended: Q1 modifiers without --multi-select select/no-op; Q2 {paths_nul} argv-only one-arg-per-path, shell template errors, no NUL stdout flag; Q3 attempt-all then first error; Q4 no mixed-mode batch (documented); Q5 win> in Combi stays empty (documented limitation); Q6 in-process MRU v1; Q7 drun cache FOTODRUN3 rescan accepted; Q8 no delete/move; Q9 Ctrl+W/Delete only in window mode; Q10 clear mark_anchor on rebuild_rows when rows changed; Q11 marks restored by window key, closed marked rows dropped; Q12 keep Entry.info+extra. Implement after P4-C.

## 8. Progress tracker

| Packet | Owner | Status | Notes |
|---|---|---|---|
| P0 baseline | lead | done | target/bench-baseline.md, PLAN.md §2 |
| P1-A docs/typos | subagent (low) | done, reviewed | src/cli.rs HELP, docs/COMPATIBILITY.md, docs/scripting.md |
| P1-B removals/packaging/installer | subagent (high) | done, reviewed | deleted desktop/logo/BRAND/dist/contrib; pins verified live |
| P1-C security | subagent (high) | done, reviewed | 12 fixes + tests; core 4,779,104 B; 195/218 tests; clippy clean |
| P1-D1 bench harness | subagent (low) | done, reviewed | examples/bench.rs, scripts/bench.sh |
| P1-D2 perf fixes | subagent (high) | done, reviewed | matcher/app lowercase cache + cached panel background; filter 1.903→0.72-0.755 ms med, filter+redraw 2.493→0.82-0.86 ms, render 12.90→11.09-11.22 ms, total 13.58→11.73-11.84; core 4,775,696 B; full 7,873,280 B; committed 9af947b |
| P1-E guards | subagent (low) | done, reviewed | scripts/ci.sh core 6MB + full 10MB gates |
| P2-A hit module | lead (took over after p2a-hit2 402) | done, reviewed | src/hit.rs (1300+ lines, 16 tests) + shared FrameLayout/grid/inspect geometry; ui.rs/ui_media.rs refactored; 14 golden render hashes unchanged; parity/hit regression tests added; gate green (fmt, clippy default+full, 234+1 default / 262+1 full tests, core 4,779,808 B) |
| P2-B pointer integration | subagent (high, p2b-pointer) | done, reviewed | src/pointer.rs (26 tests), wayland/app/config/kdl/keybind/main/ui/ui_media, config examples; hover, double-click accept with selectable guard, wheel viewport scroll, scrollbar drag, tabs, cursor shapes; [mouse] config; gate green (fmt, clippy default+full, 262/290 tests, core 4,817,840 B); committed 1801064 |
| P2-C menu/inspect | subagent (high, p2c-menu) | done, reviewed, committed | 292 lib + 320 full tests, core 4,844,512 B; inspect menu/zoom/pan; golden hashes unchanged |
| P2-D tests/docs | subagent (low, p2d-docs) + lead | done, reviewed, committed | docs updated incl. inspect zoom/pan/menu; P2-C tests included |
| P3-A text engine | subagent (high, p3a-text) | done, reviewed | FontSet + draw_text_styled + bidi/rustybuzz shaping + system coverage; 229/234/257 tests; core 4,775,696 B, full 7,873,280 B; committed 9af947b |
| P3-B normalization | subagent (high) | done, reviewed | matcher/cli/app/main/docs; fold mapping reviewed; committed 9af947b |
| P3-C layout direction | subagent (high, p3c-layout) | done, committed 8824d42 | target/briefs/p3c-design.md; gate green: fmt/clippy (default/rtl/full), tests 305/311/336, core 4,862,752 B, full 7,963,416 B; live RTL images-mode smoke verified (grid mirrored, HUD RTL) |
| P4-A clipboard/history | subagent (high, p4a-design) | done — committed ff908d9 (lead gate + live smokes: ctrl+c/toast, history mode, dmenu record) | target/briefs/p4a-design.md; src/clipboard.rs, src/history.rs, tests/clipboard_helper.rs |
| P4-B parity/combi | subagent (high, p4b-design) | done, reviewed, committed bfc9039 | 14 files +2109/-100; fmt/clippy both clean; tests 366+5+3 default / 398+5+3 full (1 transient flake in script oversized test, passes isolated); core 5,065,128 B, full 8,165,040 B; lead reviewed app/cli/config/hit/kdl/main/matcher/ui + docs/SMOKE |
| P4-C metadata/zoom/slideshow/favorites | subagent (high, p4c-design4) | done, reviewed, committed 20016ae | target/briefs/p4c-design.md (416 lines) + target/briefs/p4c-impl-adjustments.md (17 points); lead froze Q1–Q13 in §7 |
| P4-D multi-select/window | subagent (high, p4d-design2) | done, reviewed, committed d060f7a | target/briefs/p4d-design.md; lead froze Q1–Q12 in §7; multi-select (Ctrl+Space/Shift+Enter/Ctrl+click/Shift+click, ✓ markers, {paths}/{paths_nul}, row-order batch, attempt-all/first-error), window actions (Delete/Ctrl+W close wlr-only, Ctrl+M minimize, MRU, app icons, app_id badge, ext-only fallback), drun FOTODRUN3 cache + StartupWMClass; hardening in same commit (font_size <= 200, drun/basio/clipboard/util/script/stdin bounds, KDL validation, shell placeholder single-pass, font_fallback bounded read); gate green: fmt, clippy default+full, tests 454+7+3 default / 490+7+3 full, core 5,145,832 B, full 8,245,136 B; bench filter 0.717 ms / filter+redraw 0.807 ms / full render total 11.57 ms |
| P5 final docs/QA | lead | done | docs audit fixes applied (README, getting-started, wallpapers, architecture, configuration, COMPATIBILITY, development, PACKAGING, config examples); final CI_EXIT=0 on d060f7a; compat-smoke fixed to 47/47 on a live Wayland session; bench recorded target/bench-final.json |
| Release 0.3.0 | lead | done | docs updated (documentation-writer), version 0.3.0 in Cargo.toml/Cargo.lock/install.sh/PKGBUILD/nix, install.sh pinned to SHA256SUMS, assets rebuilt, tag v0.3.0 and GitHub release published |

Last updated: 2027-01-02 00:15 (lead). Release 0.3.0 shipped.
