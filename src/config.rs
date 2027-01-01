//! Native configuration (TOML) and layout resolution.

use crate::cli::Cli;
use crate::entry::{ModeId, SortMode};
use crate::keybind::{Action, Chord, KeyMap};
use crate::matcher::{CaseMode, MatchMode};
use crate::util::split_command_line;
use crate::xdg;
use serde::de::{self, Deserializer};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::Duration;

// ---------------------------------------------------------------------------
// Color
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Color { r, g, b, a }
    }

    pub fn parse(input: &str) -> Result<Self, String> {
        let hex = input.trim().trim_start_matches('#');
        let expanded: String = match hex.len() {
            3 | 4 => hex.chars().flat_map(|c| [c, c]).collect(),
            6 | 8 => hex.to_string(),
            _ => {
                return Err(format!(
                    "invalid color '{input}' (use #rgb, #rgba, #rrggbb or #rrggbbaa)"
                ))
            }
        };
        let mut bytes = Vec::with_capacity(4);
        for pair in expanded.as_bytes().chunks(2) {
            let pair = std::str::from_utf8(pair).map_err(|_| format!("invalid color '{input}'"))?;
            bytes.push(
                u8::from_str_radix(pair, 16).map_err(|_| format!("invalid color '{input}'"))?,
            );
        }
        Ok(Color {
            r: bytes[0],
            g: bytes[1],
            b: bytes[2],
            a: *bytes.get(3).unwrap_or(&255),
        })
    }

    pub fn with_opacity(mut self, opacity: f32) -> Self {
        let opacity = opacity.clamp(0.0, 1.0);
        self.a = (self.a as f32 * opacity).round().clamp(0.0, 255.0) as u8;
        self
    }
}

impl FromStr for Color {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Color::parse(s)
    }
}

impl<'de> Deserialize<'de> for Color {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Color::parse(&s).map_err(de::Error::custom)
    }
}

// ---------------------------------------------------------------------------
// Dimension
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Dimension {
    Px(f32),
    Percent(f32),
}

impl Dimension {
    pub fn parse(input: &str) -> Result<Self, String> {
        let t = input.trim();
        if let Some(p) = t.strip_suffix('%') {
            let v: f32 = p
                .trim()
                .parse()
                .map_err(|_| format!("invalid dimension '{input}'"))?;
            if !(v > 0.0 && v.is_finite()) {
                return Err(format!("dimension '{input}' must be positive"));
            }
            Ok(Dimension::Percent(v))
        } else {
            let p = t.strip_suffix("px").unwrap_or(t);
            let v: f32 = p
                .trim()
                .parse()
                .map_err(|_| format!("invalid dimension '{input}'"))?;
            if !(v > 0.0 && v.is_finite()) {
                return Err(format!("dimension '{input}' must be positive"));
            }
            Ok(Dimension::Px(v))
        }
    }

    pub fn resolve(self, total: f32) -> f32 {
        match self {
            Dimension::Px(v) => v,
            Dimension::Percent(p) => total * p / 100.0,
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RawDimension {
    Int(i64),
    Float(f64),
    Str(String),
}

impl<'de> Deserialize<'de> for Dimension {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match RawDimension::deserialize(deserializer)? {
            RawDimension::Int(v) => {
                if v <= 0 {
                    return Err(de::Error::custom("dimension must be positive"));
                }
                Ok(Dimension::Px(v as f32))
            }
            RawDimension::Float(v) => {
                if !(v > 0.0 && v.is_finite()) {
                    return Err(de::Error::custom("dimension must be positive"));
                }
                Ok(Dimension::Px(v as f32))
            }
            RawDimension::Str(s) => Dimension::parse(&s).map_err(de::Error::custom),
        }
    }
}

// ---------------------------------------------------------------------------
// Anchor / Margins / Preset
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Anchor {
    TopLeft,
    Top,
    TopRight,
    Left,
    Center,
    Right,
    BottomLeft,
    Bottom,
    BottomRight,
}

impl Anchor {
    pub fn parse(input: &str) -> Result<Self, String> {
        let t = input.trim().to_ascii_lowercase().replace('_', "-");
        let anchor = match t.as_str() {
            "0" | "center" | "centre" => Anchor::Center,
            "1" | "top-left" | "topleft" | "northwest" | "nw" => Anchor::TopLeft,
            "2" | "top" | "top-center" | "north" | "n" => Anchor::Top,
            "3" | "top-right" | "topright" | "northeast" | "ne" => Anchor::TopRight,
            "4" | "left" | "left-center" | "west" | "w" => Anchor::Left,
            "5" | "right" | "right-center" | "east" | "e" => Anchor::Right,
            "6" | "bottom-left" | "bottomleft" | "southwest" | "sw" => Anchor::BottomLeft,
            "7" | "bottom" | "bottom-center" | "south" | "s" => Anchor::Bottom,
            "8" | "bottom-right" | "bottomright" | "southeast" | "se" => Anchor::BottomRight,
            _ => return Err(format!("invalid anchor '{input}'")),
        };
        Ok(anchor)
    }
}

impl FromStr for Anchor {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Anchor::parse(s)
    }
}

impl<'de> Deserialize<'de> for Anchor {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Anchor::parse(&s).map_err(de::Error::custom)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Margins {
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub left: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[derive(Default)]
pub enum Preset {
    #[default]
    List,
    Grid,
    ListSplit,
    GridSplit,
}

// ---------------------------------------------------------------------------
// Layout direction / text alignment
// ---------------------------------------------------------------------------

/// Requested layout direction for the chrome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirectionMode {
    Auto,
    Ltr,
    Rtl,
}

impl DirectionMode {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(DirectionMode::Auto),
            "ltr" => Ok(DirectionMode::Ltr),
            "rtl" => Ok(DirectionMode::Rtl),
            other => Err(format!(
                "expected \"auto\", \"ltr\", or \"rtl\", got \"{other}\""
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            DirectionMode::Auto => "auto",
            DirectionMode::Ltr => "ltr",
            DirectionMode::Rtl => "rtl",
        }
    }
}

impl<'de> Deserialize<'de> for DirectionMode {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        DirectionMode::parse(&s).map_err(de::Error::custom)
    }
}

/// Requested alignment of chrome text within its box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextAlignMode {
    Auto,
    Left,
    Right,
    Center,
}

impl TextAlignMode {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(TextAlignMode::Auto),
            "left" => Ok(TextAlignMode::Left),
            "right" => Ok(TextAlignMode::Right),
            "center" => Ok(TextAlignMode::Center),
            other => Err(format!(
                "expected \"auto\", \"left\", \"right\", or \"center\", got \"{other}\""
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            TextAlignMode::Auto => "auto",
            TextAlignMode::Left => "left",
            TextAlignMode::Right => "right",
            TextAlignMode::Center => "center",
        }
    }
}

impl<'de> Deserialize<'de> for TextAlignMode {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        TextAlignMode::parse(&s).map_err(de::Error::custom)
    }
}

/// Resolved chrome direction after applying the locale for `auto`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChromeDirection {
    Ltr,
    Rtl,
}

impl ChromeDirection {
    pub fn is_rtl(self) -> bool {
        matches!(self, ChromeDirection::Rtl)
    }
}

/// Languages whose default script is right-to-left. Compared against the
/// language code extracted from a locale string.
const RTL_LANGUAGES: &[&str] = &[
    "ar", "he", "iw", "fa", "ur", "ps", "sd", "ug", "yi", "dv", "ckb", "nqo", "syr",
];

/// Extract the lowercase language code from a locale string such as
/// `ar_EG.UTF-8` (cut at the first `_`, `.` or `@`).
pub fn locale_language(locale: &str) -> String {
    let cut = locale.find(['_', '.', '@']).unwrap_or(locale.len());
    locale[..cut].trim().to_ascii_lowercase()
}

/// Whether a locale string names an RTL language.
pub fn locale_is_rtl(locale: &str) -> bool {
    let language = locale_language(locale);
    RTL_LANGUAGES.contains(&language.as_str())
}

