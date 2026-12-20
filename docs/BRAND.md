# Brand assets

The **foto** mark is a Nordic-minimal camera aperture whose rounded shutter blades double as a photo grid, paired with a small amber cursor for keyboard launching and navigation. The horizontal lockup pairs the mark with a lowercase **foto** wordmark.

## Files

| Path | Description |
| --- | --- |
| [`assets/logo/foto-lockup-dark.png`](../assets/logo/foto-lockup-dark.png) | Primary horizontal lockup, 932×378, dark background with transparent rounded corners — used in the README header |
| [`assets/logo/foto-icon-dark.png`](../assets/logo/foto-icon-dark.png) | 512×512 square icon on a dark background |
| [`assets/logo/foto-icon-light.png`](../assets/logo/foto-icon-light.png) | 512×512 square icon on a light background |
| [`assets/logo/foto-icon-256.png`](../assets/logo/foto-icon-256.png), `-128`, `-64`, `-32` | Light icon sizes for docs, desktop entries, and packaging |
| [`assets/logo/foto-icon-dark-256.png`](../assets/logo/foto-icon-dark-256.png), `-128`, `-64`, `-32` | Dark icon sizes |
| [`assets/logo/favicon.ico`](../assets/logo/favicon.ico) | Multi-size favicon (16, 32, 48, 64 px) derived from the light icon |
| [`assets/logo/source/`](../assets/logo/source/) | Original 1344×756 JPG artwork for the lockup and light icon |
| [`packaging/foto.desktop`](../packaging/foto.desktop) | Desktop entry installed with packages and portable installs |
| [`assets/fonts/JetBrainsMonoNerdFont-Regular-subset.ttf`](../assets/fonts/JetBrainsMonoNerdFont-Regular-subset.ttf) | Embedded default font subset (not a logo asset; distributed under the SIL Open Font License) |

## Palette

| Role | Color | Hex |
| --- | --- | --- |
| Dark background / Polar Night | deep blue-black | `#2E3440` (artwork background `#2C323E`) |
| Light background / Snow | near-white | `#ECEFF4` (artwork background `#ECF0F4`) |
| Aperture / Frost | ice blue | `#88C0D0` |
| Deep accent | nord blue | `#5E81AC` |
| Cursor / Aurora | warm amber | `#EBCB8B` |

The default UI palette in [config.example.toml](../config.example.toml) (`#1e1e2e` background, `#cdd6f4` text, `#f9e2af` highlight) is a Catppuccin-inspired default, separate from the logo artwork palette above.

## Where the assets are installed

The release packages and portable installer install the brand assets in two places:

**1. Desktop integration**

| Installed path | Source |
| --- | --- |
| `/usr/share/applications/foto.desktop` (or `$PREFIX/share/applications/foto.desktop` for portable installs) | `packaging/foto.desktop` |
| `.../share/icons/hicolor/32x32/apps/foto.png` | `assets/logo/foto-icon-32.png` |
| `.../share/icons/hicolor/64x64/apps/foto.png` | `assets/logo/foto-icon-64.png` |
| `.../share/icons/hicolor/128x128/apps/foto.png` | `assets/logo/foto-icon-128.png` |
| `.../share/icons/hicolor/256x256/apps/foto.png` | `assets/logo/foto-icon-256.png` |
| `.../share/icons/hicolor/512x512/apps/foto.png` | `assets/logo/foto-icon-light.png` |

The desktop entry uses `Icon=foto`, so the 512 px hicolor icon is what application menus and docks show. The dark icon variants are for documentation, releases, and dark-background artwork; system packages install the light icon set.

The desktop entry contents:

```ini
[Desktop Entry]
Type=Application
Name=foto
GenericName=Launcher and Image Browser
Comment=Keyboard-driven Wayland launcher, dmenu replacement, and image/wallpaper browser
Exec=foto
Icon=foto
Terminal=false
Categories=Utility;RasterGraphics;FileTools;
Keywords=launcher;dmenu;run;wallpaper;images;wayland;
StartupNotify=false
```

**2. Documentation and artwork**

To keep README image links and docs links working inside installed packages, packages and portable installs place the docs tree and logo assets together under `/usr/share/doc/foto/` (or `$PREFIX/share/doc/foto/`):

```text
/usr/share/doc/foto/
├── README.md
├── LICENSE
├── config.example.toml
├── config.example.kdl
├── docs/                  # guides, COMPATIBILITY.md, PACKAGING.md, BRAND.md, screenshots/
├── assets/logo/           # all logo/icon files and source/
├── assets/fonts/          # embedded font subset and OFL license
├── examples/rofi/         # sample config and Nord theme
├── packaging/foto.desktop # source copy of the desktop entry (docs/BRAND.md link target)
├── examples/modi-demo.sh  # sample script mode (Arch/deb/rpm packages)
└── scripts/modi-demo.sh   # same sample, referenced from docs/scripting.md (all layouts)
```

Arch/deb/rpm packages also install a copy of `scripts/install.sh` at `/usr/share/doc/foto/install.sh`. The portable release tarball mirrors this layout (binary at the archive root, plus `README.md`, `LICENSE`, both config examples, `docs/`, `assets/logo/`, `assets/fonts/`, `scripts/modi-demo.sh`, `packaging/foto.desktop`, and `examples/rofi/`). The Nix derivation installs README/config examples, `LICENSE`, docs, logo, font assets, `scripts/modi-demo.sh`, `packaging/foto.desktop`, and Rofi examples under its output prefix, plus the desktop entry and hicolor icons. Portable and Nix layouts do not include `examples/modi-demo.sh` or `install.sh`; use `scripts/modi-demo.sh` from the docs path. The source copy of the desktop entry is installed at `/usr/share/doc/foto/packaging/foto.desktop` (or `$PREFIX/share/doc/foto/...`) in every layout, so the `../packaging/foto.desktop` link above resolves inside packages.

The repository itself keeps the source of truth at `docs/BRAND.md`, `docs/screenshots/`, `assets/logo/`, `assets/fonts/`, and `packaging/foto.desktop`; package manifests copy those paths. If you add a new docs file or asset that README or another doc links to, add it to the packaging lists in `packaging/arch/PKGBUILD`, `packaging/nfpm.yaml`, `packaging/nix/default.nix`, `scripts/package-release.sh`, and `scripts/install.sh` too.

## Usage

- Use the horizontal lockup on dark backgrounds (README, release pages, presentation headers) and the square icons for app icons, favicons, and avatars.
- Keep clear space around the artwork of at least 25% of its height. Do not stretch, rotate, recolor, crop, add effects, or place the light icon on a very bright background without a border.
- Minimum sizes: icons 24 px; horizontal lockup 320 px wide.
- The logo artwork is part of the foto project and is distributed under **GPL-3.0-or-later**; see [LICENSE](../LICENSE). The bundled JetBrains Mono Nerd Font subset remains under the SIL Open Font License ([assets/fonts/JetBrainsMonoNerdFont-OFL.txt](../assets/fonts/JetBrainsMonoNerdFont-OFL.txt)).

## Regenerating sizes

The PNG and ICO files are derived from the original JPGs in [`source/`](../assets/logo/source/). The lockup is cropped with clear space and rounded corners; icon sizes are resampled from the 512 px versions with Lanczos resampling. Keep `source/` untouched when replacing the logo, and regenerate the derived sizes from the new originals. Whenever the installed icon set changes, update the hicolor paths in the package manifests and the table above together.
