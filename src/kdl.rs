//! KDL configuration fallback (feature `config-kdl`).
//!
//! A compact subset of KDL is parsed into the same `ConfigFile` schema as
//! TOML so both formats produce equivalent behaviour.

use crate::config::{
    ChordList, Color, ColorsFile, CombiFile, CommandTemplate, ConfigFile, GeneralFile, HistoryFile,
    ImagesFile, LayoutFile, Margins, MatchingFile, MouseFile, ScriptFile, WallpaperFile,
};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq)]
enum Value {
    String(String),
    Bare(String),
    Number(f64),
    Bool(bool),
    Null,
    Array(Vec<Value>),
}

#[derive(Debug, Clone)]
struct Node {
    name: String,
    args: Vec<Value>,
    props: BTreeMap<String, Value>,
    children: Vec<Node>,
}

impl Node {
    fn arg(&self, index: usize) -> Option<&Value> {
        self.args.get(index)
    }

    fn child(&self, name: &str) -> Option<&Node> {
        self.children.iter().rev().find(|node| node.name == name)
    }
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
}

impl Parser {
    fn new(input: &str) -> Self {
        Parser {
            chars: input.chars().collect(),
            pos: 0,
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<char> {
        self.chars.get(self.pos + offset).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += 1;
        Some(ch)
    }

    fn skip_ws_and_comments(&mut self) {
        loop {
            while self.peek().is_some_and(char::is_whitespace) {
                self.pos += 1;
            }
            if self.peek() == Some('/') && self.peek_at(1) == Some('/') {
                while let Some(ch) = self.bump() {
                    if ch == '\n' {
                        break;
                    }
                }
                continue;
            }
            if self.peek() == Some('/') && self.peek_at(1) == Some('*') {
                self.pos += 2;
                while self.pos < self.chars.len() {
                    if self.peek() == Some('*') && self.peek_at(1) == Some('/') {
                        self.pos += 2;
                        break;
                    }
                    self.pos += 1;
                }
                continue;
            }
            break;
        }
    }

    fn skip_horizontal(&mut self) {
        while self.peek() == Some(' ') || self.peek() == Some('\t') {
            self.pos += 1;
        }
    }

    fn parse_string(&mut self) -> Result<String, String> {
        let quote = self.bump().ok_or("unexpected end of input")?;
        let mut out = String::new();
        while let Some(ch) = self.bump() {
            if ch == quote {
                return Ok(out);
            }
            if ch == '\\' {
                let escaped = self.bump().ok_or("unterminated escape")?;
                match escaped {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'r' => out.push('\r'),
                    '\\' => out.push('\\'),
                    '"' => out.push('"'),
                    '\'' => out.push('\''),
                    other => out.push(other),
                }
            } else {
                out.push(ch);
            }
        }
        Err("unterminated string in KDL".to_string())
    }

    fn parse_bare_token(&mut self) -> String {
        let mut out = String::new();
        while let Some(ch) = self.peek() {
            if ch.is_whitespace()
                || matches!(ch, ';' | '{' | '}' | '=' | ',' | '[' | ']' | '(' | ')')
            {
                break;
            }
            out.push(ch);
            self.pos += 1;
        }
        out
    }

    fn parse_value(&mut self) -> Result<Value, String> {
        self.skip_horizontal();
        match self.peek() {
            Some('"') | Some('\'') => Ok(Value::String(self.parse_string()?)),
            Some('[') => {
                self.pos += 1;
                let mut values = Vec::new();
                loop {
                    self.skip_ws_and_comments();
                    if self.peek() == Some(']') {
                        self.pos += 1;
                        break;
                    }
                    if self.peek().is_none() {
                        return Err("unterminated array in KDL".to_string());
                    }
                    values.push(self.parse_value()?);
                    self.skip_ws_and_comments();
                    if self.peek() == Some(',') {
                        self.pos += 1;
                    }
                }
                Ok(Value::Array(values))
            }
            Some('#') => {
                let token = self.parse_bare_token();
                match token.as_str() {
                    "#true" => Ok(Value::Bool(true)),
                    "#false" => Ok(Value::Bool(false)),
                    "#null" => Ok(Value::Null),
                    other => Err(format!("invalid KDL keyword '{other}'")),
                }
            }
            Some(_) => {
                let token = self.parse_bare_token();
                match token.as_str() {
                    "true" => Ok(Value::Bool(true)),
                    "false" => Ok(Value::Bool(false)),
                    "null" => Ok(Value::Null),
                    _ => {
                        let cleaned = token.replace('_', "");
                        if let Ok(number) = cleaned.parse::<f64>() {
                            Ok(Value::Number(number))
                        } else {
                            Ok(Value::Bare(token))
                        }
                    }
                }
            }
            None => Err("unexpected end of KDL value".to_string()),
        }
    }

    fn parse_nodes(&mut self, in_block: bool) -> Result<Vec<Node>, String> {
        let mut nodes = Vec::new();
        loop {
            self.skip_ws_and_comments();
            if self.peek().is_none() {
                if in_block {
                    return Err("unterminated KDL block".to_string());
                }
                break;
            }
            if self.peek() == Some('}') {
                if in_block {
                    self.pos += 1;
                    break;
                }
                return Err("unexpected '}' in KDL".to_string());
            }
            if self.peek() == Some(';') {
                self.pos += 1;
                continue;
            }
            nodes.push(self.parse_node()?);
        }
        Ok(nodes)
    }

    fn parse_node(&mut self) -> Result<Node, String> {
        let name = if self.peek() == Some('"') || self.peek() == Some('\'') {
            self.parse_string()?
        } else {
            let name = self.parse_bare_token();
            if name.is_empty() {
                return Err(format!(
                    "expected KDL node name near character {}",
                    self.pos
                ));
            }
            name
        };
        let mut args = Vec::new();
        let mut props = BTreeMap::new();
        let mut children = Vec::new();
        loop {
            self.skip_horizontal();
            match self.peek() {
                None | Some('\n') | Some('\r') | Some(';') | Some('}') => {
                    if self.peek() == Some(';') {
                        self.pos += 1;
                    }
                    break;
                }
                Some('{') => {
                    self.pos += 1;
                    children = self.parse_nodes(true)?;
                    break;
                }
                Some('=') => {
                    self.pos += 1;
                    let value = self.parse_value()?;
                    if let Some(Value::Bare(key)) = args.pop() {
                        props.insert(key, value);
                    } else {
                        return Err("KDL property without a name".to_string());
                    }
                }
                Some(',') => {
                    self.pos += 1;
                }
                Some(_) => {
                    let value = self.parse_value()?;
                    args.push(value);
                }
            }
        }
        Ok(Node {
            name,
            args,
            props,
            children,
        })
    }
}

fn value_string(value: &Value) -> Result<String, String> {
    match value {
        Value::String(value) | Value::Bare(value) => Ok(value.clone()),
        Value::Number(value) => {
            if value.fract() == 0.0 {
                Ok(format!("{value:.0}"))
            } else {
                Ok(value.to_string())
            }
        }
        Value::Bool(value) => Ok(value.to_string()),
        other => Err(format!("expected a string value, got {other:?}")),
    }
}

fn value_bool(value: &Value) -> Result<bool, String> {
    match value {
        Value::Bool(value) => Ok(*value),
        Value::Bare(value) => match value.as_str() {
            "true" => Ok(true),
            "false" => Ok(false),
            other => Err(format!("expected a boolean, got '{other}'")),
        },
        other => Err(format!("expected a boolean, got {other:?}")),
    }
}

fn value_number(value: &Value) -> Result<f64, String> {
    match value {
        Value::Number(value) => Ok(*value),
        Value::Bare(value) => value
            .replace('_', "")
            .parse::<f64>()
            .map_err(|_| format!("expected a number, got '{value}'")),
        other => Err(format!("expected a number, got {other:?}")),
    }
}

fn node_strings(node: &Node) -> Result<Vec<String>, String> {
    let mut values = Vec::new();
    for arg in &node.args {
        match arg {
            Value::Array(items) => {
                for item in items {
                    values.push(value_string(item)?);
                }
            }
            other => values.push(value_string(other)?),
        }
    }
    Ok(values)
}

fn opt_string(node: &Node, name: &str) -> Result<Option<String>, String> {
    if let Some(value) = node.props.get(name) {
        return Ok(Some(value_string(value)?));
    }
    match node.child(name) {
        Some(child) => match child.arg(0) {
            Some(value) => Ok(Some(value_string(value)?)),
            None => Ok(None),
        },
        None => Ok(None),
    }
}

fn opt_bool(node: &Node, name: &str) -> Result<Option<bool>, String> {
    if let Some(value) = node.props.get(name) {
        return Ok(Some(value_bool(value)?));
    }
    match node.child(name) {
        Some(child) => match child.arg(0) {
            Some(value) => Ok(Some(value_bool(value)?)),
            None => Ok(None),
        },
        None => Ok(None),
    }
}

/// Slideshow interval: integer/float seconds (0.5 -> 500 ms) or a duration
/// string such as "5s" / "500ms".
fn opt_interval(node: &Node, name: &str) -> Result<Option<std::time::Duration>, String> {
    let value = if let Some(value) = node.props.get(name) {
        Some(value)
    } else {
        match node.child(name) {
            Some(child) => child.arg(0),
            None => None,
        }
    };
    let Some(value) = value else {
        return Ok(None);
    };
    match value {
        Value::Number(n) if n.is_finite() && *n >= 0.0 => {
            Ok(Some(std::time::Duration::from_secs_f64(*n)))
        }
        Value::Bare(text) | Value::String(text) => crate::config::parse_interval_ms(text)
            .map(|ms| Some(std::time::Duration::from_millis(ms)))
            .map_err(|_| {
                "images.slideshow_interval: expected integer seconds or a duration like '5s' or '500ms'"
                    .to_string()
            }),
        other => Err(format!(
            "images.slideshow_interval: expected integer seconds or a duration like '5s' or '500ms', got {other:?}"
        )),
    }
}

fn opt_number(node: &Node, name: &str) -> Result<Option<f64>, String> {
    if let Some(value) = node.props.get(name) {
        return Ok(Some(value_number(value)?));
    }
    match node.child(name) {
        Some(child) => match child.arg(0) {
            Some(value) => Ok(Some(value_number(value)?)),
            None => Ok(None),
        },
        None => Ok(None),
    }
}

fn parse_layout(node: Option<&Node>) -> Result<LayoutFile, String> {
    let mut layout = LayoutFile::default();
    let Some(node) = node else {
        return Ok(layout);
    };
    if let Some(value) = opt_string(node, "preset")? {
        layout.preset = Some(match value.as_str() {
            "list" => crate::config::Preset::List,
            "grid" => crate::config::Preset::Grid,
            "list-split" => crate::config::Preset::ListSplit,
            "grid-split" => crate::config::Preset::GridSplit,
            other => {
                return Err(format!(
                    "layout.preset: unknown preset '{other}' (expected list, grid, list-split, grid-split)"
                ))
            }
        });
    }
    if let Some(value) = opt_string(node, "width")? {
        layout.width = Some(
            crate::config::Dimension::parse(&value)
                .map_err(|err| format!("layout.width: {err}"))?,
        );
    }
    if let Some(value) = opt_string(node, "height")? {
        layout.height = Some(
            crate::config::Dimension::parse(&value)
                .map_err(|err| format!("layout.height: {err}"))?,
        );
    }
    if let Some(value) = opt_number(node, "lines")? {
        layout.lines = Some(value as usize);
    }
    if let Some(value) = opt_string(node, "anchor")? {
        layout.anchor = Some(
            value
                .parse()
                .map_err(|err| format!("layout.anchor: {err}"))?,
        );
    }
    layout.font = opt_string(node, "font")?;
    layout.font_size = opt_number(node, "font_size")?.map(|value| value as f32);
    layout.padding = opt_number(node, "padding")?.map(|value| value as f32);
    layout.border_width = opt_number(node, "border_width")?.map(|value| value as f32);
    layout.border_radius = opt_number(node, "border_radius")?.map(|value| value as f32);
    layout.background_opacity = opt_number(node, "background_opacity")?.map(|value| value as f32);
    layout.row_height = opt_number(node, "row_height")?.map(|value| value as f32);
    layout.output = opt_string(node, "output")?;
    layout.prompt = opt_string(node, "prompt")?;
    if let Some(value) = opt_string(node, "direction")? {
        layout.direction = Some(
            crate::config::DirectionMode::parse(&value)
                .map_err(|err| format!("layout.direction: {err}"))?,
        );
    }
    if let Some(value) = opt_string(node, "text_align")? {
        layout.text_align = Some(
            crate::config::TextAlignMode::parse(&value)
                .map_err(|err| format!("layout.text_align: {err}"))?,
        );
    }
    if let Some(child) = node.child("font_fallback") {
        layout.font_fallback = Some(node_strings(child)?);
    }
    if let Some(margins) = node.child("margins") {
        layout.margins = Some(Margins {
            top: opt_number(margins, "top")?.unwrap_or(0.0) as f32,
            right: opt_number(margins, "right")?.unwrap_or(0.0) as f32,
            bottom: opt_number(margins, "bottom")?.unwrap_or(0.0) as f32,
            left: opt_number(margins, "left")?.unwrap_or(0.0) as f32,
        });
    }
    Ok(layout)
}

fn parse_color_opt(node: &Node, name: &str) -> Result<Option<Color>, String> {
    match opt_string(node, name)? {
        Some(value) => Color::parse(&value)
            .map(Some)
            .map_err(|err| format!("colors.{name}: {err}")),
        None => Ok(None),
    }
}

fn parse_command(node: &Node) -> Result<CommandTemplate, String> {
    let strings = node_strings(node)?;
    if strings.is_empty() {
        return Err(format!("{} command must not be empty", node.name));
    }
    if strings.len() == 1 && !matches!(node.arg(0), Some(Value::Array(_))) {
        Ok(CommandTemplate::Shell(strings[0].clone()))
    } else {
        Ok(CommandTemplate::Args(strings))
    }
}

/// Parse `combi { caps { drun 50; run 0 } }` into raw TOML-like values so
/// resolve_combi validates keys/values uniformly for TOML and KDL.
fn parse_combi_caps(node: &Node) -> Result<BTreeMap<String, toml::Value>, String> {
    let mut caps = BTreeMap::new();
    let Some(child) = node.child("caps") else {
        return Ok(caps);
    };
    for entry in &child.children {
        let value = entry
            .arg(0)
            .ok_or_else(|| format!("combi.caps.{} requires a value", entry.name))?;
        let coerced = match value {
            Value::Number(n) if n.fract() == 0.0 && n.is_finite() => {
                toml::Value::Integer(*n as i64)
            }
            Value::String(s) => toml::Value::String(s.clone()),
            other => toml::Value::String(value_string(other)?),
        };
        caps.insert(entry.name.clone(), coerced);
    }
    Ok(caps)
}

/// Parse KDL text into the shared `ConfigFile` schema.
pub fn parse_config(input: &str) -> Result<ConfigFile, String> {
    let mut parser = Parser::new(input);
    let nodes = parser.parse_nodes(false)?;
    let mut file = ConfigFile::default();
    for node in &nodes {
        match node.name.as_str() {
            "general" => {
                file.general = GeneralFile {
                    default_mode: opt_string(node, "default_mode")?,
                    terminal: opt_string(node, "terminal")?,
                    modes: match node.child("modes") {
                        Some(child) => Some(node_strings(child)?),
                        None => None,
                    },
                    mode_switcher: opt_bool(node, "mode_switcher")?,
                    theme_rasi: opt_string(node, "theme_rasi")?,
                };
            }
            "layout" => file.layout = parse_layout(Some(node))?,
            "colors" => {
                file.colors = ColorsFile {
                    background: parse_color_opt(node, "background")?,
                    foreground: parse_color_opt(node, "foreground")?,
                    selection_background: parse_color_opt(node, "selection_background")?,
                    selection_foreground: parse_color_opt(node, "selection_foreground")?,
                    border: parse_color_opt(node, "border")?,
                    highlight: parse_color_opt(node, "highlight")?,
                };
            }
            "matching" => {
                let mode = match opt_string(node, "mode")? {
                    Some(value) => Some(crate::matcher::MatchMode::parse(&value).ok_or_else(|| {
                        format!(
                            "matching.mode: unknown matching mode '{value}' (expected fuzzy, prefix, exact, regex)"
                        )
                    })?),
                    None => None,
                };
                let case = match opt_string(node, "case")? {
                    Some(value) => Some(match value.as_str() {
                        "smart" => crate::matcher::CaseMode::Smart,
                        "sensitive" => crate::matcher::CaseMode::Sensitive,
                        "insensitive" => crate::matcher::CaseMode::Insensitive,
                        other => {
                            return Err(format!(
                                "matching.case: unknown case mode '{other}' (expected smart, sensitive, insensitive)"
                            ))
                        }
                    }),
                    None => None,
                };
                file.matching = MatchingFile { mode, case };
            }
            "images" => {
                let mut images = ImagesFile::default();
                if let Some(child) = node.child("favorites") {
                    images.favorites = node_strings(child)?;
                }
                images.root = opt_string(node, "root")?;
                images.recursive = opt_bool(node, "recursive")?;
                images.max_depth = opt_number(node, "max_depth")?.map(|value| value as usize);
                images.columns = opt_number(node, "columns")?.map(|value| value as usize);
                images.cell_width = opt_number(node, "cell_width")?.map(|value| value as f32);
                images.aspect = opt_string(node, "aspect")?;
                images.show_captions = opt_bool(node, "show_captions")?;
                images.sort = opt_string(node, "sort")?;
                images.cache_size_mb = opt_number(node, "cache_size_mb")?.map(|value| value as u64);
                images.cache_ttl_days =
                    opt_number(node, "cache_ttl_days")?.map(|value| value as u64);
                images.bucket = opt_number(node, "bucket")?.map(|value| value as u32);
                images.preview_bucket =
                    opt_number(node, "preview_bucket")?.map(|value| value as u32);
                images.slideshow_interval =
                    opt_interval(node, "slideshow_interval")?.map(crate::config::SlideshowInterval);
                file.images = images;
            }
            "wallpaper" => {
                let wallpaper = WallpaperFile {
                    backend: opt_string(node, "backend")?,
                    command: node.child("command").map(parse_command).transpose()?,
                    output: opt_string(node, "output")?,
                    transition_type: opt_string(node, "transition_type")?,
                    transition_step: opt_number(node, "transition_step")?.map(|value| value as u32),
                    transition_fps: opt_number(node, "transition_fps")?.map(|value| value as u32),
                    transition_duration: opt_number(node, "transition_duration")?
                        .map(|value| value as f32),
                    transition_bezier: opt_string(node, "transition_bezier")?,
                    resize_mode: opt_string(node, "resize_mode")?,
                    outputs: node.child("outputs").map(node_strings).transpose()?,
                    mode: opt_string(node, "mode")?,
                    color: opt_string(node, "color")?,
                    wait_ms: opt_number(node, "wait_ms")?.map(|value| value as u64),
                    hyprpaper_mode: opt_string(node, "hyprpaper_mode")?,
                    wbg_args: node.child("wbg_args").map(node_strings).transpose()?,
                    mpvpaper_args: node.child("mpvpaper_args").map(node_strings).transpose()?,
                };
                file.wallpaper = wallpaper;
            }
            "combi" => {
                file.combi = CombiFile {
                    modes: match node.child("modes") {
                        Some(child) => Some(node_strings(child)?),
                        None => None,
                    },
                    badges: opt_bool(node, "badges")?,
                    caps: parse_combi_caps(node)?,
                };
            }
            "script" => {
                file.script = ScriptFile {
                    command: node.child("command").map(parse_command).transpose()?,
                    prompt: opt_string(node, "prompt")?,
                };
            }
            "mouse" => {
                file.mouse = MouseFile {
                    hover_select: opt_bool(node, "hover_select")?,
                    double_click_ms: opt_number(node, "double_click_ms")?.map(|value| value as u64),
                    wheel_rows: opt_number(node, "wheel_rows")?.map(|value| value as usize),
                    wheel_grid_rows: opt_number(node, "wheel_grid_rows")?
                        .map(|value| value as usize),
                };
            }
            "history" => {
                file.history = HistoryFile {
                    enabled: opt_bool(node, "enabled")?,
                    recents: opt_bool(node, "recents")?,
                    max_entries: opt_number(node, "max_entries")?.map(|value| value as u32),
                };
            }
            "custom" => {
                for child in &node.children {
                    file.custom
                        .insert(child.name.clone(), parse_command(child)?);
                }
            }
            "modes" => {
                for child in &node.children {
                    file.modes
                        .insert(child.name.clone(), parse_layout(Some(child))?);
                }
            }
            "keybindings" => {
                for child in &node.children {
                    let chords = node_strings(child)?;
                    let chords = if chords.len() == 1 {
                        ChordList::One(chords[0].clone())
                    } else {
                        ChordList::Many(chords)
                    };
                    file.keybindings.insert(child.name.clone(), chords);
                }
            }
            other => {
                return Err(format!("unknown KDL configuration section '{other}'"));
            }
        }
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::entry::ModeId;

    const SAMPLE_KDL: &str = r##"
        // foto KDL configuration sample
        general {
            default_mode "images"
            terminal "foot --hold"
            modes "drun" "run" "images"
            mode_switcher true
        }
        layout {
            preset "list"
            width "60%"
            lines 7
            font "JetBrainsMono Nerd Font"
            font_size 15.0
            padding 10
            border_width 2
            border_radius 6
            margins {
                top 4
                bottom 4
            }
        }
        colors {
            background "#101010"
            foreground "#eeeeee"
            selection_background "#334455"
            selection_foreground "#ffffff"
            border "#556677"
            highlight "#ffcc00"
        }
        images {
            favorites "~/Pictures" "/tmp/walls"
            columns 5
            aspect "16:9"
            sort "newest"
            cache_size_mb 64
            bucket 256
            preview_bucket 1024
        }
        wallpaper {
            backend "awww"
            transition_type "grow"
            transition_step 90
            outputs "DP-1" "HDMI-A-1"
            command "awww img {path}"
        }
        combi {
            modes "drun" "run"
            badges false
            caps {
                drun 50
                run 0
            }
        }
        script {
            command "scripts/modi-demo.sh"
            prompt "Demo"
        }
        mouse {
            hover_select true
            double_click_ms 250
            wheel_rows 5
            wheel_grid_rows 2
        }
        custom {
            custom-1 "true {path}"
        }
        modes {
            images {
                preset "grid-split"
                lines 4
            }
        }
        keybindings {
            accept "Enter"
            custom-1 "ctrl+o" "alt+o"
        }
    "##;

    #[test]
    fn parses_kdl_into_equivalent_config() {
        let kdl = parse_config(SAMPLE_KDL).unwrap();
        let cfg = Config::from_file(kdl).unwrap();
        assert_eq!(cfg.default_mode, ModeId::Images);
        assert_eq!(cfg.terminal, vec!["foot", "--hold"]);
        assert_eq!(cfg.mode_order.len(), 3);
        assert!(cfg.mode_switcher);
        assert_eq!(cfg.colors.background, Color::parse("#101010").unwrap());
        assert_eq!(
            cfg.colors.selection_background,
            Color::parse("#334455").unwrap()
        );
        assert_eq!(cfg.images.columns, 5);
        assert_eq!(cfg.images.sort, crate::entry::SortMode::Newest);
        assert_eq!(cfg.images.cache_size_bytes, 64 * 1024 * 1024);
        assert_eq!(cfg.images.bucket, 256);
        assert_eq!(cfg.wallpaper.backend, crate::config::WallpaperBackend::Awww);
        assert_eq!(cfg.wallpaper.transition_type.as_deref(), Some("grow"));
        assert_eq!(
            cfg.wallpaper.command,
            Some(CommandTemplate::Shell("awww img {path}".to_string()))
        );
        assert_eq!(cfg.combi.modes.len(), 2);
        assert!(!cfg.combi.badges);
        assert_eq!(cfg.combi.caps.get("drun"), Some(&50));
        assert_eq!(cfg.combi.caps.get("run"), Some(&0));
        assert_eq!(cfg.script.prompt.as_deref(), Some("Demo"));
        assert_eq!(
            cfg.mouse,
            crate::config::MouseConfig {
                hover_select: true,
                double_click_ms: 250,
                wheel_rows: 5,
                wheel_grid_rows: 2,
            }
        );
        assert!(cfg.custom_actions.contains_key(&1));
        let layout = cfg.layout_for("drun").unwrap();
        assert_eq!(layout.font, "JetBrainsMono Nerd Font");
        assert_eq!(layout.lines, 7);
        assert_eq!(layout.margins.top, 4.0);
        assert_eq!(layout.width, crate::config::Dimension::Percent(60.0));
        let images_layout = cfg.layout_for("images").unwrap();
        assert_eq!(images_layout.lines, 4);
        assert_eq!(images_layout.preset, crate::config::Preset::GridSplit);
        assert_eq!(
            cfg.keymap
                .action_for(&crate::keybind::Chord::parse("alt+o").unwrap()),
            Some(crate::keybind::Action::Custom(1))
        );
    }

    #[test]
    fn malformed_kdl_is_rejected_without_panicking() {
        assert!(parse_config("window { \"unterminated").is_err());
        assert!(parse_config("unknown_section { foo 1 }").is_err());
        assert!(parse_config("layout { lines \"many\" }").is_err());
    }

    #[test]
    fn example_kdl_config_is_valid_and_matches_defaults() {
        let kdl = parse_config(include_str!("../config.example.kdl")).unwrap();
        let cfg = Config::from_file(kdl).unwrap();
        assert_eq!(cfg.default_mode, ModeId::Drun);
        assert_eq!(
            cfg.layout_for("drun").unwrap().font,
            "JetBrainsMono Nerd Font"
        );
        assert_eq!(cfg.colors.background, Color::parse("#1e1e2e").unwrap());
        assert_eq!(cfg.images.bucket, 512);
        assert_eq!(cfg.images.preview_bucket, 2048);
        assert_eq!(
            cfg.combi.modes,
            vec![
                crate::entry::ModeId::Drun,
                crate::entry::ModeId::Run,
                crate::entry::ModeId::Images
            ]
        );
        assert_eq!(cfg.wallpaper.backend, crate::config::WallpaperBackend::Auto);
        assert_eq!(
            cfg.keymap
                .action_for(&crate::keybind::Chord::parse("ctrl+s").unwrap()),
            Some(crate::keybind::Action::SortNext)
        );
    }

    #[test]
    fn invalid_default_mode_is_rejected() {
        let kdl = parse_config("general { default_mode \"bogus\" }").unwrap();
        let err = Config::from_file(kdl).unwrap_err();
        assert!(
            err.starts_with("general.default_mode: unknown mode 'bogus'"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn kdl_combi_window_and_caps() {
        let kdl = parse_config(
            r##"
            combi {
                modes "window" "drun"
                badges true
                caps {
                    drun 50
                    run 0
                    files 3
                    wallpaper 2
                }
            }
            "##,
        )
        .unwrap();
        let cfg = Config::from_file(kdl).unwrap();
        assert_eq!(cfg.combi.modes, vec![ModeId::Window, ModeId::Drun]);
        assert!(cfg.combi.badges);
        assert_eq!(cfg.combi.caps.get("drun"), Some(&50));
        assert_eq!(cfg.combi.caps.get("run"), Some(&0));
        assert_eq!(cfg.combi.caps.get("filebrowser"), Some(&3));
        assert_eq!(cfg.combi.caps.get("images"), Some(&2));
    }

    #[test]
    fn kdl_combi_caps_rejects_bad_keys_and_values() {
        for (body, needle) in [
            ("combi { caps { nope 1 } }", "combi.caps.nope"),
            ("combi { caps { drun -1 } }", "combi.caps.drun"),
            ("combi { caps { drun \"x\" } }", "combi.caps.drun"),
            ("combi { caps { drun 1.5 } }", "combi.caps.drun"),
            ("combi { caps { drun } }", "combi.caps.drun"),
            ("combi { caps { drun 1; dr 2 } }", "duplicate cap"),
        ] {
            let parsed = parse_config(body).and_then(Config::from_file);
            let err = parsed.expect_err(body);
            assert!(err.contains(needle), "{body}: {err}");
        }
    }

    #[test]
    fn kdl_parses_layout_direction_align_and_font_fallback() {
        let kdl = parse_config(
            r##"
            layout {
                direction "rtl"
                text_align "right"
                font_fallback "Noto Naskh Arabic" "/tmp/fallback.ttf"
            }
            modes {
                images {
                    direction "ltr"
                    text_align "center"
                    font_fallback "Noto Sans" "DejaVu Sans"
                }
            }
            "##,
        )
        .unwrap();
        let cfg = Config::from_file(kdl).unwrap();
        let base = cfg.layout_for("dmenu").unwrap();
        assert_eq!(base.direction, crate::config::DirectionMode::Rtl);
        assert_eq!(base.text_align, crate::config::TextAlignMode::Right);
        assert_eq!(
            base.font_fallback,
            vec![
                "Noto Naskh Arabic".to_string(),
                "/tmp/fallback.ttf".to_string()
            ]
        );
        let images = cfg.layout_for("images").unwrap();
        assert_eq!(images.direction, crate::config::DirectionMode::Ltr);
        assert_eq!(images.text_align, crate::config::TextAlignMode::Center);
        assert_eq!(
            images.font_fallback,
            vec!["Noto Sans".to_string(), "DejaVu Sans".to_string()]
        );

        // A single inline array is accepted as well.
        let kdl = parse_config(r##"layout { font_fallback ["Noto Naskh Arabic", "/tmp/a.ttf"] }"##)
            .unwrap();
        let cfg = Config::from_file(kdl).unwrap();
        assert_eq!(
            cfg.layout_for("dmenu").unwrap().font_fallback,
            vec!["Noto Naskh Arabic".to_string(), "/tmp/a.ttf".to_string()]
        );

        // Invalid values surface a clear parse error naming the key.
        let err = parse_config(r##"layout { direction "sideways" }"##).unwrap_err();
        assert!(err.contains("layout.direction"), "{err}");
        let err = parse_config(r##"layout { text_align "justify" }"##).unwrap_err();
        assert!(err.contains("layout.text_align"), "{err}");
    }
}

#[cfg(test)]
mod slideshow_kdl_tests {
    use super::parse_config;
    use crate::config::{Config, SLIDESHOW_DEFAULT, SLIDESHOW_MAX, SLIDESHOW_MIN};
    use std::time::Duration;

    #[test]
    fn kdl_slideshow_interval_int_and_string() {
        let cfg =
            Config::from_file(parse_config("images { slideshow_interval 3 }").unwrap()).unwrap();
        assert_eq!(cfg.images.slideshow_interval, Duration::from_secs(3));
        let cfg =
            Config::from_file(parse_config(r#"images { slideshow_interval "500ms" }"#).unwrap())
                .unwrap();
        assert_eq!(cfg.images.slideshow_interval, Duration::from_millis(500));
        let cfg =
            Config::from_file(parse_config("images { slideshow_interval 0.5 }").unwrap()).unwrap();
        assert_eq!(cfg.images.slideshow_interval, Duration::from_millis(500));
        let cfg =
            Config::from_file(parse_config("images { slideshow_interval 9999 }").unwrap()).unwrap();
        assert_eq!(cfg.images.slideshow_interval, SLIDESHOW_MAX);
        let cfg =
            Config::from_file(parse_config("images { slideshow_interval 0 }").unwrap()).unwrap();
        assert_eq!(cfg.images.slideshow_interval, SLIDESHOW_MIN);
        let cfg = Config::from_file(parse_config("images { columns 3 }").unwrap()).unwrap();
        assert_eq!(cfg.images.slideshow_interval, SLIDESHOW_DEFAULT);
        let err = parse_config(r#"images { slideshow_interval "fast" }"#).unwrap_err();
        assert!(err.contains("images.slideshow_interval"), "{err}");
        assert!(
            err.contains("expected integer seconds or a duration like '5s' or '500ms'"),
            "{err}"
        );
    }
}

#[cfg(test)]
mod kdl_validation_tests {
    use super::parse_config;
    use crate::config::Config;

    #[test]
    fn kdl_rejects_invalid_preset_and_matching_values() {
        let err = parse_config(r##"layout { preset "spiral" }"##).unwrap_err();
        assert!(err.contains("layout.preset"), "{err}");
        assert!(err.contains("spiral"), "{err}");
        let err = parse_config(r##"matching { mode "substring" }"##).unwrap_err();
        assert!(err.contains("matching.mode"), "{err}");
        assert!(err.contains("substring"), "{err}");
        let err = parse_config(r##"matching { case "fold" }"##).unwrap_err();
        assert!(err.contains("matching.case"), "{err}");
        assert!(err.contains("fold"), "{err}");
        // Valid values still parse.
        let cfg = Config::from_file(
            parse_config(
                r##"layout {
                    preset "grid-split"
                }
                matching {
                    mode "exact"
                    case "sensitive"
                }"##,
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(cfg.matching_mode, crate::matcher::MatchMode::Exact);
        assert_eq!(cfg.case_mode, crate::matcher::CaseMode::Sensitive);
    }

    #[test]
    fn kdl_empty_modes_matches_toml_empty_modes() {
        // An empty `modes` child disables the mode cycle just like TOML
        // `modes = []` (no implicit history/script entries are appended).
        let kdl = Config::from_file(parse_config("general {\n    modes\n}").unwrap()).unwrap();
        let toml = Config::from_file_str("[general]\nmodes = []\n").unwrap();
        assert_eq!(kdl.mode_order, toml.mode_order);
        assert!(kdl.mode_order.is_empty());

        // An empty `combi.modes` child is rejected by validation instead of
        // silently falling back to the default combi modes.
        let err = Config::from_file(parse_config("combi {\n    modes\n}").unwrap()).unwrap_err();
        assert!(
            err.contains("combi.modes must contain at least one mode"),
            "{err}"
        );

        // Default cycle parity (no modes key at all): KDL and TOML agree.
        let kdl_default =
            Config::from_file(parse_config("general {\n    default_mode \"drun\"\n}").unwrap())
                .unwrap();
        let toml_default = Config::from_file_str("[general]\ndefault_mode = \"drun\"\n").unwrap();
        assert_eq!(kdl_default.mode_order, toml_default.mode_order);
    }
}
