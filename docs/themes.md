# Themes

`foto` can load Rofi `.rasi` themes and Rofi `config.rasi` files. This is a style-mapping layer, not a complete Rofi layout engine: colors, fonts, spacing, borders, sizing, and list geometry are mapped onto `foto`'s own UI, while layout-specific properties are ignored with a warning.

Theme support requires the `rasi` Cargo feature. It is enabled in `--features full`, the prebuilt packages, and the default source installer; the core `cargo build` does not include it, and setting a theme in such a build is an error.

## Enable a theme

```sh
# Per run
foto --dmenu --theme ~/.config/rofi/config.rasi
foto --theme ~/.config/rofi/themes/nord.rasi
```

```toml
# Permanently, in ~/.config/foto/config.toml
[general]
theme_rasi = "~/.config/rofi/config.rasi"
```

- `--theme` / `-theme` takes precedence over `theme_rasi`.
- `~` is expanded in `theme_rasi`; shell expansion handles it for `--theme`.
- The theme is loaded before the window opens. A missing or unreadable main theme file is a startup error.
- Theme values are applied before per-mode `[modes.<name>]` overrides and CLI layout flags, so an explicit per-mode block or `--lines`/`--width`/`--anchor`/`--prompt` still wins. See [Configuration](configuration.md#precedence).

Sample files:

- [examples/rofi/config.rasi](../examples/rofi/config.rasi) — a small Rofi config with `@theme "nord"`.
- [examples/rofi/themes/nord.rasi](../examples/rofi/themes/nord.rasi) — the matching theme.

## Lookup and imports

Two Rofi directives pull in other files:

- `@import "path"` — resolved relative to the importing file, or as an absolute path (or `~`); `@import` nested inside an imported file is resolved relative to that file.
- `@theme "name"` — resolved from the theme directories in this order:
  1. `FOTO_ROFI_THEME_DIRS` (colon-separated directories, `~` expanded), searched first
  2. `$XDG_CONFIG_HOME/rofi/themes` (usually `~/.config/rofi/themes`)
  3. `$XDG_DATA_HOME/rofi/themes` (usually `~/.local/share/rofi/themes`)
  4. each directory in `$XDG_DATA_DIRS` + `/rofi/themes` (defaults: `/usr/local/share`, `/usr/share`)
  5. `/usr/share/rofi/themes`

For `@theme`, the name is tried as given and, when it has no extension, with `.rasi` appended. A name containing `/` is also resolved relative to the importing file before the theme directories. An absolute path is used directly. This means an existing Rofi config with `@theme "nord"` works without copying the theme:

```rasi
@theme "nord"
window { width: 640px; }
```

Imports are deduplicated by canonical path, so a cycle is loaded once and does not loop. Nesting is limited to 8 levels; deeper imports are skipped with a warning. A missing imported theme or unreadable imported file warns and the rest of the theme is still used; only an unreadable main theme file is fatal.

`@define-color name value;` variables are expanded wherever a value begins with `@name` (recursively, up to a small depth), and can be defined in an imported file and used in the importer.

## Compiled cache

Parsed themes are cached as binary files:

```text
$XDG_CACHE_HOME/foto/themes/<sha256-of-canonical-path>.bin
```

Each cache entry records the canonical main theme path and fingerprints (path, modification time, size) for the main file and every file pulled in by `@import` / `@theme`. On load, the cache is used only when the canonical path and all fingerprints still match. Editing the theme or any imported file invalidates the cache automatically; there is no manual cache command. A corrupt or old cache file is ignored and re-parsed. Cache writing is best-effort, so a read-only cache directory does not break theming.

Inspect cache behavior with `FOTO_DEBUG_TIMING=1`:

```sh
FOTO_DEBUG_TIMING=1 foto --dmenu --theme ~/.config/rofi/config.rasi < /dev/null
# foto: theme /home/me/.config/rofi/config.rasi: cache_hit=true parsed=false cache=/home/me/.cache/foto/themes/<hash>.bin
```

The second launch reports `cache_hit=true parsed=false`; after editing the theme or an import, the next launch re-parses (`cache_hit=false parsed=true`).

## Supported mappings

Rofi rules are matched by selector name. The left column lists the selector precedence used for each target (most specific first), and the mapped property names.

| `foto` setting | Selectors (most specific first) | Rofi properties |
| --- | --- | --- |
| Window background | `window`, `*` | `background-color` |
| Primary text / foreground | `element-text`, `element`, `window`, `*` | `text-color`, `foreground`, `foreground-color` |
| Selected-row background | `element selected`, `element.selected`, `element selected.normal`, `element normal selected`, `*` | `background-color` |
| Selected-row text | `element-text selected`, `element-text.selected`, `element selected`, `element-text`, `window`, `*` | `text-color`, `foreground`, `foreground-color` |
| Window border color | `window`, `*` | `border-color` |
| Highlight / prompt accent | `prompt`, `window`, `*` | `text-color`, `highlight`, `foreground` |
| Font family and size | `window`, `*` | `font` (for example `"JetBrainsMono Nerd Font 14"`), `font-size` |
| Window padding | `window`, `listview`, `*` | `padding` |
| Window border width | `window`, `*` | `border` (the numeric width) |
| Corner radius | `window`, `*` | `border-radius` |
| Window width / height | `window`, `*` | `width`, `height` (pixels or `%`) |
| Visible list lines | `window`, `listview`, `*` | `lines` |
| Row height (derived) | `element`, `*` for padding; `listview`, `element`, `window`, `*` for spacing | `padding` on `element`, `spacing` |
| Chrome direction | `window`, `*` | `direction` (`ltr`, `rtl`, `auto`) |
| Text alignment | `window`, `*` | `text-align` (`left`, `right`, `center`, `auto`) |

Details:

- **Font**: `font: "Family 14"` sets the family and, when the last token is a number, the size. A trailing size is optional; `font-size` is parsed separately. The result is applied when the size is 4–200 px.
- **Row height**: when the theme defines `element` padding or `spacing`, the row height becomes `font_size * 1.35 + element_padding * 2 + spacing`, with a floor of `font_size * 1.2` and a cap of 200 px. Otherwise rows use `foto`'s normal `font_size * 1.55`. `element` padding and `spacing` are not applied anywhere else.
- **Ranges**: `padding` 0–200, `element` padding 0–100, `spacing` 0–100, `lines` 1–100, `border` width 0–100, `border-radius` 0–200. Out-of-range values are ignored.
- **Direction**: `direction` and `text-align` accept the same values as the config keys; an unknown value warns and leaves the config value unchanged. RTL still requires a build with the `rtl` feature.
- **Colors** accept the same forms as the config: `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`; `@define-color` names may be used anywhere a color is expected. A malformed color warns and does not override the config value.
- **Dimensions** (`width`, `height`) accept numbers, `Npx`, or `N%`; `%` is relative to the output (same as the config).
- **Widget blocks**: blocks for `window`, `mainbox`, `inputbar`, `prompt`, `entry`, `listview`, `element`, `element-text`, `mode-switcher`, `textbox`, `icon-current-entry`, and other Rofi widgets are accepted; only the mappings above affect `foto`. Comma-separated selectors and whitespace variations are normalized; a leading dot and a trailing `normal` are treated as equivalent forms (for example `element.selected` and `element selected`).
- `margin` and `cursor` are accepted without a warning but are not mapped to a `foto` setting today.
- Properties not listed in the table (for example `background-image`, `modi`, `show-icons`, `columns`, `orientation`, `children`, `border-color` on non-window selectors is mapped only where listed) are ignored. Each distinct unsupported property produces one warning per theme load: `unsupported .rasi property 'show-icons' ignored`.
- Unsupported `@` rules such as block `@media` constructs warn once (`unsupported @-rule '@media' ignored`) and their blocks are skipped.

## Selector precedence

`foto` resolves each mapped property independently with a simple specificity rule:

1. The selector order in the table above is the priority order. A rule that matches a more specific selector beats a rule that matches a less specific selector, **regardless of where the rules appear in the file**.
2. When two matching rules have the same specificity, the later rule wins.
3. Within a rule, a later declaration of the same property wins.

For example, this theme resolves the window background to `#222222` and the selected-row background to `#444444`; the trailing `*` block does **not** override them:

```rasi
* { background-color: #111111; text-color: #aaaaaa; }
window { background-color: #222222; }
element selected { background-color: #444444; }
* { background-color: #333333; }
```

A more specific selector still wins when the less specific rule comes later:

```rasi
window { background-color: #222222; }
* { background-color: #333333; }   /* loses to window */
```

With equal specificity, the last one wins:

```rasi
window { background-color: #111111; }
window { background-color: #222222; }  /* selected */
```

This is deliberately simpler than a full CSS cascade: selector matching is by name/form, not by descendant structure, and `!important` is stripped rather than changing priority.

## Non-ASCII and UTF-8

Theme files are read and parsed as UTF-8, and comment handling is character-safe. Non-ASCII text in comments, font names, and `@import` paths is preserved:

```rasi
/* thème 日本語 */
@import "thèmes.rasi";
window {
    font: "Noto Sans 日本語 14";
    background-color: #101010;
}
```

`//` and `/* ... */` comment markers inside quoted strings (for example a font name or path containing `//`) are not treated as comments. A non-UTF-8 theme file fails to load with a read error; convert it to UTF-8 first.

## What a theme overrides

When applied, mapped values replace the corresponding values from the config file:

- colors: `background`, `foreground`, `selection_background`, `selection_foreground`, `border`, `highlight`;
- global layout: `font`, `font_size`, `padding`, `border_width`, `border_radius`, `row_height`, `lines`, `width`, `height`, `direction`, `text_align`.

`width`, `height`, and `lines` set by a theme count as explicit, so the browser modes' default sizes (80% / 70% / 6 lines) do not replace them. Per-mode `[modes.<name>]` values and CLI flags still override the theme. Theme colors are not per-mode.

## Writing a theme

Start from the sample or a Rofi theme you already use and keep the mapped selectors:

```rasi
@define-color bg     #1e1e2e;
@define-color fg     #cdd6f4;
@define-color sel    #45475a;
@define-color accent #f9e2af;

* {
    background-color: @bg;
    text-color: @fg;
    font: "JetBrainsMono Nerd Font 15";
}

window {
    background-color: @bg;
    border: 2px;
    border-color: @sel;
    border-radius: 10px;
    padding: 14px;
    width: 680px;
    lines: 8;
}

element {
    padding: 5px;
}

element selected {
    background-color: @sel;
    text-color: @fg;
}

prompt {
    text-color: @accent;
}

listview {
    spacing: 4px;
    lines: 8;
}
```

Test it:

```sh
printf 'one\ntwo\nthree\n' | FOTO_DEBUG_TIMING=1 foto --dmenu --theme /path/to/theme.rasi
```

Run with `FOTO_DEBUG_TIMING=1` to see whether the cache was used, and watch stderr for `foto: theme: ...` warnings about unsupported properties or missing imports.

## Rofi `config.rasi`

A Rofi `config.rasi` is parsed the same way. Top-level settings such as `modi`, `show-icons`, `display`, and `configuration` blocks are not Rofi config semantics for `foto`: they are ignored (with warnings for unsupported properties), while `@theme`, `@import`, and style rules work. This is enough for the common setup where a Rofi config selects a theme and adjusts the window size:

```rasi
@theme "nord"
window { width: 640px; }
```

`foto` does not read `~/.config/rofi/config.rasi` automatically unless you pass `--theme` or set `theme_rasi`. Passing the config directly is supported and uses the Rofi theme directories above to resolve `@theme`.

## Limitations

- Not a full Rofi layout engine: widget nesting, orientation, columns, children, images, and icon placement are not interpreted.
- Pango markup in row text is not supported (script `markup-rows` warns); draw text is plain.
- Icons shown in list rows come from dmenu/script metadata or mode logic, not from theme `show-icons` / `icon-current-entry` settings.
- Only the global layout is themed; per-mode geometry remains in `[modes.<name>]`.
- A theme is loaded once per `foto` launch. Editing it affects the next launch, not an open window.
