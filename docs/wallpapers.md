# Wallpapers

`foto` sets wallpapers either directly, from `foto wallpaper PATH`, or from the image browser when you press `Enter` on an image in `images` or `wallpaper` mode. This guide covers the ways to apply a wallpaper, the supported backends, and the safety rules used when replacing a running wallpaper process.

## Three ways to apply a wallpaper

```sh
# 1. Apply one file immediately (no window opens)
foto wallpaper ~/Pictures/Wallpapers/forest.png

# 2. Open the picker on a file, a folder, or stdin
foto wallpaper ~/Pictures/Wallpapers
foto wallpaper
foto images ~/Pictures/Wallpapers

# 3. Use the image browser from a keybinding
foto --show images
```

- **Direct:** `foto wallpaper PATH` applies `PATH` directly when it is the only path and is not `-` and not a directory. `foto` exits 0 on success; on failure it prints the adapter error to stderr and exits 1. No window is opened, so there is **no focused Wayland output**: `{output}` and backends that need `-o` require `[wallpaper] output` to be set. If a template or backend needs `{output}` and neither an output nor `[wallpaper] output` exists, the action fails with an error before running the command.
- **Picker:** `foto wallpaper` with no path, a directory, multiple paths, or `-` (read paths from stdin), as well as `--show wallpaper` and `default_mode = "wallpaper"`, opens the image browser. `Enter` on an image in `images`/`wallpaper` (or in the `--image-preview` / `images -` pipelines) applies it and exits 0. Directories are scanned according to `[images] recursive` / `max_depth`; hidden files are skipped.
- **File browser:** `Enter` on a file in `filebrowser` opens it with `xdg-open` instead; it does not set a wallpaper.

A `foto wallpaper FILE` run still loads your config and any configured `theme_rasi` before applying, and `--config` and `[wallpaper]` settings apply. CLI layout/theme flags do not affect a direct apply. If `FILE` is not a readable file, the action fails with a message like `wallpaper image is not a readable file`.

## Slideshow

In `images`/`wallpaper` (and `filebrowser` when an image is selected), press `s` to toggle a wallpaper slideshow. Every `[images] slideshow_interval` (default 5 s; integer seconds or a duration such as `"5s"`/`"500ms"`, clamped to 500 ms–3600 s) the selection advances to the next selectable row, wrapping at the end, and the selected image is applied through the configured `[wallpaper]` backend or `command` — the same path as `Enter`, on a detached worker thread so the UI never blocks. Non-image rows (for example directories) can be selected by the advance but no wallpaper is applied for that tick. A new wallpaper is not started while the previous apply is still running; the next tick retries after it finishes.

Manual navigation, `Enter`, `Escape`, a mode switch, typing in the query, or a pointer selection stops the slideshow. When active, the HUD and preview metadata strip show `slideshow`. Start/stop does not depend on zoom/pan or HUD toggling. In inspect, `s` toggles it only while an image is selected; the default `s` binding is ignored outside inspect so it types normally in the query, and a modified remapping dispatches the action.

## Backends

Select a backend with `[wallpaper] backend`. A `[wallpaper] command` template, when set, takes precedence over the backend.

```toml
[wallpaper]
backend = "wally"          # auto | awww | swww | swaybg | wally | hyprpaper | wbg | mpvpaper | custom
mode = "fill"
wait_ms = 120
```

| Backend | Command | Lifecycle | Notes |
| --- | --- | --- | --- |
| `auto` | probes running processes and sockets | whichever backend is selected | Priority below. Errors if nothing is detected. |
| `awww` | `awww img PATH [options]` (falls back to `swww` if `awww` is absent) | daemon-managed | Transitions and `outputs` supported. `foto` waits for the command and reports failure. |
| `swww` | `swww img PATH [options]` (falls back to `awww` if `swww` is absent) | daemon-managed | Same options as `awww`. |
| `swaybg` | `swaybg -i PATH -m MODE [-o OUTPUT] [-c COLOR]` | spawn-and-replace | Long-running process; replaced by `foto`. |
| `wally` | `wally [-o OUTPUT] -i PATH -m MODE [-b COLOR]` | spawn-and-replace | Rust `swaybg`-style setter; output flag comes first. |
| `hyprpaper` | `hyprctl hyprpaper ...` | IPC | `reload` and `compat` request styles with automatic fallback for hyprpaper ≥ 0.8. |
| `wbg` | `wbg [-o OUTPUT] <wbg_args...> PATH` | spawn-and-replace | Extra options via `wbg_args`; placeholders expand. |
| `mpvpaper` | `mpvpaper <mpvpaper_args...> OUTPUT PATH` | spawn-and-replace | `OUTPUT` is the focused/configured output or `all`; options via `mpvpaper_args`. |
| `custom` | `[wallpaper] command` | detached / daemon-managed by your command | Shell string or argv list; see placeholders. |

