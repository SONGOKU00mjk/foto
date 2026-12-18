# Brand assets

The **foto** mark is a Nordic-minimal camera aperture whose rounded shutter blades double as a photo grid, paired with a small amber cursor for keyboard launching and navigation. The horizontal lockup pairs the mark with a lowercase **foto** wordmark.

## Files

| Path | Description |
| --- | --- |
| [`assets/logo/foto-lockup-dark.png`](../assets/logo/foto-lockup-dark.png) | Primary horizontal lockup, 932×378, dark background with transparent rounded corners — used in the README header |
| [`assets/logo/foto-icon-dark.png`](../assets/logo/foto-icon-dark.png) | 512×512 square icon on a dark background |
| [`assets/logo/foto-icon-light.png`](../assets/logo/foto-icon-light.png) | 512×512 square icon on a light background |
| [`assets/logo/foto-icon-256.png`](../assets/logo/foto-icon-256.png), `-128`, `-64`, `-32` | Light icon sizes for docs, desktop entries and packaging |
| [`assets/logo/foto-icon-dark-256.png`](../assets/logo/foto-icon-dark-256.png), `-128`, `-64`, `-32` | Dark icon sizes |
| [`assets/logo/favicon.ico`](../assets/logo/favicon.ico) | Multi-size favicon (16, 32, 48, 64 px) derived from the light icon |
| [`assets/logo/source/`](../assets/logo/source/) | Original 1344×756 JPG artwork for the lockup and light icon |

## Palette

| Role | Color | Hex |
| --- | --- | --- |
| Dark background / Polar Night | deep blue-black | `#2E3440` (artwork background `#2C323E`) |
| Light background / Snow | near-white | `#ECEFF4` (artwork background `#ECF0F4`) |
| Aperture / Frost | ice blue | `#88C0D0` |
| Deep accent | nord blue | `#5E81AC` |
| Cursor / Aurora | warm amber | `#EBCB8B` |

## Usage

- Use the horizontal lockup on dark backgrounds (README, release pages, presentation headers) and the square icons for app icons, favicons and avatars.
- Keep clear space around the artwork of at least 25% of its height. Do not stretch, rotate, recolor, crop, add effects or place the light icon on a very bright background without a border.
- Minimum sizes: icons 24 px; horizontal lockup 320 px wide.
- The logo artwork is part of the foto project and is distributed under **GPL-3.0-or-later**; see [LICENSE](../LICENSE). The bundled JetBrains Mono Nerd Font subset remains under the SIL Open Font License.

## Regenerating sizes

The PNG and ICO files are derived from the original JPGs in [`source/`](../assets/logo/source/). The lockup is cropped with clear space and rounded corners; icon sizes are resampled from the 512 px versions with Lanczos resampling. Keep `source/` untouched when replacing the logo, and regenerate the derived sizes from the new originals.
