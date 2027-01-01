# Getting started

This tutorial walks you from installation to a first working picker, image browser, and script mode. It assumes a Wayland compositor that supports `zwlr_layer_shell_v1` (for example Sway, Hyprland, Niri, River 0.2.x, or Labwc) and a terminal for running commands.

## 1. Install foto

The quickest path is the one-line installer. It downloads the prebuilt release for your distribution, verifies its checksum, and installs it:

```sh
curl -fsSL https://raw.githubusercontent.com/SONGOKU00mjk/foto/main/scripts/install.sh | bash
```

If your system is not covered by a release, or you prefer to build locally, see [Installing and packaging](PACKAGING.md) for the prebuilt packages, the installer options, `cargo`, Nix, and building from source.

Check the installation:

```sh
foto --version
```

## 2. First launch: the application launcher

Run `foto` with no arguments:

```sh
foto
```

The `drun` mode opens a layer-shell window listing applications from your `.desktop` files. Type to filter, use `Up` / `Down` to move, and press `Enter` to launch. `Escape` closes the picker. You can also click a row to select it and double-click to launch it; the mouse wheel scrolls the list.

By default, `Tab` and `Shift+Tab` cycle through the configured modes (`drun`, `run`, `images`, `filebrowser`, `window`, `ssh`, `combi`, `history`, plus `script` when configured), or click a mode tab to jump to it. Each mode has its own prompt and layout. Use `foto --show <mode>` to open a specific mode directly.

Try the other common modes:

```sh
foto --show run          # executables from $PATH
foto --show window       # open windows on wlroots/Hyprland compositors
foto --show ssh          # hosts from ~/.ssh/config and known_hosts
foto --show combi        # search several modes at once
foto --show history      # input history from previous accepts
```

### Typing, Arabic, and right-to-left text

