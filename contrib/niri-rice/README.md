# Niri RICE

A compact, resource-light Niri desktop theme bundle built around **Foto**, **Waybar**, **Mako**, **Wally**, **Foot** and **Alacritty**.

Four coordinated palettes restyle the compositor, bar, notifications, launcher, terminals, GTK apps, icons and wallpaper together. Two extra layers are switchable without restarting the session: **4 themes** and **20 window animations** (19 from [jgarza9788/niri-animation-collection](https://github.com/jgarza9788/niri-animation-collection) plus Niri's stock motion).

Everything is plain files and tiny shell/Python helpers — no daemon, no framework, no background polling.

| Cappuccino | Mocha |
| --- | --- |
| ![Cappuccino](screenshots/cappuccino.jpg) | ![Mocha](screenshots/mocha.jpg) |
| **Mauve** | **Tokyo Night** |
| ![Mauve](screenshots/mauve.jpg) | ![Tokyo Night](screenshots/tokyo-night.jpg) |

![Foto theme picker](screenshots/picker.jpg)

*Screenshots show the live Waybar islands, floating Foot window, Mako notification, wallpaper and Foto theme picker. The three dot islands at the top float over the wallpaper with blur; the middle island carries the focused window title.*

---

## Themes

| Id | Name | Mood | Wallpaper | GTK theme / color-scheme | Icons | Accent |
| --- | --- | --- | --- | --- | --- | --- |
| `cappuccino` | Cappuccino | warm cream, cinnamon & caramel latte | `67.jpg` | `adw-gtk3` · `prefer-light` | `Catppuccin-SE` | `#b4582b` |
| `mocha` | Mocha | Catppuccin Mocha · mauve & sapphire dusk | `76.png` | `catppuccin-mocha-mauve-standard+default` · `prefer-dark` | `Catppuccin-SE` | `#cba6f7` |
| `mauve` | Mauve | Frappé lavender, rose & mauve velvet | `81.png` | `catppuccin-mocha-mauve-standard+default` · `prefer-dark` | `Catppuccin-SE` | `#ca9ee6` |
| `tokyo-night` | Tokyo Night | neon midnight blue, cyan & violet | `13.png` | `Tokyonight-Dark` · `prefer-dark` | `Tokyonight-Dark` | `#7aa2f7` |

Wallpaper names in `themes/*/meta` are resolved against `~/Pictures/Wallpapers`; an absolute path (or `~/...`) is also accepted. Pick any other wallpaper with `Mod+Shift+W` or `rice theme set <id> --no-wallpaper`.

Each theme directory ships the same asset set, copied/wired by `rice theme set`:

- `niri.kdl` — full layout block (gaps, column presets, shadow), focused-window accent-gradient border (3px, transparent on inactive windows), overview backdrop → `~/.config/niri/rice/current/theme.kdl` (included by the Niri config; reloaded live with `niri msg action load-config-file`)
- `waybar.css` — palette (`@define-color`) → `~/.config/waybar/rice/colors.css` (rewritten in place so Waybar's `reload_style_on_change` reloads CSS without killing the bar or tray)
- `mako.conf` — notification colors, border, radius, urgency accents → `~/.config/mako/rice/theme.conf` (`makoctl reload`)
- `foto.rasi` — Foto launcher colors → `~/.config/foto/rice/current.rasi` (loaded on next Foto launch)
- `foot.ini` — terminal ANSI palette + cursor/selection → `~/.config/foot/rice.ini` (hot includes in Foot)
- `alacritty.toml` — terminal palette import → `~/.config/alacritty/themes/rice.toml`
- `meta` — label, tagline, wallpaper, GTK theme, icon theme, color-scheme, accents

GTK/icon themes are applied through `gsettings` and `~/.config/gtk-{3,4}.0/settings.ini`; GTK4 override links (`~/.config/gtk-4.0/{gtk.css,gtk-dark.css,assets}`) are repointed when the selected theme has a `gtk-4.0/` directory.

## Animations

All animations are validated against `niri 26.04` with `niri validate` and copied to `~/.config/niri/rice/current/animation.kdl` (included by the Niri config; reloaded live).

| Id | Name | Feel |
| --- | --- | --- |
| `default` | Niri default | Niri's stock smooth spring motion |
| `glide` | glide | soft Apple-like glide, low bounce |
| `bloom` | bloom | spring pop · bloom in, shrink out |
| `blur` | blur | frosted blur open & close |
| `chromatic_edge` | chromatic_edge | expanding prism mask + chromatic edge |
| `dither-glitch` | dither-glitch | dither fade in, glitch out |
| `energize_b_niri` | energize_b | Burn-My-Windows Energize B |
| `fold-window` | fold-window | fold window open & close |
| `glitch_00` | glitch_00 | RGB-split CRT glitch + scanlines |
| `glitch_01` | glitch_01 | digital glitch preset |
| `incinerate` | incinerate | Burn-My-Windows fire burn |
| `mushroom` | mushroom | 8-bit mushroom pop |
| `pixelate` | pixelate | pixelate dissolve |
| `pixel-sort` | pixel-sort | luminance pixel-sort streaks |
| `pop-drop` | pop-drop | pop in · fall & rotate away |
| `prism_fold` | prism_fold | chromatic prism fold |
| `ribbons` | ribbons | flowing ribbon open & close |
| `roll-drop` | roll-drop | roll and drop |
| `smoke` | smoke | smoke dissolve |
| `tv_crt` | tv_crt | CRT television power on/off |

The animation sources come from [jgarza9788/niri-animation-collection](https://github.com/jgarza9788/niri-animation-collection); their MIT license is included at `animations/LICENSE`.

## Desktop integration

### Waybar

Three floating islands (left / center / right) keep every module from the original setup and add a live layout badge:

- **Left:** Niri workspaces, layout badge (`Scrolling` / `Floating` / `Overview`), CPU temperature, GPU temperature
- **Center:** focused window title (`niri/window`)
- **Right:** CPU load, memory, network, pulseaudio, keyboard layout (`niri/language`), clock, tray

The layout badge is a single small Python listener on `niri msg --json event-stream` (`waybar/scripts/niri-layout.py`); it only emits when layout-relevant state changes. No polling, no helper process per refresh.

Styling lives in `waybar/style.css` (imports `rice/colors.css` + `rice/modules.css`). Island geometry, circular workspace pills, hover states and the active-workspace accent all follow the active theme's CSS variables.

### Niri

`niri/config.kdl` includes two generated fragments relative to the config directory:

```kdl
include "rice/current/theme.kdl"
include "rice/current/animation.kdl"
```

`theme.kdl` owns the whole `layout` block because Niri replaces rather than merges duplicate `layout` blocks across includes; that guarantees the active window always gets its 3px accent-gradient border while inactive windows stay clean.

New binds on top of the familiar Niri/HYDE set:

| Binding | Action |
| --- | --- |
| `Mod+Shift+T` | Theme picker — Foto live preview (Enter applies, Esc reverts) |
| `Mod+Shift+A` | Animation picker — Foto live preview (Enter applies, Esc reverts) |
| `Mod+Shift+W` | Wallpaper browser — Foto images mode, picks go through `rice`/Wally |
| `Mod+Shift+S` | Region screenshot (`slurp` + `grim`, saves to `~/Pictures/Screenshots`, copies to clipboard, notifies) |

Terminal/browser/file-manager binds updated as requested:

| Binding | Launches |
| --- | --- |
| `Mod+T` | `foot` |
| `Mod+E` | `nautilus` |
| `Mod+B` | `firefox` |
| `Mod+G` | `irori` |

Other existing bindings (app launcher `Mod+A` Foto, clipboard history `Mod+D`, overview `Mod+O`, focus/move/workspace/numeric binds, volume/media keys, `Super+Alt+L` swaylock, etc.) are kept. Terminals and Foto share the rounded, blurred window/layer rules.

At login, `rice wallpaper-restore` starts/reuses the Wally daemon and restores the saved wallpaper (falling back to the active theme's default).

### Mako

Base config `mako/config` sets layout/font/position and ends with `include=~/.config/mako/rice/theme.conf`, so theme palette, border, radius and urgency accents are live-reloaded via `makoctl reload`.

### Foto

- **Default look:** `foto/config.toml` points `theme_rasi` at `~/.config/foto/rice/current.rasi` (rewritten by `rice theme set`; takes effect next launch).
- **Script picker:** `[script] command = "$HOME/.local/bin/rice-menu"` gives Foto script mode a live-preview picker. The active row is star-marked and pinned to the top; arrow keys preview immediately, Enter commits, Esc rolls back both the theme and its wallpaper.
- **Wallpaper browser:** `[wallpaper] command = "$HOME/.local/bin/rice wallpaper apply {path}"` routes picks through Rice so Wally cross-fades and the choice persists across theme switches and logins.
- **Modes:** `drun`, `images`, `script` (`Tab` / `Shift+Tab` cycle; wallpaper opens with `foto wallpaper`).

### Terminals & GTK

- **Foot:** `foot/foot.ini` hot-includes `~/.config/foot/rice.ini`.
- **Alacritty:** `alacritty/alacritty.toml` imports `~/.config/alacritty/themes/rice.toml`.
- **GTK:** `gsettings` (`gtk-theme`, `color-scheme`, `icon-theme`) plus GTK3/GTK4 `settings.ini` and GTK4 override symlinks are updated by `rice theme set`, so newly launched GTK apps match.

## CLI

```sh
rice status                        # active theme, animation, wallpaper
rice theme current                 # print active theme id
rice theme list                    # id <TAB> name <TAB> tagline
rice theme set mocha [--no-wallpaper]
rice theme next | prev             # cycle in order
rice animation current | list
rice animation set glide
rice animation next | prev
rice menu themes                   # same picker as Mod+Shift+T
rice menu animations               # same picker as Mod+Shift+A
rice wallpaper apply ~/Pictures/Wallpapers/13.png
rice wallpaper-restore             # daemon + saved wallpaper (login hook)
```

State is plain text under `~/.config/niri/rice/state/` (`theme`, `animation`, `wallpaper`, picker anchors); swap themes/animations by editing those files or via the CLI.

## Install

Requirements (names from Arch; adjust for your distro):

- `niri` (26.04 tested), `waybar` (0.16 tested), `mako`, `wally`, `foto`, `foot`
- `slurp`, `grim`, `wl-clipboard`, `libnotify` (screenshot + wallpaper notifications)
- `python3` (Waybar layout badge), `glib2`/`gsettings`
- Optional GTK themes/icons used by the palettes: `adw-gtk3`, `Tokyonight-Dark`, `Catppuccin-SE`, `catppuccin-mocha-mauve-standard+default`
- Optional fonts: `JetBrainsMono Nerd Font`, `ComicShannsMono Nerd Font`
- Wallpapers in `~/Pictures/Wallpapers/` named `67.jpg`, `76.png`, `81.png`, `13.png` (edit `themes/*/meta` or use the wallpaper browser for alternatives)

```sh
cd contrib/niri-rice
./install.sh
```

The installer:

1. Backs up replaced config files to `~/.config/niri-rice-backup-<timestamp>/`.
2. Installs `rice`, `rice-menu`, `screenshot-region` to `~/.local/bin/` and the theme/animation libraries to `~/.config/niri/rice/`.
3. Copies the Niri, Waybar, Mako, Foto, Foot and Alacritty configs.
4. Seeds both Niri include fragments before any reload (safe for live reload), then applies the saved or default theme (`mocha`) and animation (`glide`).
5. Applies the saved or theme-default wallpaper through Wally, reloads Mako, and cleanly restarts a running Waybar (its config shape changed).

Overrides: `DEFAULT_THEME=mauve DEFAULT_ANIMATION=tv_crt ./install.sh`. Existing state is preserved on re-run; remove `~/.config/niri/rice/state/` to return to installer defaults.

After installation, verify:

```sh
niri validate -c ~/.config/niri/config.kdl
rice status
```

If Niri was already running when you first copied files, run `niri msg action load-config-file`. The startup `rice wallpaper-restore` and `waybar` entries take effect at next login (the installer starts/restarts them for the current session).

## File layout

```
contrib/niri-rice/
├── install.sh
├── animations/              # 19 community animations + default.kdl, meta.tsv, MIT LICENSE
├── themes/                  # cappuccino, mocha, mauve, tokyo-night (+ index.tsv)
├── bin/
│   ├── rice                 # theme/animation/wallpaper/GTK/Waybar/Mako switcher
│   ├── rice-menu            # Foto script-mode live preview picker
│   └── screenshot-region
├── niri/config.kdl          # includes rice/current/{theme,animation}.kdl
├── waybar/
│   ├── config.jsonc
│   ├── modules/{left,center,right}.jsonc
│   ├── style.css
│   ├── rice/modules.css
│   └── scripts/niri-layout.py
├── mako/config
├── foto/config.toml
├── foot/foot.ini
├── alacritty/alacritty.toml
└── screenshots/
```

Installed runtime locations:

```
~/.local/bin/{rice,rice-menu,screenshot-region}
~/.config/niri/rice/{themes,animations,current,state}/
~/.config/niri/config.kdl
~/.config/waybar/{config.jsonc,style.css,modules/*.jsonc,rice/*.css,scripts/niri-layout.py}
~/.config/mako/{config,rice/theme.conf}
~/.config/foto/{config.toml,rice/current.rasi}
~/.config/foot/{foot.ini,rice.ini}
~/.config/alacritty/{alacritty.toml,themes/rice.toml}
```

## Notes & uninstall

- **Foto .rasi timing:** Foto loads its `.rasi` once at launch. `rice theme set` writes the new `current.rasi` immediately; the next Foto window uses it. (The picker itself previews colors by applying the theme live to Niri/Waybar/Mako/terminal/wallpaper.)
- **Waybar reload:** `rice theme set` never sends `SIGUSR2`; it rewrites `colors.css` in place and relies on `reload_style_on_change`, preserving tray/SNI registrations. Only `install.sh` restarts Waybar because the module layout changes.
- **Wally:** switching themes uses `wally set -m fill --transition fade --duration 350`; if no daemon is reachable, `rice` starts one detached.
- **Uninstall:** restore the files you want from the latest `~/.config/niri-rice-backup-*`, then remove `~/.local/bin/{rice,rice-menu,screenshot-region}`, `~/.config/niri/rice/`, `~/.config/waybar/rice/`, `~/.config/waybar/scripts/niri-layout.py`, `~/.config/mako/rice/`, `~/.config/foto/rice/`, `~/.config/foot/rice.ini`, and `~/.config/alacritty/themes/rice.toml`. `niri msg action load-config-file` reloads the restored Niri config.
