#!/usr/bin/env bash
# install.sh — install the Niri RICE bundle into the current user's config.
# Existing config files are backed up to ~/.config/niri-rice-backup-<timestamp>.
set -euo pipefail

SRC="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
CONFIG_HOME="${XDG_CONFIG_HOME:-$HOME/.config}"
BIN_DIR="${BIN_DIR:-$HOME/.local/bin}"
DEFAULT_THEME="${DEFAULT_THEME:-mocha}"
DEFAULT_ANIMATION="${DEFAULT_ANIMATION:-glide}"
BACKUP="$CONFIG_HOME/niri-rice-backup-$(date +%Y%m%d-%H%M%S)"

backup() {
    local src="$1" rel
    [[ -e "$src" || -L "$src" ]] || return 0
    rel="${src#"$HOME"/}"
    mkdir -p "$BACKUP/$(dirname "$rel")"
    cp -a "$src" "$BACKUP/$rel"
}

mkdir -p "$BIN_DIR" \
    "$CONFIG_HOME/niri/rice/current" "$CONFIG_HOME/niri/rice/state" \
    "$CONFIG_HOME/waybar/rice" "$CONFIG_HOME/waybar/scripts" "$CONFIG_HOME/waybar/modules" \
    "$CONFIG_HOME/mako/rice" "$CONFIG_HOME/foto/rice" \
    "$CONFIG_HOME/foot" "$CONFIG_HOME/alacritty/themes"

# --- backup existing config -------------------------------------------------
for f in \
    "$CONFIG_HOME/niri/config.kdl" \
    "$CONFIG_HOME/waybar/config.jsonc" \
    "$CONFIG_HOME/waybar/style.css" \
    "$CONFIG_HOME/waybar/modules/left.jsonc" \
    "$CONFIG_HOME/waybar/modules/center.jsonc" \
    "$CONFIG_HOME/waybar/modules/right.jsonc" \
    "$CONFIG_HOME/mako/config" \
    "$CONFIG_HOME/foto/config.toml" \
    "$CONFIG_HOME/foot/foot.ini" \
    "$CONFIG_HOME/alacritty/alacritty.toml" \
    "$CONFIG_HOME/gtk-3.0/settings.ini" \
    "$CONFIG_HOME/gtk-4.0/settings.ini"; do
    backup "$f"
done
# gtk-4.0 overrides may be symlinks or real files/dirs; `rice theme set`
# repoints them and backs up whatever it replaces.
for f in "$CONFIG_HOME/gtk-4.0/gtk.css" "$CONFIG_HOME/gtk-4.0/gtk-dark.css" "$CONFIG_HOME/gtk-4.0/assets"; do
    backup "$f"
done

# --- helpers + rice metadata ------------------------------------------------
install -m 0755 "$SRC/bin/rice" "$BIN_DIR/rice"
install -m 0755 "$SRC/bin/rice-menu" "$BIN_DIR/rice-menu"
install -m 0755 "$SRC/bin/screenshot-region" "$BIN_DIR/screenshot-region"

rm -rf "$CONFIG_HOME/niri/rice/themes" "$CONFIG_HOME/niri/rice/animations"
cp -a "$SRC/themes" "$CONFIG_HOME/niri/rice/themes"
cp -a "$SRC/animations" "$CONFIG_HOME/niri/rice/animations"

# --- waybar ----------------------------------------------------------------
cp -a "$SRC/waybar/config.jsonc" "$CONFIG_HOME/waybar/config.jsonc"
cp -a "$SRC/waybar/style.css" "$CONFIG_HOME/waybar/style.css"
cp -a "$SRC/waybar/modules/left.jsonc" "$CONFIG_HOME/waybar/modules/left.jsonc"
cp -a "$SRC/waybar/modules/center.jsonc" "$CONFIG_HOME/waybar/modules/center.jsonc"
cp -a "$SRC/waybar/modules/right.jsonc" "$CONFIG_HOME/waybar/modules/right.jsonc"
cp -a "$SRC/waybar/rice/modules.css" "$CONFIG_HOME/waybar/rice/modules.css"
install -m 0755 "$SRC/waybar/scripts/niri-layout.py" "$CONFIG_HOME/waybar/scripts/niri-layout.py"