### Auto-detection

`auto` scans `/proc` for actual program identities (kernel `comm`, `argv[0]` basename, or an `sh`/`bash` interpreter script) and checks `$XDG_RUNTIME_DIR` and `/tmp` for `awww`/`swww` daemon sockets. The first match wins:

1. `awww-daemon` (or an `awww` socket)
2. `swww-daemon` (or a `swww` socket)
3. `hyprpaper`
4. `wally`
5. `swaybg`
6. `wbg`
7. `mpvpaper`

`wally`, `swaybg`, `wbg`, and `mpvpaper` are long-running programs, so `auto` detects them only while an instance is running. If none is running, set `backend` explicitly or use a `command`. With no match the error is:

```text
no supported wallpaper daemon detected (looked for awww/swww-daemon, hyprpaper, wally, swaybg, wbg, mpvpaper); set [wallpaper] backend explicitly or configure [wallpaper] command
```

### awww / swww

`backend = "awww"` prefers the `awww` executable and falls back to `swww`; `backend = "swww"` prefers `swww` and falls back to `awww`. The command is run synchronously so its exit status can be reported; on failure the adapter's stderr (or stdout) is included in the error. Options map directly:

```toml
[wallpaper]
backend = "awww"
transition_type = "grow"
transition_step = 90
transition_fps = 60
transition_duration = 0.6
transition_bezier = ".43,1.19,1,.4"
resize_mode = "crop"
outputs = ["DP-1", "HDMI-A-1"]   # passed as --outputs DP-1,HDMI-A-1
```

### swaybg and wally

Both are single long-running binaries. `foto` starts the replacement in its own session, waits `wait_ms` (default 120 ms), then sends `SIGTERM` to older matching instances and waits up to 400 ms for them to exit. `[wallpaper] mode` is `fill`, `fit`, `stretch`, `center`, or `tile`.

- `swaybg`: `-i PATH -m MODE [-o OUTPUT] [-c COLOR]`.
- `wally`: `-o OUTPUT -i PATH -m MODE [-b COLOR]`. `[wallpaper] color` is passed as `-b` (the padding/background color for `fit`/`center`); wally's `-c` would replace the image with a solid color, so it is not used.

Wally is detected before swaybg in `auto` mode. Because wally is a foreground process, `auto` only sees it when an instance is already running: either start it at login, or set `backend = "wally"` so `foto` starts/replaces it itself.

### hyprpaper

`foto` drives hyprpaper through `hyprctl`. Two request styles are available:

- `hyprpaper_mode = "reload"` (default): runs `hyprctl hyprpaper reload ,PATH`. If hyprpaper rejects that request (hyprpaper ≥ 0.8), `foto` retries with `hyprctl hyprpaper wallpaper ,PATH`, which applies to all outputs.
- `hyprpaper_mode = "compat"`: runs `hyprctl hyprpaper preload PATH` then `hyprctl hyprpaper wallpaper OUTPUT,PATH` (with an empty output when no output is focused), and unloads the previously applied path recorded in `$XDG_STATE_HOME/foto/hyprpaper-wallpaper`. If `preload` fails (hyprpaper ≥ 0.8 removed it), `foto` uses `hyprctl hyprpaper wallpaper ,PATH` directly and records the path.

If both the legacy and the ≥ 0.8 requests fail, the error reports the failure of the newer request.

### wbg and mpvpaper

- `wbg`: `-o OUTPUT` is added when an output is known, then `wbg_args` (with placeholder expansion), then the image path.
- `mpvpaper`: `mpvpaper_args` (placeholder expansion) come first, then the output (focused/configured output, or `all`), then the image path.

Both use the spawn-and-replace lifecycle and match output arguments when terminating older instances. For `mpvpaper`, a process matches an output target when any argument is `all` or contains the target in a comma-separated list.

### Custom commands and placeholders

Set `[wallpaper] command` to take full control. A string runs through `sh -c`; an argv list is executed directly (no shell). `backend = "custom"` requires a command.