`foto` reads text through the compositor keyboard map (xkbcommon) and matches Unicode input. Arabic and other right-to-left scripts render correctly when the binary is built with the `rtl` feature (included in `full` and the release packages): set `layout.direction = "rtl"` (or `"auto"` to follow the locale) and `layout.text_align`. The default embedded font contains no Arabic glyphs, so `rtl` builds lazily fall back to installed coverage fonts such as Scheherazade New or Noto Naskh Arabic; set `layout.font_fallback` to prefer a specific installed family or file (and to supply Arabic glyphs in a core build, which does not scan system fonts). Without the `rtl` feature, a right-to-left layout fails with an error naming the feature; the left-to-right default still matches and displays Arabic text where the font provides glyphs. Typing uses the compositor keymap; there is no input-method (IME) protocol support. See [Configuration](configuration.md#layout) for the layout keys.

## 3. Pick from stdin with dmenu

`foto` accepts Rofi-style and Fuzzel-style picker flags. A basic scripted picker looks like this:

```sh
printf 'alpha\nbeta\ngamma\n' | foto --dmenu -p 'Pick one'
```

The chosen line is printed to stdout. `Escape` exits with status 1. Flags such as `--index`, `--accept-nth 2` and `--multi-select` change what is printed; rows can carry icons, metadata, and non-selectable markers using Rofi's NUL metadata format. See [Scripting and protocols](scripting.md) for the input and output formats.

## 4. Browse images and apply a wallpaper

Open the image browser:

```sh
foto --show images
```

With no path, `images` opens the directories in `[images] favorites`, or `[images] root`, or the current directory. Point it at a folder or a list of files:

```sh
foto images ~/Pictures/Wallpapers
foto wallpaper ~/Pictures/Wallpapers
```

The browser has a thumbnail grid and a preview pane. Move with the arrow keys, type to filter, press `Space` to open the fullscreen inspect view, and press `Enter` on an image to apply it as your wallpaper. `Ctrl+S` cycles the sort order. `Alt+1` through `Alt+9` jump to configured favorite folders, and `Ctrl+F` / `Ctrl+Shift+F` add or remove the selected path from the persistent favorites overlay (also available as `foto favorites list|add|remove`).

Mouse work in the grid too: click selects a cell, double-click applies it, the wheel scrolls the grid, and the scrollbar can be dragged. Right-click inside inspect opens the context menu (Copy path, Open, Apply wallpaper, Add/Remove from favorites, custom slots, Close).

In inspect, `h`/`j`/`k`/`l` move between images and `t` toggles the HUD; `=` / `+` zoom in, `-` zooms out, `0` resets to fit, and `Shift+arrows` pan. On the pointer, the wheel zooms around the cursor, dragging pans a zoomed image, and double-clicking the canvas resets the fit. While inspecting an image, `s` starts or stops a wallpaper slideshow through the configured backend at `[images] slideshow_interval` (5 s by default); it stops on the next manual navigation, accept, or mode switch. `Ctrl+C` copies the current selection (or the marked rows) to the clipboard and shows a short toast.

To apply one image immediately without opening the browser, pass a single file to `foto wallpaper`:

```sh
foto wallpaper ~/Pictures/Wallpapers/forest.png
```

With no path, a directory, multiple paths, or `-` (read paths from stdin), `foto wallpaper` behaves like `images` and opens the picker. The configured backend or custom command is used to set the wallpaper; [Wallpapers](wallpapers.md) covers backends, auto-detection, and error handling.

To use `images` as the default mode, set `default_mode = "images"` (or `"wallpaper"`, which is an alias) in [configuration](configuration.md).

## 5. Browse files

```sh
foto --show filebrowser
```

The file browser starts in `[images] root`, or the first favorite, or the current directory. Directories are listed first, then images, then other files. A mouse click selects a row (in the grid it selects the clicked cell); clicking the same row or cell again within `[mouse] double_click_ms` (400 ms by default) opens it, like `Enter`. The mouse wheel scrolls the list, and the scrollbar can be dragged. With the keyboard, move with the arrow keys and press `Enter` on a directory to open it. `Enter` on a file opens it with `xdg-open`. With an empty query, `Left` or `Backspace` goes to the parent directory. `Ctrl+H` toggles hidden files. `Space` opens the inspect view for images.

## 6. Mark several rows at once

Multi-select works in every list mode when enabled with `--multi-select`. Mark rows with `Ctrl+Space` or `Shift+Enter` (which toggle the mark and advance), `Ctrl+click`, or `Shift+click` for a range from the anchor row. `Enter` then accepts every marked row in row order: `dmenu` and `script` print one line per row, `drun`/`run` launch each, `images` applies each in order, and `window` activates each; in `window` mode `Delete`/`Ctrl+W` close and `Ctrl+M` minimizes every marked window. Without `--multi-select`, `Shift+Enter` acts like `Enter` and `Ctrl+Space` does nothing.

## 7. Reuse input history

Every accepted selection is recorded (unless disabled or `--password`) to `$XDG_STATE_HOME/foto/history.bin`, most recent first. `foto --show history` lists it and `Enter` prints the chosen text, or set `[history] recents = true` to pin matching recent entries at the top of other modes when they open with an empty query. Disable recording with `[history] enabled = false`.

## 8. Try a Rofi theme

If `foto` was built with the `rasi` feature (included in `full` and in the release packages), you can load a Rofi theme or a Rofi `config.rasi`:

```sh
foto --dmenu --theme ~/.config/rofi/config.rasi
```

The sample [examples/rofi/config.rasi](../examples/rofi/config.rasi) imports `@theme "nord"`; the matching theme is in [examples/rofi/themes/nord.rasi](../examples/rofi/themes/nord.rasi). To make a theme permanent, set `theme_rasi` in your foto config. [Themes](themes.md) explains lookup paths, caching, supported properties, and selector precedence.

## 9. Try script mode

Script mode runs an external Rofi `modi`-style program when you type, navigate, or submit custom input. Add a command to your config:

```toml
# ~/.config/foto/config.toml
[script]
command = "~/.local/share/foto/modi-demo.sh"
prompt = "Demo"
```

Copy the sample script there from the repository (or from `/usr/share/doc/foto/scripts/modi-demo.sh` in an installed package):

```sh
mkdir -p ~/.local/share/foto
cp scripts/modi-demo.sh ~/.local/share/foto/modi-demo.sh
```

Then run:

```sh
foto --show script
```

The script receives `ROFI_RETV` (0 on start, 1 on selection change, 2 on custom input), `ROFI_INFO`, and the custom input. [Scripting and protocols](scripting.md) documents the environment variables, headers, data persistence, and argument ordering in full.

## Where to next

- [Configuration](configuration.md) — every config section, defaults, and keybindings.
- [Wallpapers](wallpapers.md), [Themes](themes.md), [Scripting and protocols](scripting.md) — focused how-to guides.
- [Architecture](architecture.md) — how the pieces fit together.
- [Compatibility reference](COMPATIBILITY.md) — the flag, protocol, and backend matrix.
- [Troubleshooting](development.md#troubleshooting) and [Development](development.md) — building, testing, and common pitfalls.