/// Locale from the environment: first non-empty of LC_ALL, LC_CTYPE,
/// LC_MESSAGES, LANG.
pub fn locale_from_env() -> Option<String> {
    for key in ["LC_ALL", "LC_CTYPE", "LC_MESSAGES", "LANG"] {
        if let Ok(value) = std::env::var(key) {
            let value = value.trim();
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

/// Feature gate for RTL chrome: pure so it is unit-testable. Returns the
/// resolved direction when supported.
pub fn ensure_chrome_direction_supported(
    layout: &Layout,
    locale: Option<&str>,
) -> Result<ChromeDirection, String> {
    let direction = layout.chrome_direction_with_locale(locale);
    #[cfg(not(feature = "rtl"))]
    if direction.is_rtl() {
        return Err(match layout.direction {
            DirectionMode::Rtl => "layout.direction = \"rtl\" requires the 'rtl' feature; rebuild with --features rtl or set layout.direction = \"ltr\"".to_string(),
            _ => format!(
                "layout direction resolves to RTL (locale {}), but foto was built without the 'rtl' feature; rebuild with --features rtl or set layout.direction = \"ltr\"",
                locale.unwrap_or("unknown")
            ),
        });
    }
    let _ = (layout, locale, direction);
    Ok(direction)
}

// ---------------------------------------------------------------------------
// Raw configuration file
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct GeneralFile {
    pub default_mode: Option<String>,
    pub terminal: Option<String>,
    /// Modes available to Tab/Shift+Tab switching (empty disables switching).
    pub modes: Option<Vec<String>>,
    /// Draw the optional mode-switcher strip in the header.
    pub mode_switcher: Option<bool>,
    /// Rofi `.rasi` theme file (also settable with `--theme`).
    pub theme_rasi: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct LayoutFile {
    pub preset: Option<Preset>,
    pub width: Option<Dimension>,
    pub height: Option<Dimension>,
    pub lines: Option<usize>,
    pub anchor: Option<Anchor>,
    pub font: Option<String>,
    pub font_size: Option<f32>,
    pub padding: Option<f32>,
    pub border_width: Option<f32>,
    pub border_radius: Option<f32>,
    pub background_opacity: Option<f32>,
    pub margins: Option<Margins>,
    pub output: Option<String>,
    pub row_height: Option<f32>,
    pub prompt: Option<String>,
    pub direction: Option<DirectionMode>,
    pub text_align: Option<TextAlignMode>,
    #[serde(default)]
    pub font_fallback: Option<Vec<String>>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ColorsFile {
    pub background: Option<Color>,
    pub foreground: Option<Color>,
    pub selection_background: Option<Color>,
    pub selection_foreground: Option<Color>,
    pub border: Option<Color>,
    pub highlight: Option<Color>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct MatchingFile {
    pub mode: Option<MatchMode>,
    pub case: Option<CaseMode>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum WallpaperBackend {
    #[default]
    Auto,
    Awww,
    Swww,
    Swaybg,
    Wally,
    Hyprpaper,
    Wbg,
    Mpvpaper,
    Custom,
}

impl WallpaperBackend {
    pub fn parse(input: &str) -> Result<Self, String> {
        match input.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(WallpaperBackend::Auto),
            "awww" => Ok(WallpaperBackend::Awww),
            "swww" => Ok(WallpaperBackend::Swww),
            "swaybg" => Ok(WallpaperBackend::Swaybg),
            "wally" => Ok(WallpaperBackend::Wally),
            "hyprpaper" => Ok(WallpaperBackend::Hyprpaper),
            "wbg" => Ok(WallpaperBackend::Wbg),
            "mpvpaper" => Ok(WallpaperBackend::Mpvpaper),
            "custom" => Ok(WallpaperBackend::Custom),
            other => Err(format!(
                "unknown wallpaper backend '{other}' (expected auto, awww, swww, swaybg, wally, hyprpaper, wbg, mpvpaper, custom)"
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            WallpaperBackend::Auto => "auto",
            WallpaperBackend::Awww => "awww",
            WallpaperBackend::Swww => "swww",
            WallpaperBackend::Swaybg => "swaybg",
            WallpaperBackend::Wally => "wally",
            WallpaperBackend::Hyprpaper => "hyprpaper",
            WallpaperBackend::Wbg => "wbg",
            WallpaperBackend::Mpvpaper => "mpvpaper",
            WallpaperBackend::Custom => "custom",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum HyprpaperMode {
    #[default]
    Reload,
    Compat,
}

/// A custom wallpaper command: either a shell template string or an argv array.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
pub enum CommandTemplate {
    Shell(String),
    Args(Vec<String>),
}

impl CommandTemplate {
    /// Reject empty shell templates and argv arrays without a leading program.
    pub fn validate(&self, label: &str) -> Result<(), String> {
        match self {
            CommandTemplate::Shell(shell) if shell.trim().is_empty() => {
                Err(format!("{label} must not be empty"))
            }
            CommandTemplate::Args(args) if args.is_empty() || args[0].trim().is_empty() => {
                Err(format!("{label} argv must start with a program"))
            }
            _ => Ok(()),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct WallpaperFile {
    pub backend: Option<String>,
    pub command: Option<CommandTemplate>,
    pub output: Option<String>,
    pub transition_type: Option<String>,
    pub transition_step: Option<u32>,
    pub transition_fps: Option<u32>,
    pub transition_duration: Option<f32>,
    pub transition_bezier: Option<String>,
    pub resize_mode: Option<String>,
    pub outputs: Option<Vec<String>>,
    pub mode: Option<String>,
    pub color: Option<String>,
    pub wait_ms: Option<u64>,
    pub hyprpaper_mode: Option<String>,
    pub wbg_args: Option<Vec<String>>,
    pub mpvpaper_args: Option<Vec<String>>,
}

/// Resolved wallpaper preset.
#[derive(Debug, Clone)]
pub struct WallpaperConfig {
    pub backend: WallpaperBackend,
    pub command: Option<CommandTemplate>,
    pub output: Option<String>,
    pub transition_type: Option<String>,
    pub transition_step: Option<u32>,
    pub transition_fps: Option<u32>,
    pub transition_duration: Option<f32>,
    pub transition_bezier: Option<String>,
    pub resize_mode: Option<String>,
    pub outputs: Vec<String>,
    pub mode: String,
    pub color: Option<String>,
    pub wait_ms: u64,
    pub hyprpaper_mode: HyprpaperMode,
    pub wbg_args: Vec<String>,
    pub mpvpaper_args: Vec<String>,
}

impl Default for WallpaperConfig {
    fn default() -> Self {
        WallpaperConfig {
            backend: WallpaperBackend::Auto,
            command: None,
            output: None,
            transition_type: None,
            transition_step: None,
            transition_fps: None,
            transition_duration: None,
            transition_bezier: None,
            resize_mode: None,
            outputs: Vec::new(),
            mode: "fill".to_string(),
            color: None,
            wait_ms: 120,
            hyprpaper_mode: HyprpaperMode::Reload,
            wbg_args: Vec::new(),
            mpvpaper_args: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct CombiFile {
    pub modes: Option<Vec<String>>,
    pub badges: Option<bool>,
    /// `[combi.caps]`: raw TOML values kept untyped so resolve_combi can name
    /// the offending key in error messages.
    pub caps: BTreeMap<String, toml::Value>,
}

#[derive(Debug, Clone)]
pub struct CombiConfig {
    pub modes: Vec<ModeId>,
    pub badges: bool,
    /// Canonical key = `ModeId::as_str()`; value 0 = unlimited.
    pub caps: BTreeMap<String, usize>,
}

impl Default for CombiConfig {
    fn default() -> Self {
        CombiConfig {
            modes: vec![ModeId::Drun, ModeId::Run, ModeId::Images],
            badges: true,
            caps: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ScriptFile {
    pub command: Option<CommandTemplate>,
    pub prompt: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ScriptConfig {
    pub command: Option<CommandTemplate>,
    pub prompt: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ImagesFile {
    pub favorites: Vec<String>,
    pub root: Option<String>,
    pub recursive: Option<bool>,
    pub max_depth: Option<usize>,
    pub columns: Option<usize>,
    pub cell_width: Option<f32>,
    /// Cell aspect ratio such as "16:9", "4:3", or "1:1".
    pub aspect: Option<String>,
    pub show_captions: Option<bool>,
    pub sort: Option<String>,
    pub cache_size_mb: Option<u64>,
    pub cache_ttl_days: Option<u64>,
    pub bucket: Option<u32>,
    pub preview_bucket: Option<u32>,
    /// Slideshow advance interval (integer seconds or duration string).
    pub slideshow_interval: Option<SlideshowInterval>,
}

/// Raw `[mouse]` section from the config file.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct MouseFile {
    pub hover_select: Option<bool>,
    pub double_click_ms: Option<u64>,
    pub wheel_rows: Option<usize>,
    pub wheel_grid_rows: Option<usize>,
}

/// Resolved mouse/pointer settings (clamped to safe ranges).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MouseConfig {
    /// Move the keyboard selection with the pointer while hovering rows.
    pub hover_select: bool,
    /// Maximum delay between two clicks on the same row to accept it.
    pub double_click_ms: u64,
    /// List rows scrolled per wheel notch.
    pub wheel_rows: usize,
    /// Grid rows scrolled per wheel notch (one row = `grid_columns` entries).
    pub wheel_grid_rows: usize,
}

impl Default for MouseConfig {
    fn default() -> Self {
        MouseConfig {
            hover_select: false,
            double_click_ms: 400,
            wheel_rows: 3,
            wheel_grid_rows: 1,
        }
    }
}

/// Raw `[history]` section from the config file.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct HistoryFile {
    pub enabled: Option<bool>,
    pub recents: Option<bool>,
    pub max_entries: Option<u32>,
}

/// Resolved input history settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HistoryConfig {
    /// Enable input history recording and the `history` mode.
    pub enabled: bool,
    /// Show matching recent entries pinned in non-dmenu modes on an empty query.
    pub recents: bool,
    /// Maximum number of stored entries (clamped to 10..=1000).
    pub max_entries: usize,
}

impl Default for HistoryConfig {
    fn default() -> Self {
        HistoryConfig {
            enabled: true,
            recents: false,
            max_entries: 100,
        }
    }
}

/// Resolved image-browser settings.
#[derive(Debug, Clone)]
pub struct ImagesConfig {
    pub favorites: Vec<PathBuf>,
    pub root: Option<PathBuf>,
    pub recursive: bool,
    pub max_depth: usize,
    pub columns: usize,
    pub cell_width: Option<f32>,
    pub aspect: f32,
    pub show_captions: bool,
    pub sort: SortMode,
    pub cache_size_bytes: u64,
    pub cache_ttl: Duration,
    /// Thumbnail bucket size for grid/list icons.
    pub bucket: u32,
    /// Thumbnail bucket size for split-preview and inspect images.
    pub preview_bucket: u32,
    /// Slideshow advance interval (clamped to 500 ms..=3600 s).
    pub slideshow_interval: Duration,
}

impl Default for ImagesConfig {
    fn default() -> Self {
        ImagesConfig {
            favorites: Vec::new(),
            root: None,
            recursive: true,
            max_depth: 8,
            columns: 4,
            cell_width: None,
            aspect: 1.0,
            show_captions: true,
            sort: SortMode::Name,
            cache_size_bytes: 512 * 1024 * 1024,
            cache_ttl: Duration::from_secs(90 * 24 * 3600),
            bucket: 512,
            preview_bucket: 2048,
            slideshow_interval: SLIDESHOW_DEFAULT,
        }
    }
}

fn expand_configured_path(raw: &str) -> PathBuf {
    if raw == "~" {
        return xdg::home();
    }
    if let Some(rest) = raw.strip_prefix("~/") {
        return xdg::home().join(rest);
    }
    PathBuf::from(raw)
}

/// Parse a cell aspect ratio such as "16:9", "4:3", "1:1", or a decimal.
pub fn parse_aspect(value: &str) -> Result<f32, String> {
    let value = value.trim();
    let parsed = if let Some((w, h)) = value.split_once(':').or_else(|| value.split_once('/')) {
        let w: f32 = w
            .trim()
            .parse()
            .map_err(|_| format!("invalid aspect ratio '{value}'"))?;
        let h: f32 = h
            .trim()
            .parse()
            .map_err(|_| format!("invalid aspect ratio '{value}'"))?;
        if !(w > 0.0 && h > 0.0) {
            return Err(format!("aspect ratio '{value}' must be positive"));
        }
        w / h
    } else {
        value
            .parse::<f32>()
            .map_err(|_| format!("invalid aspect ratio '{value}'"))?
    };
    if !(parsed.is_finite() && (0.05..=20.0).contains(&parsed)) {
        return Err(format!("aspect ratio '{value}' is out of range"));
    }
    Ok(parsed)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum ChordList {
    One(String),
    Many(Vec<String>),
}

impl ChordList {
    fn into_vec(self) -> Vec<String> {
        match self {
            ChordList::One(s) => vec![s],
            ChordList::Many(v) => v,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct ConfigFile {
    pub general: GeneralFile,
    pub layout: LayoutFile,
    pub colors: ColorsFile,
    pub matching: MatchingFile,
    pub images: ImagesFile,
    pub mouse: MouseFile,
    pub history: HistoryFile,
    pub wallpaper: WallpaperFile,
    pub combi: CombiFile,
    pub script: ScriptFile,
    /// Custom action slots: keys `custom-1`..`custom-19` to command templates.
    pub custom: BTreeMap<String, CommandTemplate>,
    pub modes: BTreeMap<String, LayoutFile>,
    pub keybindings: BTreeMap<String, ChordList>,
}

// ---------------------------------------------------------------------------
// Resolved layout and colors
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    pub preset: Preset,
    pub width: Dimension,
    pub height: Option<Dimension>,
    pub lines: usize,
    pub anchor: Anchor,
    pub font: String,
    pub font_fallback: Vec<String>,
    pub font_size: f32,
    pub padding: f32,
    pub border_width: f32,
    pub border_radius: f32,
    pub background_opacity: f32,
    pub margins: Margins,
    pub output: Option<String>,
    pub row_height: Option<f32>,
    pub prompt: Option<String>,
    pub direction: DirectionMode,
    pub text_align: TextAlignMode,
}

impl Default for Layout {
    fn default() -> Self {
        Layout {
            preset: Preset::List,
            width: Dimension::Percent(50.0),
            height: None,
            lines: 8,
            anchor: Anchor::Center,
            font: "JetBrainsMono Nerd Font".to_string(),
            font_fallback: Vec::new(),
            font_size: 16.0,
            padding: 12.0,
            border_width: 1.0,
            border_radius: 8.0,
            background_opacity: 0.95,
            margins: Margins::default(),
            output: None,
            row_height: None,
            prompt: None,
            direction: DirectionMode::Auto,
            text_align: TextAlignMode::Auto,
        }
    }
}

impl Layout {
    pub fn apply_file(&mut self, file: &LayoutFile) {
        if let Some(v) = file.preset {
            self.preset = v;
        }
        if let Some(v) = file.width {
            self.width = v;
        }
        if let Some(v) = file.height {
            self.height = Some(v);
        }
        if let Some(v) = file.lines {
            self.lines = v;
        }
        if let Some(v) = file.anchor {
            self.anchor = v;
        }
        if let Some(v) = &file.font {
            self.font = v.clone();
        }
        if let Some(v) = &file.font_fallback {
            self.font_fallback = v.iter().map(|entry| entry.trim().to_string()).collect();
        }
        if let Some(v) = file.font_size {
            self.font_size = v;
        }
        if let Some(v) = file.padding {
            self.padding = v;
        }
        if let Some(v) = file.border_width {
            self.border_width = v;
        }
        if let Some(v) = file.border_radius {
            self.border_radius = v;
        }
        if let Some(v) = file.background_opacity {
            self.background_opacity = v;
        }
        if let Some(v) = file.margins {
            self.margins = v;
        }
        if let Some(v) = &file.output {
            self.output = Some(v.clone());
        }
        if let Some(v) = file.row_height {
            self.row_height = Some(v);
        }
        if let Some(v) = &file.prompt {
            self.prompt = Some(v.clone());
        }
        if let Some(v) = file.direction {
            self.direction = v;
        }
        if let Some(v) = file.text_align {
            self.text_align = v;
        }
    }

    pub fn row_height(&self) -> f32 {
        self.row_height
            .unwrap_or_else(|| (self.font_size * 1.55).max(1.0))
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.lines == 0 {
            return Err("layout.lines must be at least 1".to_string());
        }
        if !(self.font_size > 0.0 && self.font_size.is_finite()) {
            return Err("layout.font_size must be positive".to_string());
        }
        // Match the .rasi clamp upper bound: absurd sizes would otherwise make
        // the glyph rasterizer allocate unbounded bitmaps.
        if self.font_size > 200.0 {
            return Err("layout.font_size must be at most 200".to_string());
        }
        if self.font.trim().is_empty() {
            return Err("layout.font must not be empty".to_string());
        }
        for (index, entry) in self.font_fallback.iter().enumerate() {
            if entry.trim().is_empty() {
                return Err(format!("layout.font_fallback[{index}] must not be empty"));
            }
        }
        if !(self.padding >= 0.0 && self.padding.is_finite()) {
            return Err("layout.padding must be non-negative".to_string());
        }
        if !(self.border_width >= 0.0 && self.border_width.is_finite()) {
            return Err("layout.border_width must be non-negative".to_string());
        }
        if !(self.border_radius >= 0.0 && self.border_radius.is_finite()) {
            return Err("layout.border_radius must be non-negative".to_string());
        }
        if !(0.0..=1.0).contains(&self.background_opacity) {
            return Err("layout.background_opacity must be between 0 and 1".to_string());
        }
        if let Some(h) = self.height {
            match h {
                Dimension::Px(v) | Dimension::Percent(v) if !(v > 0.0 && v.is_finite()) => {
                    return Err("layout.height must be positive".to_string());
                }
                _ => {}
            }
        }
        if let Some(rh) = self.row_height {
            if !(rh > 0.0 && rh.is_finite()) {
                return Err("layout.row_height must be positive".to_string());
            }
        }
        for (name, v) in [
            ("top", self.margins.top),
            ("right", self.margins.right),
            ("bottom", self.margins.bottom),
            ("left", self.margins.left),
        ] {
            if !v.is_finite() {
                return Err(format!("layout.margins.{name} must be finite"));
            }
        }
        Ok(())
    }

    /// Chrome direction resolved against a given locale (pure).
    pub fn chrome_direction_with_locale(&self, locale: Option<&str>) -> ChromeDirection {
        match self.direction {
            DirectionMode::Ltr => ChromeDirection::Ltr,
            DirectionMode::Rtl => ChromeDirection::Rtl,
            DirectionMode::Auto => {
                if locale.map(locale_is_rtl).unwrap_or(false) {
                    ChromeDirection::Rtl
                } else {
                    ChromeDirection::Ltr
                }
            }
        }
    }

    /// Chrome direction resolved against the process locale environment.
    pub fn chrome_direction(&self) -> ChromeDirection {
        self.chrome_direction_with_locale(locale_from_env().as_deref())
    }

    /// Apply command line overrides to a resolved layout.
    pub fn apply_cli(&mut self, cli: &Cli) -> Result<(), String> {
        if let Some(w) = &cli.width {
            self.width = Dimension::parse(w).map_err(|e| format!("--width: {e}"))?;
        }
        if let Some(a) = &cli.anchor {
            self.anchor = Anchor::parse(a).map_err(|e| format!("--anchor: {e}"))?;
        }
        if let Some(lines) = cli.lines {
            self.lines = lines;
        }
        if let Some(prompt) = &cli.prompt {
            self.prompt = Some(prompt.clone());
        }
        self.validate()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Colors {
    pub background: Color,
    pub foreground: Color,
    pub selection_background: Color,
    pub selection_foreground: Color,
    pub border: Color,
    pub highlight: Color,
}

impl Default for Colors {
    fn default() -> Self {
        Colors {
            background: Color::rgba(0x1e, 0x1e, 0x2e, 0xff),
            foreground: Color::rgba(0xcd, 0xd6, 0xf4, 0xff),
            selection_background: Color::rgba(0x45, 0x47, 0x5a, 0xff),
            selection_foreground: Color::rgba(0xcd, 0xd6, 0xf4, 0xff),
            border: Color::rgba(0x45, 0x47, 0x5a, 0xff),
            highlight: Color::rgba(0xf9, 0xe2, 0xaf, 0xff),
        }
    }
}

impl Colors {
    fn apply_file(&mut self, file: &ColorsFile) {
        if let Some(v) = file.background {
            self.background = v;
        }
        if let Some(v) = file.foreground {
            self.foreground = v;
        }
        if let Some(v) = file.selection_background {
            self.selection_background = v;
        }
        if let Some(v) = file.selection_foreground {
            self.selection_foreground = v;
        }
        if let Some(v) = file.border {
            self.border = v;
        }
        if let Some(v) = file.highlight {
            self.highlight = v;
        }
    }
}

// ---------------------------------------------------------------------------
// Runtime configuration
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct Config {
    pub default_mode: ModeId,
    pub terminal: Vec<String>,
    pub keymap: KeyMap,
    pub matching_mode: MatchMode,
    pub case_mode: CaseMode,
    pub colors: Colors,
    pub images: ImagesConfig,
    pub mouse: MouseConfig,
    pub history: HistoryConfig,
    pub wallpaper: WallpaperConfig,
    /// Configured mode order for Tab/Shift+Tab switching.
    pub mode_order: Vec<ModeId>,
    pub mode_switcher: bool,
    pub theme_rasi: Option<PathBuf>,
    pub combi: CombiConfig,
    pub script: ScriptConfig,
    /// Custom action slots keyed by slot number (1..=19).
    pub custom_actions: BTreeMap<u8, CommandTemplate>,
    base_layout: Layout,
    base_preset_explicit: bool,
    base_width_explicit: bool,
    base_height_explicit: bool,
    base_lines_explicit: bool,
    mode_layouts: BTreeMap<String, LayoutFile>,
    pub loaded_from: Option<PathBuf>,
}

impl Config {
    pub fn defaults() -> Self {
        Self::from_file(ConfigFile::default()).expect("default config is valid")
    }

    pub fn from_file_str(content: &str) -> Result<Self, String> {
        let file: ConfigFile =
            toml::from_str(content).map_err(|e| format!("invalid TOML config: {e}"))?;
        Self::from_file(file)
    }

    pub fn from_file(file: ConfigFile) -> Result<Self, String> {
        let mut base_layout = Layout::default();
        base_layout.apply_file(&file.layout);
        let base_preset_explicit = file.layout.preset.is_some();
        let base_width_explicit = file.layout.width.is_some();
        let base_height_explicit = file.layout.height.is_some();
        let base_lines_explicit = file.layout.lines.is_some();
        base_layout.validate().map_err(|e| format!("layout: {e}"))?;
        for (mode, overrides) in &file.modes {
            let mut layout = base_layout.clone();
            layout.apply_file(overrides);
            layout
                .validate()
                .map_err(|e| format!("modes.{mode}: {e}"))?;
        }
        let mut colors = Colors::default();
        colors.apply_file(&file.colors);

        let matching_mode = file.matching.mode.unwrap_or_default();
        let case_mode = file.matching.case.unwrap_or_default();
        let images = Self::resolve_images(&file.images)?;
        let mouse = Self::resolve_mouse(&file.mouse);
        let history = Self::resolve_history(&file.history);
        let wallpaper = Self::resolve_wallpaper(&file.wallpaper)?;
        let combi = Self::resolve_combi(&file.combi)?;
        let script = Self::resolve_script(&file.script)?;
        let custom_actions = Self::resolve_custom(&file.custom)?;
        let mut mode_order = match &file.general.modes {
            Some(raw) => Self::parse_mode_list(raw, "general.modes")?,
            None => vec![
                ModeId::Drun,
                ModeId::Run,
                ModeId::Images,
                ModeId::Filebrowser,
                ModeId::Window,
                ModeId::Ssh,
                ModeId::Combi,
            ],
        };
        if file.general.modes.is_none() && history.enabled {
            mode_order.push(ModeId::History);
        }
        if file.general.modes.is_none() && script.command.is_some() {
            mode_order.push(ModeId::Script);
        }
        let mode_switcher = file.general.mode_switcher.unwrap_or(false);
        let theme_rasi = file
            .general
            .theme_rasi
            .as_deref()
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .map(expand_configured_path);
        let default_mode = match file.general.default_mode.as_deref() {
            Some(raw) => Self::parse_mode(raw, "general.default_mode")?,
            None => ModeId::Drun,
        };
        let terminal_text = match file.general.terminal {
            Some(t) => t,
            None => std::env::var("TERMINAL")
                .ok()
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| "foot".to_string()),
        };
        let terminal = split_command_line(&terminal_text);
        if terminal.is_empty() {
            return Err("terminal command must not be empty".to_string());
        }

        let mut keymap = KeyMap::defaults();
        for (name, chords) in &file.keybindings {
            let action = Action::parse(name).map_err(|e| format!("keybindings.{name}: {e}"))?;
            let mut parsed = Vec::new();
            for raw in chords.clone().into_vec() {
                let chord = Chord::parse(&raw).map_err(|e| format!("keybindings.{name}: {e}"))?;
                parsed.push(chord);
            }
            keymap.set_action_bindings(action, parsed);
        }

        let mode_layouts = file.modes.clone();
        Ok(Config {
            default_mode,
            terminal,
            keymap,
            matching_mode,
            case_mode,
            colors,
            images,
            mouse,
            history,
            wallpaper,
            mode_order,
            mode_switcher,
            theme_rasi,
            combi,
            script,
            custom_actions,
            base_layout,
            base_preset_explicit,
            base_width_explicit,
            base_height_explicit,
            base_lines_explicit,
            mode_layouts,
            loaded_from: None,
        })
    }

    /// Load configuration following the standard discovery order.
    pub fn load(explicit: Option<&Path>) -> Result<Self, String> {
        if let Some(path) = explicit {
            let content = std::fs::read_to_string(path)
                .map_err(|e| format!("cannot read config file {}: {e}", path.display()))?;
            #[cfg(feature = "config-kdl")]
            {
                let is_kdl = path
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("kdl"));
                if is_kdl {
                    let file = crate::kdl::parse_config(&content)
                        .map_err(|e| format!("{}: {e}", path.display()))?;
                    let mut cfg =
                        Self::from_file(file).map_err(|e| format!("{}: {e}", path.display()))?;
                    cfg.loaded_from = Some(path.to_path_buf());
                    return Ok(cfg);
                }
            }
            let mut cfg =
                Self::from_file_str(&content).map_err(|e| format!("{}: {e}", path.display()))?;
            cfg.loaded_from = Some(path.to_path_buf());
            return Ok(cfg);
        }

        Self::load_from_dir(&xdg::config_home().join("foto"))
    }

    /// Load configuration from a specific config directory, following the standard
    /// discovery order: `config.toml`, then `config.kdl` (feature `config-kdl`),
    /// then built-in defaults.
    pub fn load_from_dir(dir: &Path) -> Result<Self, String> {
        let toml_path = dir.join("config.toml");
        if toml_path.is_file() {
            let content = std::fs::read_to_string(&toml_path)
                .map_err(|e| format!("cannot read config file {}: {e}", toml_path.display()))?;
            let mut cfg = Self::from_file_str(&content)
                .map_err(|e| format!("{}: {e}", toml_path.display()))?;
            cfg.loaded_from = Some(toml_path);
            return Ok(cfg);
        }

        #[cfg(feature = "config-kdl")]
        {
            let kdl_path = dir.join("config.kdl");
            if kdl_path.is_file() {
                let content = std::fs::read_to_string(&kdl_path)
                    .map_err(|e| format!("cannot read config file {}: {e}", kdl_path.display()))?;
                let file = crate::kdl::parse_config(&content)
                    .map_err(|e| format!("{}: {e}", kdl_path.display()))?;
                let mut cfg =
                    Self::from_file(file).map_err(|e| format!("{}: {e}", kdl_path.display()))?;
                cfg.loaded_from = Some(kdl_path);
                return Ok(cfg);
            }
        }

        Ok(Self::defaults())
    }

    /// Resolve `[mouse]` settings. Out-of-range values are clamped so a
    /// typo cannot make the pointer unusable.
    fn resolve_mouse(file: &MouseFile) -> MouseConfig {
        let defaults = MouseConfig::default();
        MouseConfig {
            hover_select: file.hover_select.unwrap_or(defaults.hover_select),
            double_click_ms: file
                .double_click_ms
                .unwrap_or(defaults.double_click_ms)
                .clamp(100, 2000),
            wheel_rows: file.wheel_rows.unwrap_or(defaults.wheel_rows).clamp(1, 50),
            wheel_grid_rows: file
                .wheel_grid_rows
                .unwrap_or(defaults.wheel_grid_rows)
                .clamp(1, 50),
        }
    }

    /// Resolve `[history]` settings. `max_entries` is clamped to 10..=1000;
    /// zero and absent both mean the package default of 100.
    fn resolve_history(file: &HistoryFile) -> HistoryConfig {
        let defaults = HistoryConfig::default();
        let max_entries = match file.max_entries {
            Some(0) => defaults.max_entries,
            Some(value) => (value as usize).clamp(
                crate::history::MIN_MAX_ENTRIES,
                crate::history::MAX_MAX_ENTRIES,
            ),
            None => defaults.max_entries,
        };
        HistoryConfig {
            enabled: file.enabled.unwrap_or(defaults.enabled),
            recents: file.recents.unwrap_or(defaults.recents),
            max_entries,
        }
    }

    fn resolve_images(file: &ImagesFile) -> Result<ImagesConfig, String> {
        let favorites = file
            .favorites
            .iter()
            .filter(|entry| !entry.trim().is_empty())
            .map(|entry| expand_configured_path(entry.trim()))
            .collect();
        let mut config = ImagesConfig {
            favorites,
            ..ImagesConfig::default()
        };
        if let Some(root) = &file.root {
            if !root.trim().is_empty() {
                config.root = Some(expand_configured_path(root.trim()));
            }
        }
        if let Some(recursive) = file.recursive {
            config.recursive = recursive;
        }
        if let Some(depth) = file.max_depth {
            if depth > 64 {
                return Err("images.max_depth must be at most 64".to_string());
            }
            config.max_depth = depth;
        }
        if let Some(columns) = file.columns {
            if !(1..=16).contains(&columns) {
                return Err("images.columns must be between 1 and 16".to_string());
            }
            config.columns = columns;
        }
        if let Some(width) = file.cell_width {
            if !(width.is_finite() && width >= 16.0) {
                return Err("images.cell_width must be at least 16 pixels".to_string());
            }
            config.cell_width = Some(width);
        }
        if let Some(aspect) = &file.aspect {
            config.aspect = parse_aspect(aspect).map_err(|e| format!("images.aspect: {e}"))?;
        }
        if let Some(show) = file.show_captions {
            config.show_captions = show;
        }
        if let Some(sort) = &file.sort {
            config.sort = SortMode::parse(sort)
                .ok_or_else(|| format!("images.sort: unknown sort mode '{sort}'"))?;
        }
        if let Some(mb) = file.cache_size_mb {
            config.cache_size_bytes = mb.saturating_mul(1024 * 1024);
        }
        if let Some(days) = file.cache_ttl_days {
            if days == 0 {
                return Err("images.cache_ttl_days must be at least 1".to_string());
            }
            config.cache_ttl = Duration::from_secs(days.saturating_mul(24 * 3600));
        }
        if let Some(bucket) = file.bucket {
            if !(64..=4096).contains(&bucket) {
                return Err("images.bucket must be between 64 and 4096".to_string());
            }
            config.bucket = bucket;
        }
        if let Some(bucket) = file.preview_bucket {
            if !(64..=8192).contains(&bucket) {
                return Err("images.preview_bucket must be between 64 and 8192".to_string());
            }
            config.preview_bucket = bucket;
        }
        if let Some(interval) = file.slideshow_interval {
            config.slideshow_interval = clamp_slideshow_interval(interval.0);
        }
        Ok(config)
    }

    fn resolve_wallpaper(file: &WallpaperFile) -> Result<WallpaperConfig, String> {
        let mut config = WallpaperConfig::default();
        if let Some(backend) = &file.backend {
            config.backend =
                WallpaperBackend::parse(backend).map_err(|e| format!("wallpaper.backend: {e}"))?;
        }
        if let Some(command) = &file.command {
            command.validate("wallpaper.command")?;
            config.command = Some(command.clone());
        }
        if config.backend == WallpaperBackend::Custom && config.command.is_none() {
            return Err(
                "wallpaper.command is required when wallpaper.backend = \"custom\"".to_string(),
            );
        }
        if let Some(output) = &file.output {
            if !output.trim().is_empty() {
                config.output = Some(output.trim().to_string());
            }
        }
        config.transition_type = file
            .transition_type
            .as_ref()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        if let Some(step) = file.transition_step {
            if step > 255 {
                return Err("wallpaper.transition_step must be at most 255".to_string());
            }
            config.transition_step = Some(step);
        }
        if let Some(fps) = file.transition_fps {
            if !(1..=240).contains(&fps) {
                return Err("wallpaper.transition_fps must be between 1 and 240".to_string());
            }
            config.transition_fps = Some(fps);
        }
        if let Some(duration) = file.transition_duration {
            if !(duration.is_finite() && duration > 0.0 && duration <= 60.0) {
                return Err("wallpaper.transition_duration must be in (0, 60] seconds".to_string());
            }
            config.transition_duration = Some(duration);
        }
        config.transition_bezier = file
            .transition_bezier
            .as_ref()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        config.resize_mode = file
            .resize_mode
            .as_ref()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        if let Some(outputs) = &file.outputs {
            config.outputs = outputs
                .iter()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
                .collect();
        }
        if let Some(mode) = &file.mode {
            let mode = mode.trim().to_ascii_lowercase();
            if !matches!(
                mode.as_str(),
                "fill" | "fit" | "stretch" | "center" | "tile"
            ) {
                return Err(format!(
                    "wallpaper.mode must be fill, fit, stretch, center, or tile (got '{mode}')"
                ));
            }
            config.mode = mode;
        }
        if let Some(color) = &file.color {
            let hex = color.trim().trim_start_matches('#');
            if !(hex.len() == 6 || hex.len() == 8) || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
                return Err("wallpaper.color must be a 6- or 8-digit hex color".to_string());
            }
            config.color = Some(hex.to_string());
        }
        if let Some(wait_ms) = file.wait_ms {
            if wait_ms > 5000 {
                return Err("wallpaper.wait_ms must be at most 5000".to_string());
            }
            config.wait_ms = wait_ms;
        }
        if let Some(mode) = &file.hyprpaper_mode {
            config.hyprpaper_mode = match mode.trim().to_ascii_lowercase().as_str() {
                "reload" | "modern" => HyprpaperMode::Reload,
                "compat" | "compatibility" | "legacy" => HyprpaperMode::Compat,
                other => {
                    return Err(format!(
                        "wallpaper.hyprpaper_mode must be 'reload' or 'compat' (got '{other}')"
                    ));
                }
            };
        }
        if let Some(args) = &file.wbg_args {
            config.wbg_args = args.clone();
        }
        if let Some(args) = &file.mpvpaper_args {
            config.mpvpaper_args = args.clone();
        }
        Ok(config)
    }

    fn parse_mode(raw: &str, field: &str) -> Result<ModeId, String> {
        let cleaned = raw.trim();
        if cleaned.is_empty() {
            return Err(format!("{field} must not be empty"));
        }
        ModeId::parse(&cleaned.to_ascii_lowercase()).ok_or_else(|| {
            format!(
                "{field}: unknown mode '{cleaned}' (expected drun, run, dmenu, images, filebrowser, wallpaper, window, ssh, combi, script, history)"
            )
        })
    }

    fn parse_mode_list(raw: &[String], field: &str) -> Result<Vec<ModeId>, String> {
        let mut modes = Vec::new();
        for entry in raw {
            let cleaned = entry.trim();
            if cleaned.is_empty() {
                continue;
            }
            let mode = Self::parse_mode(cleaned, field)?;
            if !modes.contains(&mode) {
                modes.push(mode);
            }
        }
        Ok(modes)
    }

    fn resolve_combi(file: &CombiFile) -> Result<CombiConfig, String> {
        let mut config = CombiConfig::default();
        if let Some(modes) = &file.modes {
            let parsed = Self::parse_mode_list(modes, "combi.modes")?;
            if parsed.is_empty() {
                return Err("combi.modes must contain at least one mode".to_string());
            }
            for mode in &parsed {
                if matches!(
                    mode,
                    ModeId::Combi | ModeId::Dmenu | ModeId::Script | ModeId::History
                ) {
                    return Err(format!("combi.modes cannot include '{}'", mode.as_str()));
                }
            }
            config.modes = parsed;
        }
        if let Some(badges) = file.badges {
            config.badges = badges;
        }
        for (key, value) in &file.caps {
            let token = key.trim();
            let Some(mode) = crate::matcher::combi_mode_token(token) else {
                return Err(format!(
                    "combi.caps.{token}: unknown mode '{token}' (expected drun, run, images, wallpaper, window, ssh, filebrowser, files, fb)"
                ));
            };
            let limit = match value {
                toml::Value::Integer(n) if *n >= 0 && (*n as u128) <= usize::MAX as u128 => {
                    *n as usize
                }
                toml::Value::Integer(n) => {
                    return Err(format!(
                        "combi.caps.{token} must be a non-negative integer (got {n})"
                    ));
                }
                other => {
                    return Err(format!(
                        "combi.caps.{token} must be a non-negative integer (got {other})"
                    ));
                }
            };
            if config.caps.contains_key(mode.as_str()) {
                return Err(format!(
                    "combi.caps.{token}: duplicate cap for mode '{}'",
                    mode.as_str()
                ));
            }
            config.caps.insert(mode.as_str().to_string(), limit);
        }
        Ok(config)
    }

    fn resolve_script(file: &ScriptFile) -> Result<ScriptConfig, String> {
        let mut config = ScriptConfig::default();
        if let Some(command) = &file.command {
            command.validate("script.command")?;
            config.command = Some(command.clone());
        }
        config.prompt = file
            .prompt
            .as_ref()
            .map(|prompt| prompt.trim().to_string())
            .filter(|prompt| !prompt.is_empty());
        Ok(config)
    }

    fn resolve_custom(
        file: &BTreeMap<String, CommandTemplate>,
    ) -> Result<BTreeMap<u8, CommandTemplate>, String> {
        let mut actions = BTreeMap::new();
        for (name, command) in file {
            let slot = match Action::parse(name) {
                Ok(Action::Custom(n)) => n,
                _ => {
                    return Err(format!(
                        "custom.{name}: expected a custom action slot name (custom-1..custom-19)"
                    ));
                }
            };
            command.validate(&format!("custom.{name}"))?;
            actions.insert(slot, command.clone());
        }
        Ok(actions)
    }

    /// Apply mapped `.rasi` theme values to the global layout and colors.
    #[cfg(feature = "rasi")]
    pub fn apply_rasi_theme(&mut self, theme: &crate::rasi::RasiTheme) -> Result<(), String> {
        if let Some(color) = theme.background {
            self.colors.background = color;
        }
        if let Some(color) = theme.foreground {
            self.colors.foreground = color;
        }
        if let Some(color) = theme.selection_background {
            self.colors.selection_background = color;
        }
        if let Some(color) = theme.selection_foreground {
            self.colors.selection_foreground = color;
        }
        if let Some(color) = theme.border {
            self.colors.border = color;
        }
        if let Some(color) = theme.highlight {
            self.colors.highlight = color;
        }
        if let Some(font) = &theme.font {
            self.base_layout.font = font.clone();
        }
        if let Some(size) = theme.font_size {
            if (4.0..=200.0).contains(&size) {
                self.base_layout.font_size = size;
            }
        }
        if let Some(padding) = theme.padding {
            self.base_layout.padding = padding;
        }
        if let Some(width) = theme.border_width {
            self.base_layout.border_width = width;
        }
        if let Some(radius) = theme.border_radius {
            self.base_layout.border_radius = radius;
        }
        if let Some(row_height) = theme.row_height {
            self.base_layout.row_height = Some(row_height);
        }
        if let Some(direction) = theme.direction {
            self.base_layout.direction = direction;
        }
        if let Some(text_align) = theme.text_align {
            self.base_layout.text_align = text_align;
        }
        if let Some(lines) = theme.lines {
            self.base_layout.lines = lines;
            self.base_lines_explicit = true;
        }
        if let Some(width) = theme.width {
            self.base_layout.width = width;
            self.base_width_explicit = true;
        }
        if let Some(height) = theme.height {
            self.base_layout.height = Some(height);
            self.base_height_explicit = true;
        }
        self.base_layout
            .validate()
            .map_err(|err| format!("theme: {err}"))?;
        Ok(())
    }

    /// Resolve the layout for a mode (global layout plus per-mode overrides).
    pub fn layout_for(&self, mode: &str) -> Result<Layout, String> {
        let mut layout = self.base_layout.clone();
        let overrides = self.mode_layouts.get(mode);
        // Image/filebrowser modes get browser-friendly defaults when the user
        // did not explicitly choose layout fields globally.
        if matches!(mode, "images" | "filebrowser") {
            let preset_override = overrides.and_then(|layout| layout.preset).is_some();
            if !preset_override && !self.base_preset_explicit {
                layout.preset = if mode == "images" {
                    Preset::GridSplit
                } else {
                    Preset::ListSplit
                };
            }
            if overrides.and_then(|layout| layout.width).is_none() && !self.base_width_explicit {
                layout.width = Dimension::Percent(80.0);
            }
            if overrides.and_then(|layout| layout.height).is_none() && !self.base_height_explicit {
                layout.height = Some(Dimension::Percent(70.0));
            }
            if overrides.and_then(|layout| layout.lines).is_none() && !self.base_lines_explicit {
                layout.lines = 6;
            }
        }
        if let Some(overrides) = overrides {
            layout.apply_file(overrides);
        }
        layout
            .validate()
            .map_err(|e| format!("layout for mode '{mode}': {e}"))?;
        Ok(layout)
    }
}

// ---------------------------------------------------------------------------
// Display helper for diagnostics
// ---------------------------------------------------------------------------

impl fmt::Display for Dimension {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Dimension::Px(v) => write!(f, "{v}px"),
            Dimension::Percent(p) => write!(f, "{p}%"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_colors() {
        assert_eq!(
            Color::parse("#89b4fa").unwrap(),
            Color::rgba(0x89, 0xb4, 0xfa, 0xff)
        );
        assert_eq!(
            Color::parse("#11223344").unwrap(),
            Color::rgba(0x11, 0x22, 0x33, 0x44)
        );
        assert_eq!(
            Color::parse("#abc").unwrap(),
            Color::rgba(0xaa, 0xbb, 0xcc, 0xff)
        );
        assert!(Color::parse("#12").is_err());
        assert!(Color::parse("nope").is_err());
        assert_eq!(
            Color::rgba(255, 255, 255, 255).with_opacity(0.5),
            Color::rgba(255, 255, 255, 128)
        );
    }

    #[test]
    fn parses_dimensions_and_anchors() {
        assert_eq!(Dimension::parse("50%").unwrap(), Dimension::Percent(50.0));
        assert_eq!(Dimension::parse("640").unwrap(), Dimension::Px(640.0));
        assert_eq!(Dimension::parse("640px").unwrap(), Dimension::Px(640.0));
        assert!(Dimension::parse("0").is_err());
        assert_eq!(Anchor::parse("northwest").unwrap(), Anchor::TopLeft);
        assert_eq!(Anchor::parse("5").unwrap(), Anchor::Right);
        assert_eq!(Anchor::parse("bottom-right").unwrap(), Anchor::BottomRight);
        assert!(Anchor::parse("somewhere").is_err());
    }

    #[test]
    fn defaults_are_valid() {
        let cfg = Config::defaults();
        let layout = cfg.layout_for("drun").unwrap();
        assert_eq!(layout.width, Dimension::Percent(50.0));
        assert_eq!(layout.lines, 8);
        assert_eq!(cfg.default_mode, ModeId::Drun);
        assert!(!cfg.terminal.is_empty());
        assert_eq!(
            cfg.layout_for("drun").unwrap().font,
            "JetBrainsMono Nerd Font"
        );
        assert_eq!(cfg.images.bucket, 512);
        assert_eq!(cfg.images.preview_bucket, 2048);
    }

    #[test]
    fn parses_full_config_and_per_mode_layouts() {
        let cfg = Config::from_file_str(
            r##"
            [general]
            default_mode = "images"
            terminal = "foot --hold"

            [layout]
            width = "50%"
            lines = 6
            anchor = "top"
            font = "monospace"
            font_size = 14
            padding = 10
            border_width = 0
            border_radius = 6
            background_opacity = 0.8
            margins = { top = 8, right = 0, bottom = 0, left = 0 }

            [colors]
            background = "#000000cc"
            foreground = "#ffffff"
            selection_background = "#123456"
            highlight = "#ff0000"

            [matching]
            mode = "prefix"
            case = "insensitive"

            [modes.images]
            preset = "grid-split"
            width = "80%"
            lines = 4

            [keybindings]
            accept = ["Enter", "ctrl+Return"]
            up = "ctrl+u"
            "custom-1" = ["ctrl+c"]
            "##,
        )
        .unwrap();
        let images = cfg.layout_for("images").unwrap();
        assert_eq!(images.preset, Preset::GridSplit);
        assert_eq!(images.width, Dimension::Percent(80.0));
        assert_eq!(images.lines, 4);
        assert_eq!(images.anchor, Anchor::Top);
        assert_eq!(images.margins.top, 8.0);
        let drun = cfg.layout_for("drun").unwrap();
        assert_eq!(drun.lines, 6);
        assert_eq!(cfg.matching_mode, MatchMode::Prefix);
        assert_eq!(cfg.case_mode, CaseMode::Insensitive);
        assert_eq!(cfg.terminal, vec!["foot", "--hold"]);
        assert_eq!(cfg.default_mode, ModeId::Images);
        assert_eq!(
            cfg.keymap.action_for(&Chord::parse("ctrl+Return").unwrap()),
            Some(Action::Accept)
        );
        assert_eq!(cfg.keymap.action_for(&Chord::parse("Up").unwrap()), None);
        assert_eq!(
            cfg.keymap.action_for(&Chord::parse("ctrl+u").unwrap()),
            Some(Action::Up)
        );
        assert_eq!(
            cfg.keymap.action_for(&Chord::parse("ctrl+c").unwrap()),
            Some(Action::Custom(1))
        );
    }

    #[test]
    fn cli_overrides_layout() {
        let mut layout = Layout::default();
        let cli = Cli::parse_from(
            [
                "--width", "60%", "--anchor", "bottom", "--lines", "3", "-p", "Hi",
            ]
            .iter()
            .map(|s| s.to_string()),
        )
        .unwrap();
        layout.apply_cli(&cli).unwrap();
        assert_eq!(layout.width, Dimension::Percent(60.0));
        assert_eq!(layout.anchor, Anchor::Bottom);
        assert_eq!(layout.lines, 3);
        assert_eq!(layout.prompt.as_deref(), Some("Hi"));
    }

    #[test]
    fn rejects_bad_config_values() {
        assert!(Config::from_file_str("[colors]\nbackground = \"nope\"").is_err());
        assert!(Config::from_file_str("[keybindings]\nbogus = [\"Enter\"]").is_err());
        assert!(Config::from_file_str("[keybindings]\naccept = [\"ctrl\"]").is_err());
        assert!(Config::from_file_str("[layout]\nlines = 0").is_err());
        assert!(Config::from_file_str("[layout]\nbackground_opacity = 2").is_err());
        // Absurd font sizes would make glyph rasterization allocate unbounded
        // bitmaps; the upper bound matches the .rasi theme clamp.
        assert!(Config::from_file_str("[layout]\nfont_size = 200").is_ok());
        let err = Config::from_file_str("[layout]\nfont_size = 200.5").unwrap_err();
        assert!(err.contains("at most 200"), "{err}");
        assert!(Config::from_file_str("[layout]\nfont_size = 0").is_err());
        assert!(Config::from_file_str("[layout]\nfont_size = -3").is_err());
    }

    #[test]
    fn rejects_unknown_and_empty_default_mode() {
        let err = Config::from_file_str("[general]\ndefault_mode = \"nope\"").unwrap_err();
        assert!(
            err.starts_with("general.default_mode: unknown mode 'nope'"),
            "unexpected error: {err}"
        );
        assert!(err.contains("wallpaper"), "unexpected error: {err}");
        assert_eq!(
            Config::from_file_str("[general]\ndefault_mode = \" \"").unwrap_err(),
            "general.default_mode must not be empty"
        );
        // "wallpaper" is a ModeId alias for images, matching the CLI.
        assert_eq!(
            Config::from_file_str("[general]\ndefault_mode = \"wallpaper\"")
                .unwrap()
                .default_mode,
            ModeId::Images
        );
        assert_eq!(
            Config::from_file_str("[general]\ndefault_mode = \"Images\"")
                .unwrap()
                .default_mode,
            ModeId::Images
        );
        let cfg =
            Config::from_file_str("[general]\nmodes = [\"wallpaper\", \"images\", \"drun\"]\n")
                .unwrap();
        assert_eq!(cfg.mode_order, vec![ModeId::Images, ModeId::Drun]);
    }

    #[test]
    fn command_template_validate_reports_consistent_errors() {
        assert_eq!(
            CommandTemplate::Shell("   ".to_string()).validate("wallpaper.command"),
            Err("wallpaper.command must not be empty".to_string())
        );
        assert_eq!(
            CommandTemplate::Args(vec![]).validate("script.command"),
            Err("script.command argv must start with a program".to_string())
        );
        assert_eq!(
            CommandTemplate::Args(vec![" ".to_string(), "x".to_string()])
                .validate("custom.custom-1"),
            Err("custom.custom-1 argv must start with a program".to_string())
        );
        assert!(CommandTemplate::Shell("swaybg -i {path}".to_string())
            .validate("wallpaper.command")
            .is_ok());
        assert!(
            CommandTemplate::Args(vec!["swaybg".to_string(), "{path}".to_string()])
                .validate("wallpaper.command")
                .is_ok()
        );
    }

    #[test]
    fn resolve_errors_use_consistent_labels() {
        assert_eq!(
            Config::from_file_str("[wallpaper]\ncommand = \"   \"").unwrap_err(),
            "wallpaper.command must not be empty"
        );
        assert_eq!(
            Config::from_file_str("[wallpaper]\ncommand = [\"  \"]").unwrap_err(),
            "wallpaper.command argv must start with a program"
        );
        assert_eq!(
            Config::from_file_str("[script]\ncommand = \"   \"").unwrap_err(),
            "script.command must not be empty"
        );
        assert_eq!(
            Config::from_file_str("[custom]\ncustom-1 = []").unwrap_err(),
            "custom.custom-1 argv must start with a program"
        );
        assert_eq!(
            Config::from_file_str("[custom]\ncustom-2 = \"  \"").unwrap_err(),
            "custom.custom-2 must not be empty"
        );
    }

    #[test]
    fn example_config_is_valid() {
        let cfg = Config::from_file_str(include_str!("../config.example.toml"))
            .expect("config.example.toml must stay valid");
        assert!(cfg.layout_for("drun").is_ok());
        assert!(cfg.layout_for("dmenu").is_ok());
        assert_eq!(
            cfg.keymap.action_for(&Chord::parse("ctrl+Tab").unwrap()),
            Some(Action::ModeNext)
        );
    }

    #[test]
    fn images_config_parses_and_validates() {
        let cfg = Config::from_file_str(
            r#"
            [images]
            favorites = ["~/Pictures", "/tmp/gallery"]
            root = "~/Wallpapers"
            recursive = false
            max_depth = 3
            columns = 5
            cell_width = 160
            aspect = "16:9"
            show_captions = false
            sort = "newest"
            cache_size_mb = 128
            cache_ttl_days = 7
            bucket = 128
            preview_bucket = 2048
            "#,
        )
        .unwrap();
        let images = &cfg.images;
        assert_eq!(images.favorites.len(), 2);
        assert_eq!(images.favorites[0], xdg::home().join("Pictures"));
        assert_eq!(images.favorites[1], PathBuf::from("/tmp/gallery"));
        assert_eq!(images.root, Some(xdg::home().join("Wallpapers")));
        assert!(!images.recursive);
        assert_eq!(images.max_depth, 3);
        assert_eq!(images.columns, 5);
        assert_eq!(images.cell_width, Some(160.0));
        assert!((images.aspect - 16.0 / 9.0).abs() < 1e-5);
        assert!(!images.show_captions);
        assert_eq!(images.sort, SortMode::Newest);
        assert_eq!(images.cache_size_bytes, 128 * 1024 * 1024);
        assert_eq!(images.cache_ttl, Duration::from_secs(7 * 24 * 3600));
        assert_eq!(images.bucket, 128);
        assert_eq!(images.preview_bucket, 2048);

        assert!(Config::from_file_str("[images]\ncolumns = 0").is_err());
        assert!(Config::from_file_str("[images]\ncolumns = 17").is_err());
        assert!(Config::from_file_str("[images]\naspect = \"abc\"").is_err());
        assert!(Config::from_file_str("[images]\naspect = \"0:9\"").is_err());
        assert!(Config::from_file_str("[images]\nsort = \"sideways\"").is_err());
        assert!(Config::from_file_str("[images]\nbucket = 16").is_err());
        assert!(Config::from_file_str("[images]\ncache_ttl_days = 0").is_err());
        assert!(Config::from_file_str("[images]\ncell_width = 4").is_err());
    }

    #[test]
    fn browser_modes_get_default_presets_and_sizes() {
        let cfg = Config::defaults();
        let images = cfg.layout_for("images").unwrap();
        assert_eq!(images.preset, Preset::GridSplit);
        assert_eq!(images.width, Dimension::Percent(80.0));
        assert_eq!(images.height, Some(Dimension::Percent(70.0)));
        assert_eq!(images.lines, 6);
        let files = cfg.layout_for("filebrowser").unwrap();
        assert_eq!(files.preset, Preset::ListSplit);
        // Regular modes keep the compact list defaults.
        let drun = cfg.layout_for("drun").unwrap();
        assert_eq!(drun.preset, Preset::List);
        assert_eq!(drun.width, Dimension::Percent(50.0));
        assert_eq!(drun.height, None);
        assert_eq!(drun.lines, 8);
    }

    #[test]
    fn explicit_global_layout_is_respected_by_browser_modes() {
        let cfg =
            Config::from_file_str("[layout]\npreset = \"list\"\nwidth = 640\nlines = 5\n").unwrap();
        let images = cfg.layout_for("images").unwrap();
        assert_eq!(images.preset, Preset::List);
        assert_eq!(images.width, Dimension::Px(640.0));
        assert_eq!(images.lines, 5);
        // Height was not set globally, so the browser default still applies.
        assert_eq!(images.height, Some(Dimension::Percent(70.0)));
    }

    #[test]
    fn parse_aspect_accepts_common_forms() {
        assert!((parse_aspect("16:9").unwrap() - 16.0 / 9.0).abs() < 1e-5);
        assert!((parse_aspect("4/3").unwrap() - 4.0 / 3.0).abs() < 1e-5);
        assert!((parse_aspect("1.5").unwrap() - 1.5).abs() < 1e-5);
        assert!(parse_aspect("0:1").is_err());
        assert!(parse_aspect("x").is_err());
    }

    #[test]
    fn wallpaper_config_parses_and_validates() {
        let cfg = Config::from_file_str(
            r##"
            [wallpaper]
            backend = "awww"
            output = "DP-1"
            transition_type = "grow"
            transition_step = 90
            transition_fps = 60
            transition_duration = 0.5
            transition_bezier = ".43,1.19,1,.4"
            resize_mode = "crop"
            outputs = ["DP-1", "HDMI-A-1"]
            mode = "fit"
            color = "#112233"
            wait_ms = 150
            hyprpaper_mode = "compat"
            wbg_args = ["--foo"]
            mpvpaper_args = ["-o", "fps=30"]
            "##,
        )
        .unwrap();
        let w = &cfg.wallpaper;
        assert_eq!(w.backend, WallpaperBackend::Awww);
        assert_eq!(w.output.as_deref(), Some("DP-1"));
        assert_eq!(w.transition_type.as_deref(), Some("grow"));
        assert_eq!(w.transition_step, Some(90));
        assert_eq!(w.transition_fps, Some(60));
        assert_eq!(w.transition_duration, Some(0.5));
        assert_eq!(w.transition_bezier.as_deref(), Some(".43,1.19,1,.4"));
        assert_eq!(w.resize_mode.as_deref(), Some("crop"));
        assert_eq!(w.outputs, vec!["DP-1", "HDMI-A-1"]);
        assert_eq!(w.mode, "fit");
        assert_eq!(w.color.as_deref(), Some("112233"));
        assert_eq!(w.wait_ms, 150);
        assert_eq!(w.hyprpaper_mode, HyprpaperMode::Compat);
        assert_eq!(w.wbg_args, vec!["--foo"]);
        assert_eq!(w.mpvpaper_args, vec!["-o", "fps=30"]);

        let defaults = Config::defaults();
        assert_eq!(defaults.wallpaper.backend, WallpaperBackend::Auto);
        assert_eq!(defaults.wallpaper.mode, "fill");
        assert_eq!(defaults.wallpaper.wait_ms, 120);
        assert_eq!(defaults.wallpaper.hyprpaper_mode, HyprpaperMode::Reload);
        assert!(defaults.wallpaper.command.is_none());
    }

    #[test]
    fn wallpaper_custom_command_and_validation() {
        let shell = Config::from_file_str(
            "[wallpaper]\nbackend = \"custom\"\ncommand = \"swaybg -i {path}\"",
        )
        .unwrap();
        assert_eq!(
            shell.wallpaper.command,
            Some(CommandTemplate::Shell("swaybg -i {path}".to_string()))
        );
        let argv = Config::from_file_str("[wallpaper]\ncommand = [\"swaybg\", \"-i\", \"{path}\"]")
            .unwrap();
        assert_eq!(
            argv.wallpaper.command,
            Some(CommandTemplate::Args(vec![
                "swaybg".to_string(),
                "-i".to_string(),
                "{path}".to_string()
            ]))
        );
        // Custom requires a command.
        assert!(Config::from_file_str("[wallpaper]\nbackend = \"custom\"").is_err());
        assert!(Config::from_file_str("[wallpaper]\ncommand = \"   \"").is_err());
        assert!(Config::from_file_str("[wallpaper]\ncommand = []").is_err());
        assert!(Config::from_file_str("[wallpaper]\nbackend = \"nope\"").is_err());
        assert!(Config::from_file_str("[wallpaper]\nmode = \"zoom\"").is_err());
        assert!(Config::from_file_str("[wallpaper]\ncolor = \"xyz\"").is_err());
        assert!(Config::from_file_str("[wallpaper]\nwait_ms = 6000").is_err());
        assert!(Config::from_file_str("[wallpaper]\ntransition_fps = 0").is_err());
        assert!(Config::from_file_str("[wallpaper]\ntransition_step = 999").is_err());
        assert!(Config::from_file_str("[wallpaper]\ntransition_duration = 0").is_err());
        assert!(Config::from_file_str("[wallpaper]\nhyprpaper_mode = \"weird\"").is_err());
    }

    #[cfg(feature = "config-kdl")]
    #[test]
    fn kdl_discovery_order_prefers_toml_then_kdl() {
        let dir = crate::test_root().join(format!("foto-config-kdl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("config.kdl"),
            "general {\n  default_mode \"images\"\n}\nlayout {\n  width \"640px\"\n  lines 4\n}\n",
        )
        .unwrap();
        let cfg = Config::load_from_dir(&dir).unwrap();
        assert_eq!(cfg.default_mode, ModeId::Images);
        assert_eq!(cfg.layout_for("drun").unwrap().lines, 4);
        assert!(cfg.loaded_from.as_ref().unwrap().ends_with("config.kdl"));
        // TOML wins when both files exist.
        std::fs::write(
            dir.join("config.toml"),
            "[general]\ndefault_mode = \"drun\"\n",
        )
        .unwrap();
        let cfg = Config::load_from_dir(&dir).unwrap();
        assert_eq!(cfg.default_mode, ModeId::Drun);
        assert!(cfg.loaded_from.as_ref().unwrap().ends_with("config.toml"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_m4_general_combi_script_and_custom_sections() {
        let cfg = Config::from_file_str(
            r##"
            [general]
            modes = ["drun", "run", "images"]
            mode_switcher = true
            theme_rasi = "~/themes/nord.rasi"

            [combi]
            modes = ["drun", "run"]
            badges = false

            [script]
            command = ["/tmp/modi.sh", "--flag"]
            prompt = "Demo"

            [custom]
            custom-1 = "cp {path} /tmp/copy"
            custom-2 = ["echo", "{path}"]
            "##,
        )
        .unwrap();
        assert_eq!(
            cfg.mode_order,
            vec![ModeId::Drun, ModeId::Run, ModeId::Images]
        );
        assert!(cfg.mode_switcher);
        assert_eq!(cfg.theme_rasi, Some(xdg::home().join("themes/nord.rasi")));
        assert_eq!(cfg.combi.modes, vec![ModeId::Drun, ModeId::Run]);
        assert!(!cfg.combi.badges);
        assert_eq!(
            cfg.script.command,
            Some(CommandTemplate::Args(vec![
                "/tmp/modi.sh".to_string(),
                "--flag".to_string()
            ]))
        );
        assert_eq!(cfg.script.prompt.as_deref(), Some("Demo"));
        assert_eq!(
            cfg.custom_actions.get(&1),
            Some(&CommandTemplate::Shell("cp {path} /tmp/copy".to_string()))
        );
        assert_eq!(
            cfg.custom_actions.get(&2),
            Some(&CommandTemplate::Args(vec![
                "echo".to_string(),
                "{path}".to_string()
            ]))
        );

        assert!(Config::from_file_str("[general]\nmodes = [\"nope\"]").is_err());
        assert!(Config::from_file_str("[combi]\nmodes = [\"window\"]").is_ok());
        assert!(Config::from_file_str("[combi]\nmodes = []").is_err());
        assert!(Config::from_file_str("[custom]\nbogus = \"true\"").is_err());
        assert!(Config::from_file_str("[script]\ncommand = \"   \"").is_err());
    }

    #[test]
    fn combi_modes_allow_window() {
        let cfg = Config::from_file_str("[combi]\nmodes = [\"window\", \"drun\"]").unwrap();
        assert_eq!(cfg.combi.modes, vec![ModeId::Window, ModeId::Drun]);
        for mode in ["combi", "dmenu", "script", "history"] {
            let err = Config::from_file_str(&format!("[combi]\nmodes = [\"{mode}\"]")).unwrap_err();
            assert_eq!(err, format!("combi.modes cannot include '{mode}'"));
        }
        let err = Config::from_file_str("[combi]\nmodes = []").unwrap_err();
        assert_eq!(err, "combi.modes must contain at least one mode");
    }

    #[test]
    fn combi_caps_parse_aliases_and_canonical_keys() {
        let cfg = Config::from_file_str(
            r##"
            [combi]
            modes = ["drun", "run", "filebrowser"]
            [combi.caps]
            drun = 50
            run = 0
            files = 3
            wallpaper = 2
            "##,
        )
        .unwrap();
        assert_eq!(cfg.combi.caps.get("drun"), Some(&50));
        assert_eq!(cfg.combi.caps.get("run"), Some(&0));
        assert_eq!(cfg.combi.caps.get("filebrowser"), Some(&3));
        assert_eq!(cfg.combi.caps.get("images"), Some(&2));
        assert_eq!(cfg.combi.caps.len(), 4);
        // Defaults: absent caps are unlimited and the map is empty.
        let cfg = Config::from_file_str("[combi]\nmodes = [\"drun\"]").unwrap();
        assert!(cfg.combi.caps.is_empty());
        let cfg = Config::from_file_str("[combi.caps]").unwrap();
        assert!(cfg.combi.caps.is_empty());
        // Inline table form also deserializes.
        let cfg = Config::from_file_str("[combi]\ncaps = { drun = 7 }").unwrap();
        assert_eq!(cfg.combi.caps.get("drun"), Some(&7));
    }

    #[test]
    fn combi_caps_errors_name_the_key() {
        for (body, needle) in [
            ("[combi.caps]\ncombi = 5", "combi.caps.combi"),
            ("[combi.caps]\ndmenu = 1", "combi.caps.dmenu"),
            ("[combi.caps]\nscript = 1", "combi.caps.script"),
            ("[combi.caps]\nhistory = 1", "combi.caps.history"),
            ("[combi.caps]\nnope = 1", "combi.caps.nope"),
            ("[combi.caps]\ndrun = -1", "combi.caps.drun"),
            ("[combi.caps]\ndrun = 1.5", "combi.caps.drun"),
            ("[combi.caps]\ndrun = \"x\"", "combi.caps.drun"),
            ("[combi.caps]\ndrun = true", "combi.caps.drun"),
            ("[combi.caps]\ndrun = [1]", "combi.caps.drun"),
        ] {
            let err = Config::from_file_str(body).expect_err(body);
            assert!(err.contains(needle), "{body}: {err}");
            assert!(
                err.contains("non-negative") || err.contains("unknown mode"),
                "{body}: {err}"
            );
        }
    }

    #[test]
    fn combi_caps_duplicate_alias_errors() {
        let err = Config::from_file_str("[combi.caps]\ndrun = 5\ndr = 10").unwrap_err();
        assert!(err.contains("duplicate cap"), "{err}");
        assert!(err.contains("combi.caps.dr"), "{err}");
        assert!(err.contains("drun"), "{err}");
        let err = Config::from_file_str("[combi.caps]\nimages = 1\nimg = 2").unwrap_err();
        assert!(err.contains("duplicate cap"), "{err}");
        assert!(err.contains("images"), "{err}");
    }

    #[test]
    fn mouse_section_parses_and_clamps() {
        // Defaults hold when the section is absent.
        let cfg = Config::defaults();
        assert_eq!(cfg.mouse, MouseConfig::default());
        assert!(!cfg.mouse.hover_select);
        assert_eq!(cfg.mouse.double_click_ms, 400);
        assert_eq!(cfg.mouse.wheel_rows, 3);
        assert_eq!(cfg.mouse.wheel_grid_rows, 1);

        let cfg = Config::from_file_str(
            "[mouse]\nhover_select = true\ndouble_click_ms = 250\nwheel_rows = 5\nwheel_grid_rows = 2\n",
        )
        .unwrap();
        assert_eq!(
            cfg.mouse,
            MouseConfig {
                hover_select: true,
                double_click_ms: 250,
                wheel_rows: 5,
                wheel_grid_rows: 2,
            }
        );

        let low = Config::from_file_str(
            "[mouse]\ndouble_click_ms = 50\nwheel_rows = 0\nwheel_grid_rows = 0\n",
        )
        .unwrap();
        assert_eq!(low.mouse.double_click_ms, 100);
        assert_eq!(low.mouse.wheel_rows, 1);
        assert_eq!(low.mouse.wheel_grid_rows, 1);

        let high = Config::from_file_str(
            "[mouse]\ndouble_click_ms = 5000\nwheel_rows = 99\nwheel_grid_rows = 51\n",
        )
        .unwrap();
        assert_eq!(high.mouse.double_click_ms, 2000);
        assert_eq!(high.mouse.wheel_rows, 50);
        assert_eq!(high.mouse.wheel_grid_rows, 50);

        // Invalid types are rejected by TOML deserialization.
        assert!(Config::from_file_str("[mouse]\nhover_select = \"yes\"").is_err());
        assert!(Config::from_file_str("[mouse]\nwheel_rows = -1").is_err());
    }

    #[test]
    fn locale_language_and_rtl_detection_tables() {
        // Extraction takes the language code before _ / . / @.
        assert_eq!(locale_language("ar_EG.UTF-8"), "ar");
        assert_eq!(locale_language("fa_IR"), "fa");
        assert_eq!(locale_language("ckb_IQ@euro"), "ckb");
        assert_eq!(locale_language("C.UTF-8"), "c");
        assert_eq!(locale_language("POSIX"), "posix");
        assert_eq!(locale_language("  he_IL  "), "he");

        for (locale, expected) in [
            ("ar_EG.UTF-8", true),
            ("ar", true),
            ("he_IL", true),
            ("fa_IR", true),
            ("ckb_IQ", true),
            ("iw_IL", true),
            ("ur_PK", true),
            ("ps_AF", true),
            ("sd_PK", true),
            ("ug_CN", true),
            ("yi_US", true),
            ("dv_MV", true),
            ("nqo_GN", true),
            ("syr", true),
            ("en_US.UTF-8", false),
            ("C", false),
            ("POSIX", false),
            ("sr_RS", false),
            ("", false),
        ] {
            assert_eq!(locale_is_rtl(locale), expected, "locale {locale:?}");
        }
    }

    #[test]
    fn chrome_direction_resolves_explicit_and_locale_auto() {
        let auto = Layout::default();
        assert_eq!(
            auto.chrome_direction_with_locale(Some("ar_EG.UTF-8")),
            ChromeDirection::Rtl
        );
        assert_eq!(
            auto.chrome_direction_with_locale(Some("en_US.UTF-8")),
            ChromeDirection::Ltr
        );
        assert_eq!(
            auto.chrome_direction_with_locale(None),
            ChromeDirection::Ltr
        );

        let ltr = Layout {
            direction: DirectionMode::Ltr,
            ..Layout::default()
        };
        assert_eq!(
            ltr.chrome_direction_with_locale(Some("ar_EG.UTF-8")),
            ChromeDirection::Ltr
        );

        let rtl = Layout {
            direction: DirectionMode::Rtl,
            ..Layout::default()
        };
        assert_eq!(
            rtl.chrome_direction_with_locale(Some("en_US.UTF-8")),
            ChromeDirection::Rtl
        );
    }

    #[test]
    fn chrome_direction_feature_gate() {
        let auto_ar = Layout::default();
        let explicit_rtl = Layout {
            direction: DirectionMode::Rtl,
            ..Layout::default()
        };
        let explicit_ltr = Layout {
            direction: DirectionMode::Ltr,
            ..Layout::default()
        };
        let auto_en = Layout::default();

        #[cfg(feature = "rtl")]
        {
            assert_eq!(
                ensure_chrome_direction_supported(&auto_ar, Some("ar_EG.UTF-8")),
                Ok(ChromeDirection::Rtl)
            );
            assert_eq!(
                ensure_chrome_direction_supported(&explicit_rtl, Some("en_US.UTF-8")),
                Ok(ChromeDirection::Rtl)
            );
        }
        #[cfg(not(feature = "rtl"))]
        {
            let resolved = ensure_chrome_direction_supported(&auto_ar, Some("ar_EG.UTF-8"))
                .expect_err("RTL chrome must be rejected without the rtl feature");
            assert!(resolved.contains("without the 'rtl' feature"), "{resolved}");
            assert!(resolved.contains("layout.direction"), "{resolved}");
            let explicit = ensure_chrome_direction_supported(&explicit_rtl, Some("en_US.UTF-8"))
                .expect_err("explicit rtl must be rejected without the rtl feature");
            assert!(explicit.contains("'rtl' feature"), "{explicit}");
            assert!(explicit.contains("layout.direction"), "{explicit}");
        }
        assert_eq!(
            ensure_chrome_direction_supported(&explicit_ltr, Some("ar_EG.UTF-8")),
            Ok(ChromeDirection::Ltr)
        );
        assert_eq!(
            ensure_chrome_direction_supported(&auto_en, Some("en_US.UTF-8")),
            Ok(ChromeDirection::Ltr)
        );
    }

    #[test]
    fn layout_direction_and_alignment_parse_and_validate() {
        let cfg = Config::defaults();
        assert_eq!(cfg.base_layout.direction, DirectionMode::Auto);
        assert_eq!(cfg.base_layout.text_align, TextAlignMode::Auto);
        assert!(cfg.base_layout.font_fallback.is_empty());

        let cfg = Config::from_file_str(
            "[layout]\ndirection = \"rtl\"\ntext_align = \"right\"\nfont_fallback = [\"Noto Naskh Arabic\", \"/tmp/f.ttf\"]\n",
        )
        .unwrap();
        assert_eq!(cfg.base_layout.direction, DirectionMode::Rtl);
        assert_eq!(cfg.base_layout.text_align, TextAlignMode::Right);
        assert_eq!(
            cfg.base_layout.font_fallback,
            vec!["Noto Naskh Arabic".to_string(), "/tmp/f.ttf".to_string()]
        );
        // Mode overrides accept the same keys independently.
        let cfg = Config::from_file_str(
            "[layout]\ndirection = \"ltr\"\n[modes.images]\ndirection = \"rtl\"\ntext_align = \"center\"\n",
        )
        .unwrap();
        assert_eq!(cfg.base_layout.direction, DirectionMode::Ltr);
        let images = cfg.layout_for("images").unwrap();
        assert_eq!(images.direction, DirectionMode::Rtl);
        assert_eq!(images.text_align, TextAlignMode::Center);

        let err = Config::from_file_str("[layout]\ndirection = \"sideways\"").unwrap_err();
        assert!(err.contains("direction"), "{err}");
        let err = Config::from_file_str("[layout]\ntext_align = \"justify\"").unwrap_err();
        assert!(err.contains("text_align"), "{err}");

        let err =
            Config::from_file_str("[layout]\nfont_fallback = [\"Noto\", \"  \"]").unwrap_err();
        assert!(err.contains("font_fallback[1]"), "{err}");
        assert!(err.contains("must not be empty"), "{err}");
        // Mode override validation names the mode.
        let err = Config::from_file_str("[modes.drun]\nfont_fallback = [\"\"]").unwrap_err();
        assert!(err.contains("modes.drun"), "{err}");
    }

    #[test]
    fn history_section_parses_clamps_and_controls_mode_order() {
        // Defaults hold when the section is absent.
        let cfg = Config::defaults();
        assert_eq!(cfg.history, HistoryConfig::default());
        assert!(cfg.history.enabled);
        assert!(!cfg.history.recents);
        assert_eq!(cfg.history.max_entries, 100);
        // Default Tab cycle appends History before Script once configured.
        let cfg = Config::from_file_str("[script]\ncommand = \"echo hi\"\n").unwrap();
        assert_eq!(
            cfg.mode_order,
            vec![
                ModeId::Drun,
                ModeId::Run,
                ModeId::Images,
                ModeId::Filebrowser,
                ModeId::Window,
                ModeId::Ssh,
                ModeId::Combi,
                ModeId::History,
                ModeId::Script,
            ]
        );
        // Disabling history removes it from the default cycle.
        let cfg = Config::from_file_str("[history]\nenabled = false\n").unwrap();
        assert!(!cfg.history.enabled);
        assert!(!cfg.mode_order.contains(&ModeId::History));

        let cfg = Config::from_file_str(
            "[general]\nmodes = [\"history\", \"drun\"]\n[history]\nrecents = true\nmax_entries = 250\n",
        )
        .unwrap();
        assert_eq!(cfg.mode_order, vec![ModeId::History, ModeId::Drun]);
        assert_eq!(
            cfg.history,
            HistoryConfig {
                enabled: true,
                recents: true,
                max_entries: 250,
            }
        );
        // Clamp low and high; 0 falls back to the default.
        let low = Config::from_file_str("[history]\nmax_entries = 1\n").unwrap();
        assert_eq!(low.history.max_entries, 10);
        let high = Config::from_file_str("[history]\nmax_entries = 5000\n").unwrap();
        assert_eq!(high.history.max_entries, 1000);
        let zero = Config::from_file_str("[history]\nmax_entries = 0\n").unwrap();
        assert_eq!(zero.history.max_entries, 100);

        assert_eq!(
            Config::from_file_str("[general]\ndefault_mode = \"history\"")
                .unwrap()
                .default_mode,
            ModeId::History
        );
        let err = Config::from_file_str("[combi]\nmodes = [\"history\"]").unwrap_err();
        assert_eq!(err, "combi.modes cannot include 'history'");
        // The copy action is bindable and replaces the ctrl+c default.
        let cfg = Config::from_file_str("[keybindings]\ncopy = [\"ctrl+shift+c\"]\n").unwrap();
        assert_eq!(
            cfg.keymap
                .action_for(&Chord::parse("ctrl+shift+c").unwrap()),
            Some(Action::Copy)
        );
        assert_eq!(
            cfg.keymap.action_for(&Chord::parse("ctrl+c").unwrap()),
            None
        );
    }

    #[test]
    fn history_section_rejects_bad_types() {
        assert!(Config::from_file_str("[history]\nenabled = \"yes\"").is_err());
        assert!(Config::from_file_str("[history]\nrecents = 1").is_err());
        assert!(Config::from_file_str("[history]\nmax_entries = -5").is_err());
    }
}

/// Minimum slideshow interval (config clamp lower bound).
pub const SLIDESHOW_MIN: Duration = Duration::from_millis(500);
/// Maximum slideshow interval (config clamp upper bound).
pub const SLIDESHOW_MAX: Duration = Duration::from_secs(3600);
/// Default slideshow interval.
pub const SLIDESHOW_DEFAULT: Duration = Duration::from_secs(5);

/// Parse a slideshow interval: integer seconds (`5`) or a duration string
/// (`5s`, `500ms`, `1m`, `1h`). Fractional values are rejected.
pub fn parse_interval_ms(input: &str) -> Result<u64, String> {
    let text = input.trim();
    if text.is_empty() {
        return Err(format!("invalid slideshow interval '{input}'"));
    }
    let (digits, multiplier) = if let Some(rest) = text.strip_suffix("ms") {
        (rest, 1u64)
    } else if let Some(rest) = text.strip_suffix('s') {
        (rest, 1000u64)
    } else if let Some(rest) = text.strip_suffix('m') {
        (rest, 60_000u64)
    } else if let Some(rest) = text.strip_suffix('h') {
        (rest, 3_600_000u64)
    } else {
        (text, 1000u64)
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("invalid slideshow interval '{input}'"));
    }
    let value: u64 = digits
        .parse()
        .map_err(|_| format!("invalid slideshow interval '{input}'"))?;
    Ok(value.saturating_mul(multiplier))
}

/// Clamp an interval to 500 ms..=3600 s.
pub fn clamp_slideshow_interval(duration: Duration) -> Duration {
    duration.clamp(SLIDESHOW_MIN, SLIDESHOW_MAX)
}

/// Raw `slideshow_interval` value: accepts TOML integer seconds or a duration
/// string like `"5s"` / `"500ms"` (rejects floats and negatives).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlideshowInterval(pub Duration);

impl<'de> Deserialize<'de> for SlideshowInterval {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Int(i64),
            Float(f64),
            Str(String),
        }
        let parse_err =
            || de::Error::custom("expected integer seconds or a duration like '5s' or '500ms'");
        match Raw::deserialize(deserializer)? {
            Raw::Int(secs) if secs >= 0 => Ok(SlideshowInterval(Duration::from_secs(secs as u64))),
            Raw::Int(_) => Err(parse_err()),
            Raw::Float(value) => {
                let _ = value;
                Err(parse_err())
            }
            Raw::Str(text) => parse_interval_ms(&text)
                .map(|ms| SlideshowInterval(Duration::from_millis(ms)))
                .map_err(|_| parse_err()),
        }
    }
}

#[cfg(test)]
mod slideshow_interval_tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn parse_interval_forms() {
        assert_eq!(parse_interval_ms("5"), Ok(5000));
        assert_eq!(parse_interval_ms("5s"), Ok(5000));
        assert_eq!(parse_interval_ms("500ms"), Ok(500));
        assert_eq!(parse_interval_ms("1m"), Ok(60_000));
        assert_eq!(parse_interval_ms("1h"), Ok(3_600_000));
        assert_eq!(parse_interval_ms(" 7s "), Ok(7000));
        for bad in ["fast", "-1", "0.5", "5x", "", "s", "5 s"] {
            assert!(parse_interval_ms(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn interval_clamp() {
        assert_eq!(
            clamp_slideshow_interval(Duration::from_millis(0)),
            SLIDESHOW_MIN
        );
        assert_eq!(
            clamp_slideshow_interval(Duration::from_millis(100)),
            SLIDESHOW_MIN
        );
        assert_eq!(
            clamp_slideshow_interval(Duration::from_secs(9999)),
            SLIDESHOW_MAX
        );
        assert_eq!(
            clamp_slideshow_interval(Duration::from_secs(5)),
            Duration::from_secs(5)
        );
    }

    #[test]
    fn toml_slideshow_interval_int_and_string() {
        let config = Config::from_file_str("[images]\nslideshow_interval = 3\n").unwrap();
        assert_eq!(config.images.slideshow_interval, Duration::from_secs(3));
        let config = Config::from_file_str("[images]\nslideshow_interval = \"500ms\"\n").unwrap();
        assert_eq!(config.images.slideshow_interval, Duration::from_millis(500));
        let config = Config::from_file_str("[images]\nslideshow_interval = \"0s\"\n").unwrap();
        assert_eq!(config.images.slideshow_interval, SLIDESHOW_MIN);
        let config = Config::from_file_str("[images]\nslideshow_interval = 9999\n").unwrap();
        assert_eq!(config.images.slideshow_interval, SLIDESHOW_MAX);
        let config = Config::from_file_str("[images]\nroot = \"/tmp\"\n").unwrap();
        assert_eq!(config.images.slideshow_interval, SLIDESHOW_DEFAULT);
        let err = Config::from_file_str("[images]\nslideshow_interval = \"fast\"\n").unwrap_err();
        assert!(
            err.contains("expected integer seconds or a duration like '5s' or '500ms'"),
            "{err}"
        );
        let err = Config::from_file_str("[images]\nslideshow_interval = 0.5\n").unwrap_err();
        assert!(
            err.contains("expected integer seconds or a duration like '5s' or '500ms'"),
            "{err}"
        );
        let err = Config::from_file_str("[images]\nslideshow_interval = -1\n").unwrap_err();
        assert!(
            err.contains("expected integer seconds or a duration like '5s' or '500ms'"),
            "{err}"
        );
    }
}