```toml
[wallpaper]
command = "awww img {path} --transition-type grow --transition-duration 0.5"

# or as an argv list (no shell quoting; each item is one argument):
# command = ["swaybg", "-i", "{raw_path}", "-m", "fill", "-o", "{output}"]

# or route through a helper script:
# command = "$HOME/.local/bin/apply-wallpaper {path}"
```

| Placeholder | Value | Shell template | Argv template |
| --- | --- | --- | --- |
| `{path}` | Canonical absolute path of the image | Shell-quoted | Raw path |
| `{raw_path}` | Canonical absolute path | Raw (not quoted) | Raw path |
| `{filename}` | File name | Shell-quoted | Raw |
| `{dir}` | Parent directory | Shell-quoted | Raw |
| `{output}` | `[wallpaper] output`, else the focused Wayland output | Shell-quoted | Raw |
| `{width}`, `{height}` | Natural image dimensions, read from the image header | Numbers | Numbers |
| `{paths}` | Every marked path in row order (multi-select); with no marks, the selected path | Shell-quoted list | One argument per path when the whole argument is `{paths}` |
| `{paths_nul}` | Every marked path in row order (multi-select); with no marks, the selected path | Error: use `{paths}` or an argv list | One argument per path when the whole argument is `{paths_nul}` |

- If a template uses `{output}` and no output is known, the action fails with an error instead of substituting an empty value. Set `[wallpaper] output`, or apply from the browser on an output where the pointer/focus has entered the window.
- If a template uses `{width}` or `{height}` and the dimensions cannot be read, the action fails with the decoder error.
- Shell templates are not escaped beyond the placeholder substitution; if you need the raw path inside quotes, use `{raw_path}` carefully or prefer argv templates.
- Custom commands are started detached in their own session; `foto` does not wait for them and reports only a spawn/expansion error. Exit status cannot be observed for shell templates, so choose a daemon front-end such as `awww img` if you want failures reported.

`[custom]` action slots use the same placeholders and expansion rules; they run for the selected entry without setting a wallpaper. With `--multi-select` and marked rows, `images`/`filebrowser` custom actions receive the marked paths in row order through `{paths}`/`{paths_nul}` (directories are skipped unless they are the only marked item); `{path}`, `{filename}`, `{dir}`, `{width}`, and `{height}` keep describing the first marked path.

- `{paths_nul}` in a shell template is an error (`placeholder {paths_nul} cannot be represented in a shell command; use {paths} or an argv list`).
- In argv templates, `{paths}` and `{paths_nul}` must be a whole argument; embedding either in a longer argument is an error (`placeholder {paths}/{paths_nul} must be a whole argv argument`).

## Focused output and output targeting

When applying from the browser, `foto` passes the name of the output under the pointer (or the configured `[layout] output`). `[wallpaper] output` overrides both for placeholders and for backend `-o` flags. `[wallpaper] outputs` is a separate list used only for `awww`/`swww` `--outputs`.

If multiple outputs exist and the pointer has not entered the window, the focused output can be unknown; set `[wallpaper] output` for deterministic targeting. Direct `foto wallpaper FILE` has no window, so use `[wallpaper] output` when a command needs `{output}`.

## Spawn-and-replace safety

Long-running backends (`swaybg`, `wally`, `wbg`, `mpvpaper`) must replace the previous instance without touching unrelated programs. `foto`:

1. Starts the new process detached in its own session (`setsid`) and remembers its PID.
2. Waits `wait_ms` (default 120 ms; at most 5000 ms) so the new instance can map its surface.
3. Scans `/proc` and sends `SIGTERM` only to processes that **all** pass:
   - **Same Wayland session:** if `WAYLAND_DISPLAY` is set, the process environment must have the same value; `XDG_RUNTIME_DIR` must also match when both are known.
   - **Actual program:** the kernel `comm` equals the backend name, or the basename of `argv[0]` equals it, or it is an `sh`/`bash` interpreter invocation whose script (`argv[1]`) has that basename (this keeps test shims working). A process that merely mentions the name in an argument — such as `man swaybg` or `ssh host wbg` — is **not** matched.
   - **Output match:** for processes with `-o` / `--output` / `-oVALUE`, an output list containing the target or `all`; processes without an output flag match (they cover all outputs). `mpvpaper` uses its `OUTPUT` argument or `all`.
   - The new PID and `foto`'s own PID are excluded.