# --- niri / mako / foto / terminals ----------------------------------------
cp -a "$SRC/niri/config.kdl" "$CONFIG_HOME/niri/config.kdl"
cp -a "$SRC/mako/config" "$CONFIG_HOME/mako/config"
cp -a "$SRC/foto/config.toml" "$CONFIG_HOME/foto/config.toml"
cp -a "$SRC/foot/foot.ini" "$CONFIG_HOME/foot/foot.ini"
cp -a "$SRC/alacritty/alacritty.toml" "$CONFIG_HOME/alacritty/alacritty.toml"

# --- choose persisted (or default) theme/animation and seed fragments ------
theme_id="$(head -n 1 "$CONFIG_HOME/niri/rice/state/theme" 2>/dev/null || true)"
[[ -n "$theme_id" && -f "$CONFIG_HOME/niri/rice/themes/$theme_id/meta" ]] || theme_id="$DEFAULT_THEME"
[[ -f "$CONFIG_HOME/niri/rice/themes/$theme_id/meta" ]] || theme_id="mocha"
anim_id="$(head -n 1 "$CONFIG_HOME/niri/rice/state/animation" 2>/dev/null || true)"
[[ -n "$anim_id" && -f "$CONFIG_HOME/niri/rice/animations/$anim_id.kdl" ]] || anim_id="$DEFAULT_ANIMATION"
[[ -f "$CONFIG_HOME/niri/rice/animations/$anim_id.kdl" ]] || anim_id="default"

cp -f "$CONFIG_HOME/niri/rice/themes/$theme_id/niri.kdl" \
    "$CONFIG_HOME/niri/rice/current/theme.kdl"
cp -f "$CONFIG_HOME/niri/rice/animations/$anim_id.kdl" \
    "$CONFIG_HOME/niri/rice/current/animation.kdl"

# Seed all themed assets and live-reload niri/waybar/mako/gtk.
"$BIN_DIR/rice" theme set "$theme_id" --no-wallpaper
"$BIN_DIR/rice" animation set "$anim_id"

# Apply the persisted wallpaper (or the active theme's curated wallpaper).
wp="$(head -n 1 "$CONFIG_HOME/niri/rice/state/wallpaper" 2>/dev/null || true)"
if [[ -z "$wp" || ! -f "$wp" ]]; then
    wp="$(sed -n 's/^wallpaper=//p' "$CONFIG_HOME/niri/rice/themes/$theme_id/meta" | head -n 1)"
    case "$wp" in
        "~/"*) wp="$HOME/${wp#\~/}" ;;
        /*) ;;
        ?*) wp="$HOME/Pictures/Wallpapers/$wp" ;;
    esac
fi
if [[ -n "$wp" && -f "$wp" ]]; then
    "$BIN_DIR/rice" wallpaper apply "$wp"
fi

# Waybar config/modules changed shape: give it a clean start if it is running.
if pgrep -x waybar >/dev/null 2>&1; then
    pkill -x waybar >/dev/null 2>&1 || true
    sleep 0.4
    setsid waybar >/dev/null 2>&1 < /dev/null &
fi
if pgrep -x mako >/dev/null 2>&1; then
    makoctl reload >/dev/null 2>&1 || true
fi

printf '\nNiri RICE installed.\n'
printf '  theme:     %s\n' "$theme_id"
printf '  animation: %s\n' "$anim_id"
printf '  backup:    %s\n' "$BACKUP"
printf '\nBindings: Mod+Shift+T themes · Mod+Shift+A animations · Mod+Shift+W wallpapers\n'
printf 'CLI:      rice status | rice theme list | rice animation list\n'
