# Scripting and protocols

`foto` fits into three kinds of scripts:

- **stdin dmenu** — replace `rofi -dmenu` or `fuzzel --dmenu` with `foto --dmenu`.
- **script mode** (`modi`) — drive the list from an external program with the Rofi script protocol.
- **custom actions** — bind a key in the image/file browser to a command.

The dmenu, script, and custom-action protocols are documented here. For the flag matrix and what is intentionally not supported, see the [compatibility reference](COMPATIBILITY.md).

## dmenu mode

```sh
printf 'alpha\nbeta\ngamma\n' | foto --dmenu --prompt 'Pick one'
```

Invoke it as `foto --dmenu` or `foto -dmenu`. The selected row is written to stdout; `Escape` exits with status 1 and prints nothing. Both Rofi single-dash flags and Fuzzel double-dash flags are accepted (see [Flags](COMPATIBILITY.md#flags)).

### Standard input

Lines are read from stdin on a background thread and added to the list as they arrive, so a slow producer shows its first rows immediately. An unterminated final line is still a row. `\r\n` is accepted.

A row is `display text` optionally followed by NUL-separated metadata records, each written as `key\x1fvalue`:

| Record | Meaning |
| --- | --- |
| `\0icon\x1f<name>` | Icon-theme icon name resolved at runtime. |
| `\0info\x1f<text>` | Opaque value; returned in the info field for protocol consumers (not printed by dmenu). |
| `\0meta\x1f<text>` | Extra searchable keywords, matched without highlighting. Multiple `meta` records are joined with spaces. |
| `\0nonselectable\x1ftrue` | Row is shown but skipped by navigation and acceptance. |

Unknown metadata keys are ignored. Example row:

```text
Launch Firefox\0icon\x1ffirefox\0info\x1fweb\0meta\x1fbrowser internet
```

### Control headers

A line that starts with a NUL byte is a header, not a row. Headers use the same `key\x1fvalue` form and are folded into the current input batch. Header lines never create empty rows and do not advance source indexes.

| Header | Effect |
| --- | --- |
| `\0prompt\x1fText` | Set or replace the prompt label. |
| `\0no-custom\x1ftrue` | Same as `--only-match`: Enter requires an actual matching row. |

Unknown headers are ignored in dmenu mode. A header can arrive before, between, or after rows:

```sh
printf '\000prompt\037Choose a project\n\000no-custom\037true\nalpha\nbeta\ngamma\n' | foto --dmenu
```

Headers and rows may also have `\r\n` line endings.

### What is printed

| Flags | Output |
| --- | --- |
| (none) | The selected row's display text, without metadata. |
| `--index`, `-index`, `--format i`, `-format i` | The selected row's 0-based source index. Custom input has no row, so its text is printed instead. |
| `--format s`, `-format s` | Display text (the default). If both index and format are given, the last one wins. |
| `--accept-nth N` | The N-th whitespace-separated field of the display text (1-based); an empty line is printed when the field is missing. This takes precedence over `--index`. |

`--multi-select` enables marking. `Shift+Enter` (the `accept-terminal` action) and `Ctrl+Space` (the `toggle-mark` action) toggle a mark on the current row and move down; `Ctrl+click` toggles a row's mark, and `Shift+click` marks the range from the anchor row (pointer input). `Enter` prints all marked rows, one per line, in current row order; `--index` and `--accept-nth` apply to each printed row. If no rows are marked, `Enter` behaves like a normal single selection. Marked rows ignore nonselectable entries. Without `--multi-select`, `Ctrl+Space` does nothing, `Shift+Enter` behaves like `Enter`, and modifier clicks only select the row.

When no selectable row is selected — the query matches nothing, or it matches only `nonselectable` rows — and the query is non-empty, pressing `Enter` accepts the typed text as custom input (exit status 0, printed to stdout). `--only-match` / `-no-custom` (or a `no-custom` header) disables this; in that case `Enter` does nothing. A non-empty query with a selectable matching row accepts the selected row, not the query. `--index` falls back to the typed text for custom input; `--accept-nth` still applies.

Other flags:

- `--password` / `-password` masks typed query characters on screen.
- `--ignore-case` / `-i` forces case-insensitive matching for the run (overrides `[matching] case`).
- `--prompt TEXT` / `-p TEXT` sets the prompt; a `prompt` header can replace it later.
- Layout flags (`--lines`, `--width`, `--anchor`) and `--config` work as in other modes; `[modes.dmenu]` overrides the layout for dmenu.

### Exit status and errors

- Accept or custom input: status 0.
- `Escape`: status 1, no output.
- A `custom-N` action key (`[keybindings]`): exits with status `10 + N` (see [Custom actions](#custom-actions)).
- Unreadable stdin or output errors: a message on stderr and exit status 1.

### Image pipelines

`--image-preview` (or `-image-preview`) treats stdin as newline-delimited image paths instead of text rows and opens the image browser with those images. Combining it with `--dmenu` still opens the browser. This is the Rofi `-image-preview` drop-in:

```sh
printf '%s\n' ~/Pictures/A.png ~/Pictures/B.png | foto --dmenu --image-preview
```

The equivalent subcommand forms are `foto images -` and `foto wallpaper -`. The stdin list is capped at 64 MiB; a larger stream is rejected with an error on stderr and exit status 1. Each path is checked and unsupported or missing files are skipped. In the browser, `Enter` on an image applies it with the configured wallpaper action. Paths passed as arguments work the same way (`foto images DIR`), and `foto wallpaper FILE` with a single file applies it immediately without opening a window.

## Script mode (`modi`)

Script mode runs an external program to produce the list and react to selection and custom input. Configure it in your foto config:

```toml
[script]
command = ["/home/me/.local/share/foto/modi-demo.sh", "--demo"]
prompt = "Demo"
```

`command` can also be a shell string, which runs through `sh -c` (so `~` and environment variables expand):

```toml
[script]
command = "~/.local/share/foto/modi-demo.sh"
```

Start it with `foto --show script`, as `default_mode = "script"`, or by switching to `script` with `Tab` when a command is configured. A sample implementation is [scripts/modi-demo.sh](../scripts/modi-demo.sh).

### Invocation model

`foto` runs the command once per callback and waits for it to exit. It is not a long-running Rofi `modi` process: the program should read its environment, print its stdout, and exit. Only one invocation runs at a time. While one is running:

- a selection change is not sent immediately; selection callbacks are suppressed during the invocation and the current selection is re-checked once the result has been applied,
- pressing `Enter` for custom input is dropped (the key does nothing), so the user can retry after the callback finishes.

Each invocation reads:

- the callback in `ROFI_RETV` (see below),
- `ROFI_INFO` for selection callbacks,
- `ROFI_INPUT` and the custom input argument for custom-input callbacks,
- `ROFI_DATA` for state stored from earlier responses.

The program's stdin is `/dev/null`. Stdout is parsed as rows and headers; stderr is captured and included in the error message if the process exits non-zero.

### Callbacks and environment variables

| `ROFI_RETV` | When | `ROFI_INFO` | `ROFI_INPUT` / custom input | `ROFI_DATA` |
| --- | --- | --- | --- | --- |
| `0` | Initial launch | unset | unset | unset (nothing stored yet) |
| `1` | The selected row's `info` value changed | The selected row's `info` | unset | Stored data, if any |
| `2` | `Enter` was pressed with a non-empty query that matches no row and custom input is allowed | unset (no row is selected) | The typed query | Stored data, if any |

Every variable has a `FOTO_` alias with the same value: `FOTO_RETV`, `FOTO_INFO`, `FOTO_INPUT`, `FOTO_DATA`. Before each invocation all eight variables are removed from the environment: `ROFI_RETV`, `FOTO_RETV`, `ROFI_INFO`, `FOTO_INFO`, `ROFI_INPUT`, `FOTO_INPUT`, `ROFI_DATA`, and `FOTO_DATA`, so inherited or stale values never leak between calls. A variable is present only in the cases in the table; `ROFI_DATA`/`FOTO_DATA` is present only after the script has returned a `data` header, and `ROFI_INPUT`/`FOTO_INPUT` only on callback 2.

`ROFI_RETV=1` fires when the selected row's `info` changes, including the initial selection once the first rows are loaded. Moving between rows without `info` does not invoke the callback; moving from a row with `info` to one without resets the selection callback state, and moving to a row with `info` triggers it again.

#### Custom-input argument placement

On callback 2, the typed query is always available as `ROFI_INPUT` and `FOTO_INPUT`. In addition:

- **argv template** (`command = ["prog", "--flag"]`): the query is inserted immediately after the program and before the configured arguments, so the invocation is `prog <query> --flag`. The query is one argument, even if it contains spaces.
- **shell template** (`command = "prog --flag"`): the query is appended at the end, shell-quoted, so the invocation is `prog --flag <quoted query>`. A shell template cannot position it elsewhere; read `ROFI_INPUT` if you need it in the middle.

On callbacks 0 and 1 there is no query to insert: the configured arguments are passed as written and `ROFI_INPUT` is unset.

Useful tip: shell templates can read `"$ROFI_INPUT"` anywhere in the command:

```toml
[script]
command = "printf '\\000prompt\\037Result\\n'; echo \"got: $ROFI_INPUT\""
```

### Script output

Stdout is newline-delimited. Rows use the same format and metadata records as dmenu rows (`icon`, `info`, `meta`, `nonselectable`), so a row can be:

```text
Beta\0icon\x1ffoot\0info\x1fbeta
```

A line that starts with NUL is a header; it never becomes a row. Supported headers:

| Header | Meaning |
| --- | --- |
| `\0prompt\x1fText` | Replace the prompt label. If omitted, the previous prompt stays. |
| `\0data\x1f<opaque>` | Store opaque state for later invocations. It is **not** assigned to the search query and is **not** printed. |
| `\0no-custom\x1ftrue` | Disable custom input (equivalent to `--only-match`). Once set, Enter requires an existing row. |
| `\0keep-selection\x1ftrue` | After a selection or custom-input callback, reselect the row that was selected before the call, matching on display text and `info`. |
| `\0markup-rows\x1ftrue` | Accepted with a warning: Pango markup is not rendered, rows are drawn as plain text. |

Unknown headers produce a warning on stderr (`foto: unsupported script header '...'`); the response is still used. Rows may include `nonselectable`, which are skipped by navigation and acceptance.

### `data` persistence

A `data` header stores an opaque string in the running `foto` session:

- On the next invocation (selection or custom input), it is exported as `ROFI_DATA` and `FOTO_DATA`.
- It is never typed into the search field and never printed to stdout.
- A response without a `data` header leaves the stored value unchanged, so a script may send it once and rely on it persisting.
- Emitting a new `data` header replaces the stored value. Emitting an empty `data` header clears it to an empty string; on later calls the variables are present but empty (unset them or treat empty as "none").
- A `data` header by itself does not keep the window open after a custom-input callback. Only rows or a `prompt` header do.

This differs from the old behavior where `data` replaced the query. Scripts that previously relied on that should read `$ROFI_DATA` and return rows or a prompt instead.

### Custom input in script mode

Pressing `Enter` when the query is non-empty and no row matches starts callback 2, unless custom input is disabled (`--only-match`, `-no-custom`, or a previous `no-custom` header). If rows match, `Enter` accepts the selected row instead.

How the callback's response is handled:

1. **No rows and no `prompt` header** — `foto` treats the typed text as the accepted result, prints it using the normal output rules (text, `--index` falls back to text, `--accept-nth` applies), and exits 0. This is how a script says "use exactly what the user typed".
2. **Rows returned** — the rows replace the list, the query is cleared, and the window stays open so the user can select and confirm a row. With `keep-selection`, the previous selection is restored by text and `info` if it still exists.
3. **A `prompt` header without rows** — the prompt updates and the window stays open with the typed query preserved. A script can use this to acknowledge input or show a message before the next callback.

A `data` header alone does not satisfy case 2 or 3; combine it with rows or a prompt if the window should stay open.

### Output and exit status

The accepted row is printed like a dmenu selection:

- Default: display text.
- `--index` / `--format i`: the row's 0-based source index (custom input prints its text, since it has no row).
- `--accept-nth N`: the N-th whitespace-separated field of the display text.
- `--multi-select`: `Shift+Enter` and `Ctrl+Space` mark rows; `Ctrl+click` toggles a mark and `Shift+click` marks a range; `Enter` prints marked rows in current row order, one per line. Without marked rows, the selected row is printed.

`foto --show script` (a session mode) exits 0 on accept and on `Escape`; it prints only on accept. If the initial invocation fails, the window opens with a notice row (`Script error: ...`); if a later invocation fails, the error is printed on stderr and the list stays usable. A missing `[script] command` is an error at startup.

### Example: stateful script

```sh
#!/bin/sh
# ~/.local/share/foto/demo-modi.sh
# Configure as: command = "~/.local/share/foto/demo-modi.sh"
case "${ROFI_RETV:-0}" in
0)
    printf '\000prompt\037Demo\n'
    printf '\000data\037step=0\n'
    printf 'Alpha\000icon\037firefox\000info\037alpha\n'
    printf 'Beta\000icon\037foot\000info\037beta\n'
    ;;
1)
    # ROFI_INFO is the selected row's info; ROFI_DATA is the stored state.
    printf '\000data\037step=1 selected=%s\n' "${ROFI_INFO:-none}"
    printf '\000keep-selection\037true\n'
    printf '\000prompt\037Demo [%s]\n' "${ROFI_INFO:-?}"
    printf 'Alpha\000icon\037firefox\000info\037alpha\n'
    printf 'Beta\000icon\037foot\000info\037beta\n'
    ;;
2)
    # Custom input: $1 (argv) or $ROFI_INPUT (both forms) has the typed text.
    printf '\000prompt\037Demo result\n'
    printf 'echo:%s [%s]\000info\037custom\n' "${ROFI_INPUT:-$1}" "${ROFI_DATA:-}"
    ;;
esac
```

With an argv command such as `["/home/me/.local/share/foto/demo-modi.sh"]`, the custom query is `$1`. For a shell command, use `$ROFI_INPUT`.

## Custom actions

`[custom]` slots `custom-1`..`custom-19` bind commands to keys for the image and file browsers (and dmenu's custom-key exit). Use the same placeholder rules as `[wallpaper] command`:

```toml
[custom]
custom-1 = "wl-copy {path}"
custom-2 = ["foot", "-e", "imv", "{raw_path}"]

[keybindings]
custom-1 = ["ctrl+y"]
custom-2 = ["ctrl+o"]
```

Placeholders: `{path}` (canonical path, shell-quoted in shell templates), `{raw_path}` (unquoted), `{filename}`, `{dir}`, `{output}`, `{width}`, `{height}`. A string is run with `sh -c`; an argv list is executed directly with each placeholder filling one argument. Values are those of the selected entry; `{output}` is the focused Wayland output. A missing `{output}` or unreadable image dimensions is reported on stderr and the command is not run.

Multi-mark placeholders (images/filebrowser with `--multi-select` and marks): `{paths}` and `{paths_nul}` expand to every marked path in current row order (canonical, like `{path}`). In a **shell** template `{paths}` becomes a shell-quoted space-separated list; `{paths_nul}` is an error (`placeholder {paths_nul} cannot be represented in a shell command; use {paths} or an argv list`). In an **argv** template, a whole-argument `{paths}` or `{paths_nul}` expands to one argument per path (N args); embedding either placeholder inside a longer argument is an error (`placeholder {paths}/{paths_nul} must be a whole argv argument`). With no marks, both expand to the selected entry's path. `{path}`, `{raw_path}`, `{filename}`, `{dir}`, `{width}`, and `{height}` keep describing the first marked path; `{output}` is unchanged.

Behavior by mode:

- **`images` / `filebrowser`** — the command runs detached (foto does not wait for it) and the browser stays open. This is intended for copy/open/rotate-style actions. With `--multi-select` and marks, the command receives the marked paths in row order (`{paths}`/`{paths_nul}`); directories are skipped unless they are the only marked item.
- **`dmenu`** — the key exits immediately with status `10 + slot` (custom-1 → 10, custom-19 → 28) and prints the current selection when one exists (honouring `--index`, `--accept-nth`, and multi-select marks, one marked row per line in row order). This lets a picker script react to a shortcut key.
- **Other modes** — the key is consumed and does nothing.

A custom action is not a script-mode callback: it receives no `ROFI_*` environment variables and does not affect the list.

## Rofi/Fuzzel compatibility notes

- `foto` accepts the common picker flags in both single-dash and double-dash forms; the full matrix is in [the compatibility reference](COMPATIBILITY.md#flags).
- Rofi's `-no-custom` and Fuzzel's `--only-match` mean the same thing here.
- Rofi's `-format i` / `--format i` and `--index` print the source index; `-format s` restores text output.
- Pango markup (`markup-rows`) and Rofi's `urgent` flag are not rendered; `markup-rows` warns and the row is shown as plain text.
- Rofi icon lookup and theme names are resolved against the system icon themes and Rofi theme directories; see [Themes](themes.md).