4. Waits up to 400 ms for terminated processes to exit.

Failures to spawn or expand the command are reported with a non-zero exit; `foto` does not silently fall back to another backend. A failure of the legacy `hyprpaper` path is the only place a fallback request is attempted.

## Compositor startup snippets

`foto` is single-shot: it sets a wallpaper and exits. The wallpaper backend itself must be started by your compositor session if it is a daemon (`awww`/`swww`) or if `auto` should detect a long-running setter. The snippets below keep a wally instance running at login; adapt the binary/path to your setup.

**Sway**

```sway
bindsym $mod+d exec foto
bindsym $mod+Shift+d exec foto --show images
bindsym $mod+Shift+w exec foto wallpaper ~/Pictures/Wallpapers
exec_always --no-startup-id wally -i ~/Pictures/wallpaper.png
```

**Hyprland**

```ini
bind = SUPER, D, exec, foto
bind = SUPER SHIFT, D, exec, foto --show images
bind = SUPER SHIFT, W, exec, foto wallpaper ~/Pictures/Wallpapers
exec-once = wally -i ~/Pictures/wallpaper.png
```

**Niri**

```kdl
binds {
    Mod+D { spawn "foto"; }
    Mod+Shift+D { spawn "foto" "--show" "images"; }
    Mod+Shift+W { spawn "foto" "wallpaper" "/home/me/Pictures/Wallpapers"; }
}
spawn-at-startup "wally" "-i" "/home/me/Pictures/wallpaper.png"
```

**River (0.2.x)**

```sh
riverctl map normal Super D spawn foto
riverctl map normal Super+Shift D spawn foto --show images
riverctl map normal Super+Shift W spawn foto wallpaper ~/Pictures/Wallpapers
wally -i ~/Pictures/wallpaper.png &
```

**Labwc**

```xml
<keybind key="A-d"><action name="Execute" command="foto"/></keybind>
<keybind key="A-S-d"><action name="Execute" command="foto --show images"/></keybind>
<keybind key="A-S-w"><action name="Execute" command="foto wallpaper ~/Pictures/Wallpapers"/></keybind>
```

For a daemon backend, start the daemon instead, for example `swww-daemon` or `awww-daemon`, and let `auto` (or an explicit `backend = "awww"`) find it. `mpvpaper` is commonly run as a long-lived service; `foto` can replace it when it already matches the program/output rules.

## Examples

**Apply wallpapers with swaybg and a dark padding color on a fit image**

```toml
[wallpaper]
backend = "swaybg"
mode = "fit"
color = "1e1e2e"
wait_ms = 150
```

**Use wally with a transition-friendly crop**

```toml
[wallpaper]
backend = "wally"
mode = "fill"
wait_ms = 120
```

**Set a solid background via a custom command**

```toml
[wallpaper]
command = "swaybg -i {path} -m fill -o {output}"
output = "DP-1"
```

**Use aww with a specific transition on all outputs**

```toml
[wallpaper]
backend = "awww"
transition_type = "grow"
transition_step = 90
transition_fps = 60
transition_duration = 0.6
resize_mode = "crop"
outputs = ["DP-1", "HDMI-A-1"]
```

## Troubleshooting

| Symptom | Cause and fix |
| --- | --- |
| `no supported wallpaper daemon detected` | Nothing in the `auto` list is running. Start your daemon/setter, or set `backend` explicitly, or configure `command`. |
| `no executable found in PATH` | The selected backend binary is missing. Install it, or use a different backend/command. |
| `wallpaper image is not a readable file` | The direct path is missing, is a directory, or is unreadable. Direct apply requires a file; directories open the picker. |
| `{output} requires a focused Wayland output` | No output was detected (direct apply, or pointer not over the window on a multi-output setup). Set `[wallpaper] output`. |
| `{width}/{height} requires readable image dimensions` | The image header could not be decoded (unsupported or corrupt file). Check the format support in [the compatibility reference](COMPATIBILITY.md#image-formats). |
| `hyprpaper failed with both ...` | Both request styles failed; check `hyprctl hyprpaper listloaded` and the hyprpaper version. |
| Old wallpaper process remains | The old process may belong to another Wayland session/output or have a different program identity. Check the same-session and output rules above; `foto` will not kill an unrelated process. |
| `foto wallpaper FILE` exits non-zero and prints the adapter error | The backend command failed or the image could not be read. The message includes the adapter's stderr when available. |
