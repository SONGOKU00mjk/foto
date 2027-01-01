//! Rofi `.rasi` theme parsing and compiled binary cache (M4).

use crate::binio::{Decoder, Encoder};
use crate::config::{Color, Dimension, DirectionMode, TextAlignMode};
use crate::util::{self, MAX_TEXT_BYTES};
use crate::xdg;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

const CACHE_MAGIC: &[u8] = b"FOTORASI2";
const MAX_IMPORT_DEPTH: usize = 8;
/// Maximum number of `@import` / `@theme` files pulled into one theme load.
const MAX_IMPORTS: usize = 32;
/// Maximum combined bytes of all imported theme source files.
const MAX_IMPORT_TOTAL_BYTES: u64 = 4 * 1024 * 1024;

/// Parsed subset of a Rofi `.rasi` theme mapped onto foto's style model.
#[derive(Debug, Clone, Default)]
pub struct RasiTheme {
    pub warnings: Vec<String>,
    pub widgets: Vec<String>,
    pub background: Option<Color>,
    pub foreground: Option<Color>,
    pub selection_background: Option<Color>,
    pub selection_foreground: Option<Color>,
    pub border: Option<Color>,
    pub highlight: Option<Color>,
    pub font: Option<String>,
    pub font_size: Option<f32>,
    pub padding: Option<f32>,
    pub border_width: Option<f32>,
    pub border_radius: Option<f32>,
    pub lines: Option<usize>,
    pub width: Option<Dimension>,
    pub height: Option<Dimension>,
    pub row_height: Option<f32>,
    pub spacing: Option<f32>,
    pub element_padding: Option<f32>,
    pub direction: Option<DirectionMode>,
    pub text_align: Option<TextAlignMode>,
}

#[derive(Debug, Clone)]
pub struct RasiLoad {
    pub theme: RasiTheme,
    pub cache_hit: bool,
    pub parsed: bool,
    pub cache_path: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SourceFp {
    path: PathBuf,
    secs: i64,
    nanos: u32,
    size: u64,
}

fn source_fp(path: &Path) -> SourceFp {
    let meta = fs::metadata(path).ok();
    let (secs, nanos) = meta
        .as_ref()
        .and_then(|meta| meta.modified().ok())
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| (duration.as_secs() as i64, duration.subsec_nanos()))
        .unwrap_or((0, 0));
    SourceFp {
        path: path.to_path_buf(),
        secs,
        nanos,
        size: meta.map(|meta| meta.len()).unwrap_or(0),
    }
}

fn sources_current(fingerprints: &[SourceFp]) -> bool {
    fingerprints.iter().all(|fp| {
        let current = source_fp(&fp.path);
        current.secs == fp.secs && current.nanos == fp.nanos && current.size == fp.size
    })
}

#[derive(Debug, Clone, Default)]
struct Rule {
    selectors: Vec<String>,
    props: Vec<(String, String)>,
}

fn strip_comments(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    let mut in_string: Option<char> = None;
    while let Some(ch) = chars.next() {
        if let Some(quote) = in_string {
            out.push(ch);
            if ch == '\\' {
                if let Some(escaped) = chars.next() {
                    out.push(escaped);
                }
            } else if ch == quote {
                in_string = None;
            }
            continue;
        }
        if ch == '"' || ch == '\'' {
            in_string = Some(ch);
            out.push(ch);
            continue;
        }
        if ch == '/' {
            if chars.peek() == Some(&'*') {
                chars.next();
                let mut prev = '\0';
                for next in chars.by_ref() {
                    if prev == '*' && next == '/' {
                        break;
                    }
                    prev = next;
                }
                out.push(' ');
                continue;
            }
            if chars.peek() == Some(&'/') {
                chars.next();
                for next in chars.by_ref() {
                    if next == '\n' {
                        out.push('\n');
                        break;
                    }
                }
                continue;
            }
        }
        out.push(ch);
    }
    out
}

/// A top-level Rofi directive that pulls in another theme file.
#[derive(Debug, Clone)]
enum ImportRef {
    /// `@import "path"` — resolved relative to the importing file.
    Import(String),
    /// `@theme "name"` — resolved through Rofi's theme search paths.
    Theme(String),
}

/// Extract top-level `@import "file"`, `@import url("file")` and
/// `@theme "name"` statements, removing them from the returned content.
fn extract_imports(content: &str) -> (String, Vec<ImportRef>) {
    let mut out = String::with_capacity(content.len());
    let mut imports = Vec::new();
    let bytes = content.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        let (kind, keyword_len) = if content[index..].starts_with("@import") {
            (0u8, "@import".len())
        } else if content[index..].starts_with("@theme") {
            (1u8, "@theme".len())
        } else {
            let ch = content[index..].chars().next().unwrap();
            out.push(ch);
            index += ch.len_utf8();
            continue;
        };
        let mut cursor = index + keyword_len;
        while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        let mut value = None;
        if cursor < bytes.len() && (bytes[cursor] == b'"' || bytes[cursor] == b'\'') {
            let quote = bytes[cursor];
            cursor += 1;
            let start = cursor;
            while cursor < bytes.len() && bytes[cursor] != quote {
                cursor += 1;
            }
            value = Some(content[start..cursor].to_string());
        } else if kind == 0 && content[cursor..].starts_with("url(") {
            cursor += 4;
            while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
                cursor += 1;
            }
            if cursor < bytes.len() && (bytes[cursor] == b'"' || bytes[cursor] == b'\'') {
                let quote = bytes[cursor];
                cursor += 1;
                let start = cursor;
                while cursor < bytes.len() && bytes[cursor] != quote {
                    cursor += 1;
                }
                value = Some(content[start..cursor].to_string());
            }
        } else if kind == 1 {
            let start = cursor;
            while cursor < bytes.len()
                && !bytes[cursor].is_ascii_whitespace()
                && bytes[cursor] != b';'
            {
                cursor += 1;
            }
            if cursor > start {
                value = Some(content[start..cursor].to_string());
            }
        }
        while cursor < bytes.len() && bytes[cursor] != b';' && bytes[cursor] != b'\n' {
            cursor += 1;
        }
        if cursor < bytes.len() && bytes[cursor] == b';' {
            cursor += 1;
        }
        if let Some(value) = value {
            if kind == 0 {
                imports.push(ImportRef::Import(value));
            } else {
                imports.push(ImportRef::Theme(value));
            }
        }
        index = cursor;
    }
    (out, imports)
}

fn expand_tilde(value: &str) -> PathBuf {
    if value == "~" {
        xdg::home()
    } else if let Some(rest) = value.strip_prefix("~/") {
        xdg::home().join(rest)
    } else {
        PathBuf::from(value)
    }
}

/// Rofi theme search directories for `@theme "name"` (config, user data,
/// XDG data dirs and system). `FOTO_ROFI_THEME_DIRS` (colon separated) is
/// searched first.
fn default_rofi_theme_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(extra) = std::env::var_os("FOTO_ROFI_THEME_DIRS") {
        for part in extra.to_string_lossy().split(':') {
            if !part.is_empty() {
                dirs.push(expand_tilde(part));
            }
        }
    }
    dirs.push(xdg::config_home().join("rofi").join("themes"));
    dirs.push(xdg::data_home().join("rofi").join("themes"));
    for dir in xdg::data_dirs() {
        dirs.push(dir.join("rofi").join("themes"));
    }
    dirs.push(PathBuf::from("/usr/share/rofi/themes"));
    let mut seen = HashSet::new();
    dirs.retain(|dir| seen.insert(dir.clone()));
    dirs
}

fn resolve_rofi_theme(name: &str, base: &Path, theme_dirs: &[PathBuf]) -> Option<PathBuf> {
    let raw = name.trim().trim_matches('"').trim_matches('\'');
    if raw.is_empty() {
        return None;
    }
    // Never walk upwards out of the base/theme directories via '..'.
    if raw.split('/').any(|part| part == "..") {
        return None;
    }
    let expanded = expand_tilde(raw);
    let with_ext = if expanded.extension().is_none() {
        let mut path = expanded.clone();
        path.set_extension("rasi");
        Some(path)
    } else {
        None
    };
    let mut names = vec![expanded.clone()];
    if let Some(with_ext) = with_ext {
        names.push(with_ext);
    }
    // @theme names may resolve inside the importing file's directory or one
    // of the configured Rofi theme directories, never anywhere else.
    let mut roots: Vec<PathBuf> = Vec::with_capacity(theme_dirs.len() + 1);
    roots.push(fs::canonicalize(base).unwrap_or_else(|_| base.to_path_buf()));
    for dir in theme_dirs {
        roots.push(fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf()));
    }
    let mut candidates = Vec::new();
    for candidate in &names {
        if candidate.is_absolute() {
            candidates.push(candidate.clone());
            continue;
        }
        if raw.contains('/') {
            candidates.push(base.join(candidate));
        }
        for dir in theme_dirs {
            candidates.push(dir.join(candidate));
        }
    }
    candidates.into_iter().find(|candidate| {
        if !candidate.is_file() {
            return false;
        }
        let Ok(canonical) = fs::canonicalize(candidate) else {
            return false;
        };
        roots.iter().any(|root| canonical.starts_with(root))
    })
}

/// Resolve a relative `@import` against the importing file's directory.
/// Imports must stay inside that directory tree: absolute paths outside it,
/// any '..' component, and symlinks whose canonical target escapes are
/// rejected with a clear reason.
fn resolve_import_target(import: &str, base: &Path) -> Result<PathBuf, String> {
    if import.is_empty() {
        return Err("empty @import path".to_string());
    }
    if import.split('/').any(|part| part == "..") {
        return Err(format!(
            "@import path '{import}' escapes the theme directory"
        ));
    }
    let expanded = expand_tilde(import);
    let candidate = if expanded.is_absolute() {
        expanded
    } else {
        base.join(expanded)
    };
    if candidate.is_absolute() && !candidate.starts_with(base) {
        return Err(format!(
            "@import path '{import}' is outside the theme directory"
        ));
    }
    if let Ok(canonical) = fs::canonicalize(&candidate) {
        if !canonical.starts_with(base) {
            return Err(format!(
                "@import path '{import}' escapes the theme directory through a symlink"
            ));
        }
    }
    Ok(candidate)
}

/// Accumulated import state for one theme load, enforcing the count, depth,
/// and total-byte caps while tracking visited canonical sources (cycles).
#[derive(Default)]
struct ImportState {
    visited: HashSet<PathBuf>,
    sources: Vec<SourceFp>,
    combined: String,
    warnings: Vec<String>,
    total_bytes: u64,
    import_count: usize,
}

/// Canonicalize a theme source and verify it is a readable regular file
/// (never a FIFO, socket, device, or directory).
fn canonical_theme_file(path: &Path) -> Result<PathBuf, String> {
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let meta = fs::metadata(&canonical)
        .map_err(|err| format!("cannot read theme {}: {err}", path.display()))?;
    if !meta.is_file() {
        return Err(format!(
            "cannot read theme {}: not a regular file",
            path.display()
        ));
    }
    Ok(canonical)
}

fn load_with_imports(
    path: &Path,
    state: &mut ImportState,
    theme_dirs: &[PathBuf],
    depth: usize,
    is_main: bool,
) -> Result<(), String> {
    if depth > MAX_IMPORT_DEPTH {
        state
            .warnings
            .push(format!("@import nesting too deep at {}", path.display()));
        return Ok(());
    }
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if !state.visited.insert(canonical.clone()) {
        if !is_main {
            state.warnings.push(format!(
                "@import cycle detected at {}; skipping repeated include",
                canonical.display()
            ));
        }
        return Ok(());
    }
    if state.visited.len() > MAX_IMPORTS + 1 {
        state.warnings.push(format!(
            "@import limit of {MAX_IMPORTS} files exceeded at {}; remaining imports skipped",
            path.display()
        ));
        return Ok(());
    }
    let content = match util::read_regular_text_bounded(&canonical, MAX_TEXT_BYTES) {
        Ok(content) => content,
        Err(err) => {
            let reason = err.describe();
            if is_main {
                return Err(format!("cannot read theme {}: {reason}", path.display()));
            }
            state.warnings.push(format!(
                "cannot read imported theme {}: {reason}",
                path.display()
            ));
            return Ok(());
        }
    };
    if state.total_bytes.saturating_add(content.len() as u64) > MAX_IMPORT_TOTAL_BYTES {
        let message = format!(
            "theme import total size exceeds the {MAX_IMPORT_TOTAL_BYTES} byte limit at {}; import skipped",
            path.display()
        );
        if is_main {
            return Err(format!("cannot read theme {}: {message}", path.display()));
        }
        state.warnings.push(message);
        return Ok(());
    }
    state.total_bytes += content.len() as u64;
    state.import_count += 1;
    let stripped = strip_comments(&content);
    let (cleaned, imports) = extract_imports(&stripped);
    let base = canonical.parent().unwrap_or_else(|| Path::new("."));
    for import in imports {
        let import_path = match import {
            ImportRef::Import(import) => match resolve_import_target(&import, base) {
                Ok(path) => path,
                Err(reason) => {
                    state.warnings.push(format!("{reason}; skipped"));
                    continue;
                }
            },
            ImportRef::Theme(name) => match resolve_rofi_theme(&name, base, theme_dirs) {
                Some(path) => path,
                None => {
                    state.warnings.push(format!(
                        "Rofi theme '{name}' not found (searched {} theme directories)",
                        theme_dirs.len()
                    ));
                    continue;
                }
            },
        };
        if state.import_count >= MAX_IMPORTS {
            state.warnings.push(format!(
                "@import limit of {MAX_IMPORTS} files reached; skipping {}",
                import_path.display()
            ));
            continue;
        }
        load_with_imports(&import_path, state, theme_dirs, depth + 1, false)?;
    }
    state.sources.push(source_fp(&canonical));
    state.combined.push_str(&cleaned);
    state.combined.push('\n');
    Ok(())
}

fn resolve_vars(value: &str, vars: &HashMap<String, String>) -> String {
    let mut out = value.to_string();
    for _ in 0..8 {
        let mut changed = false;
        let mut next = String::with_capacity(out.len());
        let bytes = out.as_bytes();
        let mut index = 0usize;
        while index < bytes.len() {
            if bytes[index] == b'@' {
                let start = index + 1;
                let mut end = start;
                while end < bytes.len()
                    && (bytes[end].is_ascii_alphanumeric()
                        || bytes[end] == b'-'
                        || bytes[end] == b'_')
                {
                    end += 1;
                }
                let name = &out[start..end];
                if let Some(replacement) = vars.get(name) {
                    next.push_str(replacement);
                    index = end;
                    changed = true;
                    continue;
                }
            } else if out[index..].starts_with("var(") {
                if let Some(close) = out[index..].find(')') {
                    let name = out[index + 4..index + close].trim();
                    if let Some(replacement) = vars.get(name) {
                        next.push_str(replacement);
                        index += close + 1;
                        changed = true;
                        continue;
                    }
                }
            }
            let ch = out[index..].chars().next().unwrap();
            next.push(ch);
            index += ch.len_utf8();
        }
        out = next;
        if !changed {
            break;
        }
    }
    out
}

fn parse_color(value: &str, vars: &HashMap<String, String>) -> Result<Color, String> {
    let resolved = resolve_vars(value, vars);
    let value = resolved.trim();
    if value.eq_ignore_ascii_case("transparent") {
        return Ok(Color::rgba(0, 0, 0, 0));
    }
    if value.starts_with('#') {
        return Color::parse(value);
    }
    let lower = value.to_ascii_lowercase();
    if let Some(rest) = lower
        .strip_prefix("rgba(")
        .and_then(|rest| rest.strip_suffix(')'))
    {
        let parts: Vec<&str> = rest.split(',').map(str::trim).collect();
        if parts.len() == 4 {
            let r = parts[0]
                .parse::<u8>()
                .map_err(|_| format!("invalid color '{value}'"))?;
            let g = parts[1]
                .parse::<u8>()
                .map_err(|_| format!("invalid color '{value}'"))?;
            let b = parts[2]
                .parse::<u8>()
                .map_err(|_| format!("invalid color '{value}'"))?;
            let a: f32 = parts[3]
                .parse()
                .map_err(|_| format!("invalid color '{value}'"))?;
            return Ok(Color::rgba(
                r,
                g,
                b,
                (a.clamp(0.0, 1.0) * 255.0).round() as u8,
            ));
        }
    }
    if let Some(rest) = lower
        .strip_prefix("rgb(")
        .and_then(|rest| rest.strip_suffix(')'))
    {
        let parts: Vec<&str> = rest.split(',').map(str::trim).collect();
        if parts.len() == 3 {
            let r = parts[0]
                .parse::<u8>()
                .map_err(|_| format!("invalid color '{value}'"))?;
            let g = parts[1]
                .parse::<u8>()
                .map_err(|_| format!("invalid color '{value}'"))?;
            let b = parts[2]
                .parse::<u8>()
                .map_err(|_| format!("invalid color '{value}'"))?;
            return Ok(Color::rgba(r, g, b, 255));
        }
    }
    Err(format!("unsupported color value '{value}'"))
}

fn parse_float(value: &str) -> Option<f32> {
    let trimmed = value.trim();
    let number = trimmed
        .trim_end_matches("px")
        .trim_end_matches("em")
        .trim_end_matches('%')
        .trim();
    number.parse::<f32>().ok().filter(|value| value.is_finite())
}

fn parse_font(value: &str) -> (Option<String>, Option<f32>) {
    let value = value.trim();
    let value = value.trim_matches('"').trim();
    if let Some((family, size)) = value.rsplit_once(' ') {
        if let Ok(size) = size.trim().parse::<f32>() {
            if size > 0.0 && size <= 200.0 {
                return (
                    Some(family.trim().trim_matches('"').to_string()),
                    Some(size),
                );
            }
        }
    }
    if let Ok(size) = value.parse::<f32>() {
        if size > 0.0 && size <= 200.0 {
            return (None, Some(size));
        }
    }
    (Some(value.to_string()), None)
}

fn parse_border_width(value: &str) -> Option<f32> {
    value.split_whitespace().find_map(parse_float)
}

fn normalize_selector(selector: &str) -> String {
    selector
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

fn selector_variants(selector: &str) -> Vec<String> {
    let normalized = normalize_selector(selector);
    let no_dot = normalized.replace('.', " ");
    let compact = no_dot.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut variants = vec![normalized, compact.clone()];
    if let Some(base) = compact.strip_suffix(" normal") {
        variants.push(base.to_string());
    }
    variants
}

fn prop_for(rules: &[Rule], selectors: &[&str], names: &[&str]) -> Option<String> {
    // `selectors` is ordered most-specific first. A rule matching an earlier
    // selector beats rules that only match later ones; equal specificity is
    // resolved by rule order, with the later rule winning.
    let wants: Vec<(usize, Vec<String>)> = selectors
        .iter()
        .enumerate()
        .map(|(priority, selector)| (priority, selector_variants(selector)))
        .collect();
    let mut best: Option<(usize, String)> = None;
    for rule in rules {
        let Some(priority) = wants.iter().find_map(|(priority, variants)| {
            rule.selectors
                .iter()
                .any(|selector| variants.iter().any(|variant| variant == selector))
                .then_some(*priority)
        }) else {
            continue;
        };
        for (prop, value) in &rule.props {
            if names.iter().any(|name| name == prop)
                && best
                    .as_ref()
                    .is_none_or(|(best_priority, _)| priority <= *best_priority)
            {
                best = Some((priority, value.clone()));
            }
        }
    }
    best.map(|(_, value)| value)
}

fn parse_rules(content: &str, warnings: &mut Vec<String>) -> (Vec<Rule>, HashMap<String, String>) {
    let mut vars = HashMap::new();
    let mut rules: Vec<Rule> = Vec::new();
    let bytes = content.as_bytes();
    let mut index = 0usize;
    let skip_ws = |index: &mut usize| {
        while *index < bytes.len() && bytes[*index].is_ascii_whitespace() {
            *index += 1;
        }
    };
    while index < bytes.len() {
        skip_ws(&mut index);
        if index >= bytes.len() {
            break;
        }
        if bytes[index] == b'@' {
            let start = index;
            while index < bytes.len()
                && bytes[index] != b';'
                && bytes[index] != b'{'
                && bytes[index] != b'\n'
            {
                index += 1;
            }
            let statement = content[start..index].trim().to_string();
            if bytes.get(index) == Some(&b'{') {
                let name = statement
                    .split_whitespace()
                    .next()
                    .unwrap_or("@")
                    .to_string();
                warnings.push(format!("unsupported @-rule '{name}' ignored"));
                let mut depth = 1usize;
                index += 1;
                while index < bytes.len() && depth > 0 {
                    match bytes[index] {
                        b'{' => depth += 1,
                        b'}' => depth -= 1,
                        _ => {}
                    }
                    index += 1;
                }
            } else {
                if index < bytes.len() && bytes[index] == b';' {
                    index += 1;
                }
                if let Some(rest) = statement.strip_prefix("@define-color") {
                    let mut parts = rest.trim().splitn(2, char::is_whitespace);
                    if let (Some(name), Some(value)) = (parts.next(), parts.next()) {
                        vars.insert(name.trim().to_string(), value.trim().to_string());
                    }
                } else if statement.starts_with("@theme") {
                    warnings.push("unsupported @theme directive ignored".to_string());
                }
            }
            continue;
        }
        // Selector up to '{'.
        let selector_start = index;
        while index < bytes.len() && bytes[index] != b'{' && bytes[index] != b'}' {
            index += 1;
        }
        if index >= bytes.len() {
            break;
        }
        if bytes[index] == b'}' {
            warnings.push("unexpected '}' in theme".to_string());
            index += 1;
            continue;
        }
        let selector_text = content[selector_start..index].trim();
        let selectors: Vec<String> = selector_text
            .split(',')
            .map(normalize_selector)
            .filter(|selector| !selector.is_empty())
            .collect();
        index += 1; // '{'
        let mut props = Vec::new();
        loop {
            skip_ws(&mut index);
            if index >= bytes.len() {
                warnings.push(format!("unterminated block for '{}'", selector_text.trim()));
                break;
            }
            if bytes[index] == b'}' {
                index += 1;
                break;
            }
            let decl_start = index;
            while index < bytes.len() && bytes[index] != b';' && bytes[index] != b'}' {
                index += 1;
            }
            let decl = content[decl_start..index].trim();
            if !decl.is_empty() {
                if let Some((prop, value)) = decl.split_once(':') {
                    let prop = prop.trim().to_ascii_lowercase();
                    let value = value
                        .trim()
                        .trim_end_matches("!important")
                        .trim()
                        .to_string();
                    if !prop.is_empty() && !value.is_empty() {
                        props.push((prop, value));
                    }
                } else {
                    warnings.push(format!("ignored malformed declaration '{decl}'"));
                }
            }
            if index < bytes.len() && bytes[index] == b';' {
                index += 1;
            }
        }
        if !selectors.is_empty() {
            rules.push(Rule { selectors, props });
        }
    }
    (rules, vars)
}

fn parse_theme(content: &str, warnings: &mut Vec<String>) -> RasiTheme {
    let (rules, vars) = parse_rules(content, warnings);
    let mut theme = RasiTheme::default();
    let mut widgets = BTreeSet::new();
    for rule in &rules {
        for selector in &rule.selectors {
            if let Some(base) = selector.split_whitespace().next() {
                widgets.insert(base.to_string());
            }
        }
    }
    theme.widgets = widgets.into_iter().collect();

    let resolve_color = |selectors: &[&str], names: &[&str], warnings: &mut Vec<String>| {
        prop_for(&rules, selectors, names).and_then(|value| match parse_color(&value, &vars) {
            Ok(color) => Some(color),
            Err(err) => {
                warnings.push(format!("theme color '{value}': {err}"));
                None
            }
        })
    };
    theme.background = resolve_color(&["window", "*"], &["background-color"], warnings);
    theme.foreground = resolve_color(
        &["element-text", "element", "window", "*"],
        &["text-color", "foreground", "foreground-color"],
        warnings,
    );
    theme.selection_background = resolve_color(
        &[
            "element selected",
            "element.selected",
            "element selected.normal",
            "element normal selected",
            "*",
        ],
        &["background-color"],
        warnings,
    );
    theme.selection_foreground = resolve_color(
        &[
            "element-text selected",
            "element-text.selected",
            "element selected",
            "element-text",
            "window",
            "*",
        ],
        &["text-color", "foreground", "foreground-color"],
        warnings,
    );
    theme.border = resolve_color(&["window", "*"], &["border-color"], warnings);
    theme.highlight = resolve_color(
        &["prompt", "window", "*"],
        &["text-color", "highlight", "foreground"],
        warnings,
    );
    if let Some(font) = prop_for(&rules, &["window", "*"], &["font"]) {
        let (family, size) = parse_font(&resolve_vars(&font, &vars));
        theme.font = family;
        if size.is_some() {
            theme.font_size = size;
        }
    }
    if let Some(size) = prop_for(&rules, &["window", "*"], &["font-size"]) {
        if let Some(value) = parse_float(&resolve_vars(&size, &vars)) {
            if (4.0..=200.0).contains(&value) {
                theme.font_size = Some(value);
            } else {
                warnings.push(format!("theme font-size '{size}' is out of range"));
            }
        }
    }
    if let Some(value) = prop_for(&rules, &["window", "listview", "*"], &["padding"]) {
        if let Some(value) = parse_float(&resolve_vars(&value, &vars)) {
            if (0.0..=200.0).contains(&value) {
                theme.padding = Some(value);
            }
        }
    }
    if let Some(value) = prop_for(&rules, &["element", "*"], &["padding"]) {
        if let Some(value) = parse_float(&resolve_vars(&value, &vars)) {
            if (0.0..=100.0).contains(&value) {
                theme.element_padding = Some(value);
            }
        }
    }
    if let Some(value) = prop_for(
        &rules,
        &["listview", "element", "window", "*"],
        &["spacing"],
    ) {
        if let Some(value) = parse_float(&resolve_vars(&value, &vars)) {
            if (0.0..=100.0).contains(&value) {
                theme.spacing = Some(value);
            }
        }
    }
    if let Some(value) = prop_for(&rules, &["window", "*"], &["border"]) {
        if let Some(value) = parse_border_width(&resolve_vars(&value, &vars)) {
            if (0.0..=100.0).contains(&value) {
                theme.border_width = Some(value);
            }
        }
    }
    if let Some(value) = prop_for(&rules, &["window", "*"], &["border-radius"]) {
        if let Some(value) = parse_float(&resolve_vars(&value, &vars)) {
            if (0.0..=200.0).contains(&value) {
                theme.border_radius = Some(value);
            }
        }
    }
    if let Some(value) = prop_for(&rules, &["window", "listview", "*"], &["lines"]) {
        if let Ok(lines) = resolve_vars(&value, &vars).trim().parse::<usize>() {
            if (1..=100).contains(&lines) {
                theme.lines = Some(lines);
            }
        }
    }
    if let Some(value) = prop_for(&rules, &["window", "*"], &["width"]) {
        if let Ok(width) = Dimension::parse(&resolve_vars(&value, &vars)) {
            theme.width = Some(width);
        }
    }
    if let Some(value) = prop_for(&rules, &["window", "*"], &["height"]) {
        if let Ok(height) = Dimension::parse(&resolve_vars(&value, &vars)) {
            theme.height = Some(height);
        }
    }
    if let Some(value) = prop_for(&rules, &["window", "*"], &["direction"]) {
        match DirectionMode::parse(&resolve_vars(&value, &vars)) {
            Ok(direction) => theme.direction = Some(direction),
            Err(err) => warnings.push(format!("theme direction '{value}': {err}")),
        }
    }
    if let Some(value) = prop_for(&rules, &["window", "*"], &["text-align"]) {
        match TextAlignMode::parse(&resolve_vars(&value, &vars)) {
            Ok(align) => theme.text_align = Some(align),
            Err(err) => warnings.push(format!("theme text-align '{value}': {err}")),
        }
    }

    // Row height from element padding + list spacing when the theme sets them.
    if theme.element_padding.is_some() || theme.spacing.is_some() {
        let font_size = theme.font_size.unwrap_or(16.0);
        let element_padding = theme.element_padding.unwrap_or(0.0);
        let spacing = theme.spacing.unwrap_or(0.0);
        let row_height = (font_size * 1.35 + element_padding * 2.0 + spacing).max(font_size * 1.2);
        if row_height.is_finite() && row_height <= 200.0 {
            theme.row_height = Some(row_height);
        }
    }

    // Report properties that are accepted by the parser but not mapped.
    const HANDLED: &[&str] = &[
        "background-color",
        "text-color",
        "foreground",
        "foreground-color",
        "border-color",
        "border",
        "border-radius",
        "padding",
        "margin",
        "spacing",
        "font",
        "font-size",
        "width",
        "height",
        "lines",
        "highlight",
        "cursor",
        "direction",
        "text-align",
    ];
    let mut warned: BTreeSet<String> = BTreeSet::new();
    for rule in &rules {
        for (prop, _) in &rule.props {
            if !HANDLED.contains(&prop.as_str()) && warned.insert(prop.clone()) {
                warnings.push(format!("unsupported .rasi property '{prop}' ignored"));
            }
        }
    }
    theme
}

fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut message = data.to_vec();
    let bit_len = (message.len() as u64) * 8;
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in message.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (index, word) in chunk.as_chunks::<4>().0.iter().enumerate() {
            w[index] = u32::from_be_bytes(*word);
        }
        for index in 16..64 {
            let s0 = w[index - 15].rotate_right(7)
                ^ w[index - 15].rotate_right(18)
                ^ (w[index - 15] >> 3);
            let s1 = w[index - 2].rotate_right(17)
                ^ w[index - 2].rotate_right(19)
                ^ (w[index - 2] >> 10);
            w[index] = w[index - 16]
                .wrapping_add(s0)
                .wrapping_add(w[index - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for index in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[index])
                .wrapping_add(w[index]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    h.iter().map(|word| format!("{word:08x}")).collect()
}

fn encode_opt_f32(enc: &mut Encoder, value: Option<f32>) {
    match value {
        Some(value) => {
            enc.u8(1);
            enc.u32(value.to_bits());
        }
        None => enc.u8(0),
    }
}

fn decode_opt_f32(dec: &mut Decoder) -> Result<Option<f32>, &'static str> {
    match dec.u8()? {
        0 => Ok(None),
        1 => Ok(Some(f32::from_bits(dec.u32()?))),
        _ => Err("invalid optional float"),
    }
}

fn encode_opt_color(enc: &mut Encoder, color: Option<Color>) {
    match color {
        Some(color) => {
            enc.u8(1);
            enc.u8(color.r);
            enc.u8(color.g);
            enc.u8(color.b);
            enc.u8(color.a);
        }
        None => enc.u8(0),
    }
}

fn decode_opt_color(dec: &mut Decoder) -> Result<Option<Color>, &'static str> {
    match dec.u8()? {
        0 => Ok(None),
        1 => Ok(Some(Color::rgba(
            dec.u8()?,
            dec.u8()?,
            dec.u8()?,
            dec.u8()?,
        ))),
        _ => Err("invalid optional color"),
    }
}

fn encode_opt_dimension(enc: &mut Encoder, value: Option<Dimension>) {
    match value {
        Some(Dimension::Px(v)) => {
            enc.u8(1);
            enc.u32(v.to_bits());
        }
        Some(Dimension::Percent(v)) => {
            enc.u8(2);
            enc.u32(v.to_bits());
        }
        None => enc.u8(0),
    }
}

fn decode_opt_dimension(dec: &mut Decoder) -> Result<Option<Dimension>, &'static str> {
    match dec.u8()? {
        0 => Ok(None),
        1 => Ok(Some(Dimension::Px(f32::from_bits(dec.u32()?)))),
        2 => Ok(Some(Dimension::Percent(f32::from_bits(dec.u32()?)))),
        _ => Err("invalid optional dimension"),
    }
}

fn encode_opt_direction(enc: &mut Encoder, value: Option<DirectionMode>) {
    enc.u8(match value {
        None => 0,
        Some(DirectionMode::Auto) => 1,
        Some(DirectionMode::Ltr) => 2,
        Some(DirectionMode::Rtl) => 3,
    });
}

fn decode_opt_direction(dec: &mut Decoder) -> Result<Option<DirectionMode>, &'static str> {
    match dec.u8()? {
        0 => Ok(None),
        1 => Ok(Some(DirectionMode::Auto)),
        2 => Ok(Some(DirectionMode::Ltr)),
        3 => Ok(Some(DirectionMode::Rtl)),
        _ => Err("invalid optional direction"),
    }
}

fn encode_opt_text_align(enc: &mut Encoder, value: Option<TextAlignMode>) {
    enc.u8(match value {
        None => 0,
        Some(TextAlignMode::Auto) => 1,
        Some(TextAlignMode::Left) => 2,
        Some(TextAlignMode::Right) => 3,
        Some(TextAlignMode::Center) => 4,
    });
}

fn decode_opt_text_align(dec: &mut Decoder) -> Result<Option<TextAlignMode>, &'static str> {
    match dec.u8()? {
        0 => Ok(None),
        1 => Ok(Some(TextAlignMode::Auto)),
        2 => Ok(Some(TextAlignMode::Left)),
        3 => Ok(Some(TextAlignMode::Right)),
        4 => Ok(Some(TextAlignMode::Center)),
        _ => Err("invalid optional text-align"),
    }
}

fn encode_cache(path: &Path, sources: &[SourceFp], theme: &RasiTheme) -> Vec<u8> {
    let mut enc = Encoder::new();
    enc.bytes(CACHE_MAGIC);
    enc.str(&path.to_string_lossy());
    enc.u32(sources.len() as u32);
    for source in sources {
        enc.str(&source.path.to_string_lossy());
        enc.i64(source.secs);
        enc.u32(source.nanos);
        enc.u64(source.size);
    }
    enc.u32(theme.warnings.len() as u32);
    for warning in &theme.warnings {
        enc.str(warning);
    }
    enc.u32(theme.widgets.len() as u32);
    for widget in &theme.widgets {
        enc.str(widget);
    }
    encode_opt_color(&mut enc, theme.background);
    encode_opt_color(&mut enc, theme.foreground);
    encode_opt_color(&mut enc, theme.selection_background);
    encode_opt_color(&mut enc, theme.selection_foreground);
    encode_opt_color(&mut enc, theme.border);
    encode_opt_color(&mut enc, theme.highlight);
    enc.opt_str(theme.font.as_deref());
    encode_opt_f32(&mut enc, theme.font_size);
    encode_opt_f32(&mut enc, theme.padding);
    encode_opt_f32(&mut enc, theme.border_width);
    encode_opt_f32(&mut enc, theme.border_radius);
    match theme.lines {
        Some(lines) => {
            enc.u8(1);
            enc.u32(lines as u32);
        }
        None => enc.u8(0),
    }
    encode_opt_dimension(&mut enc, theme.width);
    encode_opt_dimension(&mut enc, theme.height);
    encode_opt_f32(&mut enc, theme.row_height);
    encode_opt_f32(&mut enc, theme.spacing);
    encode_opt_f32(&mut enc, theme.element_padding);
    encode_opt_direction(&mut enc, theme.direction);
    encode_opt_text_align(&mut enc, theme.text_align);
    enc.into_vec()
}

fn decode_cache(data: &[u8]) -> Result<(PathBuf, Vec<SourceFp>, RasiTheme), &'static str> {
    if data.len() < CACHE_MAGIC.len() || &data[..CACHE_MAGIC.len()] != CACHE_MAGIC {
        return Err("bad rasi cache magic");
    }
    let mut dec = Decoder::new(&data[CACHE_MAGIC.len()..]);
    let path = PathBuf::from(dec.str()?);
    let source_count = dec.u32()? as usize;
    if source_count > 256 {
        return Err("too many theme sources");
    }
    let mut sources = Vec::with_capacity(source_count);
    for _ in 0..source_count {
        sources.push(SourceFp {
            path: PathBuf::from(dec.str()?),
            secs: dec.i64()?,
            nanos: dec.u32()?,
            size: dec.u64()?,
        });
    }
    let warnings_count = dec.u32()? as usize;
    if warnings_count > 4096 {
        return Err("too many theme warnings");
    }
    let mut warnings = Vec::with_capacity(warnings_count);
    for _ in 0..warnings_count {
        warnings.push(dec.str()?);
    }
    let widgets_count = dec.u32()? as usize;
    if widgets_count > 4096 {
        return Err("too many theme widgets");
    }
    let mut widgets = Vec::with_capacity(widgets_count);
    for _ in 0..widgets_count {
        widgets.push(dec.str()?);
    }
    let theme = RasiTheme {
        warnings,
        widgets,
        background: decode_opt_color(&mut dec)?,
        foreground: decode_opt_color(&mut dec)?,
        selection_background: decode_opt_color(&mut dec)?,
        selection_foreground: decode_opt_color(&mut dec)?,
        border: decode_opt_color(&mut dec)?,
        highlight: decode_opt_color(&mut dec)?,
        font: dec.opt_str()?,
        font_size: decode_opt_f32(&mut dec)?,
        padding: decode_opt_f32(&mut dec)?,
        border_width: decode_opt_f32(&mut dec)?,
        border_radius: decode_opt_f32(&mut dec)?,
        lines: match dec.u8()? {
            0 => None,
            1 => Some(dec.u32()? as usize),
            _ => return Err("invalid optional lines"),
        },
        width: decode_opt_dimension(&mut dec)?,
        height: decode_opt_dimension(&mut dec)?,
        row_height: decode_opt_f32(&mut dec)?,
        spacing: decode_opt_f32(&mut dec)?,
        element_padding: decode_opt_f32(&mut dec)?,
        direction: decode_opt_direction(&mut dec)?,
        text_align: decode_opt_text_align(&mut dec)?,
    };
    Ok((path, sources, theme))
}

/// Load a `.rasi` theme, using `$XDG_CACHE_HOME/foto/themes/<sha256>.bin`
/// when its source fingerprints still match.
pub fn load_theme(path: &Path) -> Result<RasiLoad, String> {
    let cache_dir = xdg::cache_home().join("foto").join("themes");
    load_theme_with_cache_dir(path, &cache_dir)
}

pub fn load_theme_with_cache_dir(path: &Path, cache_dir: &Path) -> Result<RasiLoad, String> {
    let theme_dirs = default_rofi_theme_dirs();
    load_theme_with_cache_dir_and_theme_dirs(path, cache_dir, &theme_dirs)
}

/// Like [`load_theme_with_cache_dir`], with explicit Rofi `@theme` search dirs.
pub fn load_theme_with_cache_dir_and_theme_dirs(
    path: &Path,
    cache_dir: &Path,
    theme_dirs: &[PathBuf],
) -> Result<RasiLoad, String> {
    let canonical = canonical_theme_file(path)?;
    let canonical_text = canonical.to_string_lossy().into_owned();
    let cache_path = cache_dir.join(format!("{}.bin", sha256_hex(canonical_text.as_bytes())));
    if let Ok(data) = util::read_regular_bounded(&cache_path, MAX_TEXT_BYTES) {
        if let Ok((cached_path, sources, theme)) = decode_cache(&data) {
            if cached_path == canonical && sources_current(&sources) {
                return Ok(RasiLoad {
                    theme,
                    cache_hit: true,
                    parsed: false,
                    cache_path,
                });
            }
        }
    }

    let mut state = ImportState::default();
    load_with_imports(&canonical, &mut state, theme_dirs, 0, true)?;
    let mut theme = parse_theme(&state.combined, &mut state.warnings);
    theme.warnings = state.warnings;
    // Cache writing is best-effort; a read-only cache must not break theming.
    let _ = util::write_atomic_private(
        &cache_path,
        &encode_cache(&canonical, &state.sources, &theme),
    );
    Ok(RasiLoad {
        theme,
        cache_hit: false,
        parsed: true,
        cache_path,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn temp_dir(name: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            crate::test_root().join(format!("foto-rasi-test-{}-{name}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    const SAMPLE: &str = r#"
        /* sample Rofi theme */
        @define-color bg #1e1e2e;
        @define-color fg #cdd6f4;
        @define-color sel #45475a;
        @define-color accent #f9e2af;
        * {
            background-color: @bg;
            text-color: @fg;
            font: "JetBrainsMono Nerd Font 14";
        }
        window {
            background-color: @bg;
            text-color: @fg;
            border: 2px solid @sel;
            border-color: @sel;
            border-radius: 10px;
            padding: 14px;
            width: 700px;
            height: 420;
        }
        mainbox { spacing: 8px; }
        inputbar { padding: 6px; }
        prompt { text-color: @accent; }
        entry { text-color: @fg; }
        listview { lines: 6; spacing: 4px; }
        element { padding: 6px; }
        element selected {
            background-color: @sel;
            text-color: @fg;
        }
        element-text { text-color: @fg; }
        element-text selected { text-color: @accent; }
        mode-switcher { background-color: @bg; }
        textbox { text-color: @fg; }
        icon-current-entry { padding: 2px; }
        window { background-image: url("bg.png"); }
    "#;

    #[test]
    fn sha256_matches_known_vector() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn parses_representative_theme_and_maps_style() {
        let dir = temp_dir("parse");
        let path = dir.join("nord.rasi");
        fs::write(&path, SAMPLE).unwrap();
        let loaded = load_theme_with_cache_dir(&path, &dir.join("cache")).unwrap();
        assert!(loaded.parsed);
        assert!(!loaded.cache_hit);
        let theme = &loaded.theme;
        assert_eq!(theme.background, Some(Color::parse("#1e1e2e").unwrap()));
        assert_eq!(theme.foreground, Some(Color::parse("#cdd6f4").unwrap()));
        assert_eq!(
            theme.selection_background,
            Some(Color::parse("#45475a").unwrap())
        );
        assert_eq!(
            theme.selection_foreground,
            Some(Color::parse("#f9e2af").unwrap())
        );
        assert_eq!(theme.border, Some(Color::parse("#45475a").unwrap()));
        assert_eq!(theme.highlight, Some(Color::parse("#f9e2af").unwrap()));
        assert_eq!(theme.font.as_deref(), Some("JetBrainsMono Nerd Font"));
        assert_eq!(theme.font_size, Some(14.0));
        assert_eq!(theme.padding, Some(14.0));
        assert_eq!(theme.border_width, Some(2.0));
        assert_eq!(theme.border_radius, Some(10.0));
        assert_eq!(theme.lines, Some(6));
        assert_eq!(theme.width, Some(Dimension::Px(700.0)));
        assert_eq!(theme.height, Some(Dimension::Px(420.0)));
        assert!((theme.row_height.unwrap() - (14.0 * 1.35 + 12.0 + 4.0)).abs() < 0.01);
        for widget in [
            "window",
            "mainbox",
            "inputbar",
            "prompt",
            "entry",
            "listview",
            "element",
            "mode-switcher",
            "textbox",
        ] {
            assert!(
                theme.widgets.iter().any(|item| item == widget),
                "missing widget {widget}"
            );
        }
        assert!(theme
            .warnings
            .iter()
            .any(|warning| warning.contains("background-image")));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn second_load_uses_compiled_cache_and_corruption_recovers() {
        let dir = temp_dir("cache");
        let path = dir.join("theme.rasi");
        fs::write(&path, SAMPLE).unwrap();
        let cache = dir.join("cache");
        let first = load_theme_with_cache_dir(&path, &cache).unwrap();
        assert!(first.parsed && !first.cache_hit);
        assert!(first.cache_path.is_file());
        let second = load_theme_with_cache_dir(&path, &cache).unwrap();
        assert!(!second.parsed && second.cache_hit);
        assert_eq!(second.theme.background, first.theme.background);
        // Corrupt cache: fall back to parsing and rewrite a valid cache.
        fs::write(&first.cache_path, b"not a cache").unwrap();
        let third = load_theme_with_cache_dir(&path, &cache).unwrap();
        assert!(third.parsed && !third.cache_hit);
        let fourth = load_theme_with_cache_dir(&path, &cache).unwrap();
        assert!(!fourth.parsed && fourth.cache_hit);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn import_mtime_change_rebuilds_cache() {
        let dir = temp_dir("import");
        let colors = dir.join("colors.rasi");
        fs::write(&colors, "@define-color bg #112233;\n").unwrap();
        let main = dir.join("main.rasi");
        fs::write(
            &main,
            "@import \"colors.rasi\";\nwindow { background-color: @bg; border: 1px; }\n",
        )
        .unwrap();
        let cache = dir.join("cache");
        let first = load_theme_with_cache_dir(&main, &cache).unwrap();
        assert!(first.parsed);
        assert_eq!(
            first.theme.background,
            Some(Color::parse("#112233").unwrap())
        );
        let second = load_theme_with_cache_dir(&main, &cache).unwrap();
        assert!(second.cache_hit && !second.parsed);
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(&colors, "@define-color bg #445566;\n").unwrap();
        let third = load_theme_with_cache_dir(&main, &cache).unwrap();
        assert!(third.parsed && !third.cache_hit);
        assert_eq!(
            third.theme.background,
            Some(Color::parse("#445566").unwrap())
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn malformed_theme_does_not_panic() {
        let dir = temp_dir("malformed");
        let path = dir.join("bad.rasi");
        fs::write(
            &path,
            "window { background-color: #fff; padding: 4px;\nbroken declaration; element { color: red; }",
        )
        .unwrap();
        let loaded = load_theme_with_cache_dir(&path, &dir.join("cache")).unwrap();
        assert_eq!(loaded.theme.background, Some(Color::parse("#fff").unwrap()));
        assert!(!loaded.theme.warnings.is_empty());
        // Missing files return a clear error.
        assert!(load_theme_with_cache_dir(&dir.join("missing.rasi"), &dir.join("cache")).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_theme_maps_into_config_layout_and_colors() {
        let dir = temp_dir("apply");
        let path = dir.join("theme.rasi");
        fs::write(&path, SAMPLE).unwrap();
        let loaded = load_theme_with_cache_dir(&path, &dir.join("cache")).unwrap();
        let mut cfg = crate::config::Config::defaults();
        cfg.apply_rasi_theme(&loaded.theme).unwrap();
        assert_eq!(cfg.colors.background, Color::parse("#1e1e2e").unwrap());
        assert_eq!(
            cfg.colors.selection_background,
            Color::parse("#45475a").unwrap()
        );
        let layout = cfg.layout_for("dmenu").unwrap();
        assert_eq!(layout.font, "JetBrainsMono Nerd Font");
        assert_eq!(layout.font_size, 14.0);
        assert_eq!(layout.padding, 14.0);
        assert_eq!(layout.border_width, 2.0);
        assert_eq!(layout.border_radius, 10.0);
        assert_eq!(layout.lines, 6);
        assert_eq!(layout.width, Dimension::Px(700.0));
        assert_eq!(layout.height, Some(Dimension::Px(420.0)));
        assert!(layout.row_height.is_some());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolves_rofi_theme_directive_and_tracks_sources() {
        let dir = temp_dir("rofi-theme");
        let themes = dir.join("themes");
        fs::create_dir_all(&themes).unwrap();
        let theme = themes.join("demo.rasi");
        fs::write(
            &theme,
            "@define-color bg #123456;\nwindow { background-color: @bg; border: 1px; }\n",
        )
        .unwrap();
        let config = dir.join("config.rasi");
        fs::write(
            &config,
            "@theme \"demo\"\n@define-color fg #eeeeee;\nelement-text { text-color: @fg; }\nwindow { text-color: @fg; }\n",
        )
        .unwrap();
        let cache = dir.join("cache");
        let dirs = vec![themes.clone()];
        let first = load_theme_with_cache_dir_and_theme_dirs(&config, &cache, &dirs).unwrap();
        assert_eq!(
            first.theme.background,
            Some(Color::parse("#123456").unwrap())
        );
        assert_eq!(
            first.theme.foreground,
            Some(Color::parse("#eeeeee").unwrap())
        );
        assert!(first
            .theme
            .warnings
            .iter()
            .all(|w| !w.contains("not found")));
        let second = load_theme_with_cache_dir_and_theme_dirs(&config, &cache, &dirs).unwrap();
        assert!(second.cache_hit && !second.parsed);
        // A change in the @theme file must invalidate the compiled cache.
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(
            &theme,
            "@define-color bg #abcdef;\nwindow { background-color: @bg; border: 1px; }\n",
        )
        .unwrap();
        let third = load_theme_with_cache_dir_and_theme_dirs(&config, &cache, &dirs).unwrap();
        assert!(third.parsed && !third.cache_hit);
        assert_eq!(
            third.theme.background,
            Some(Color::parse("#abcdef").unwrap())
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_rofi_theme_warns_but_keeps_other_rules() {
        let dir = temp_dir("rofi-theme-missing");
        let config = dir.join("config.rasi");
        fs::write(
            &config,
            "@theme \"does-not-exist\"\nwindow { background-color: #101010; }\n",
        )
        .unwrap();
        let loaded =
            load_theme_with_cache_dir_and_theme_dirs(&config, &dir.join("cache"), &[]).unwrap();
        assert_eq!(
            loaded.theme.background,
            Some(Color::parse("#101010").unwrap())
        );
        assert!(loaded
            .theme
            .warnings
            .iter()
            .any(|warning| warning.contains("not found")));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn strip_comments_preserves_non_ascii_and_quoted_markers() {
        let input = "// línea comentada\n@import \"thèmes/日本語.rasi\";\n/* bloque 日本 */\nwindow { font: \"Noto Sans 日本語 14\"; /* ünï */ background-color: #101010; } // final\n";
        let stripped = strip_comments(input);
        assert!(stripped.contains("@import \"thèmes/日本語.rasi\";"));
        assert!(stripped.contains("font: \"Noto Sans 日本語 14\";"));
        assert!(stripped.contains("background-color: #101010;"));
        assert!(!stripped.contains("comentada"));
        assert!(!stripped.contains("bloque"));
        assert!(!stripped.contains("final"));
        let quoted = strip_comments("window { font: \"A // B /* C */ 日本\"; }");
        assert_eq!(quoted, "window { font: \"A // B /* C */ 日本\"; }");
    }

    #[test]
    fn loads_non_ascii_import_and_font() {
        let dir = temp_dir("non-ascii");
        fs::write(dir.join("thèmes.rasi"), "@define-color bg #123456;\n").unwrap();
        let main = dir.join("main.rasi");
        fs::write(
            &main,
            "/* thème 日本語 */\n@import \"thèmes.rasi\";\nwindow { background-color: @bg; font: \"Noto Sans 日本語 14\"; }\n",
        )
        .unwrap();
        let loaded = load_theme_with_cache_dir(&main, &dir.join("cache")).unwrap();
        assert_eq!(
            loaded.theme.background,
            Some(Color::parse("#123456").unwrap())
        );
        assert_eq!(loaded.theme.font.as_deref(), Some("Noto Sans 日本語"));
        assert_eq!(loaded.theme.font_size, Some(14.0));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn specific_selectors_beat_later_wildcards() {
        let mut warnings = Vec::new();
        let theme = parse_theme(
            r#"
            * { background-color: #111111; text-color: #aaaaaa; font: "Wildcard 15"; }
            window { background-color: #222222; }
            element selected { background-color: #444444; }
            * { background-color: #333333; }
            "#,
            &mut warnings,
        );
        // `window` and `element selected` win over the trailing wildcard.
        assert_eq!(theme.background, Some(Color::parse("#222222").unwrap()));
        assert_eq!(
            theme.selection_background,
            Some(Color::parse("#444444").unwrap())
        );
        assert_eq!(theme.foreground, Some(Color::parse("#aaaaaa").unwrap()));
        assert_eq!(theme.font.as_deref(), Some("Wildcard"));
        assert_eq!(theme.font_size, Some(15.0));
    }

    #[test]
    fn equal_specificity_uses_later_rule() {
        let mut warnings = Vec::new();
        let theme = parse_theme(
            r#"
            window { background-color: #111111; }
            window { background-color: #222222; }
            * { background-color: #333333; }
            element selected { background-color: #444444; }
            element selected { background-color: #555555; }
            "#,
            &mut warnings,
        );
        assert_eq!(theme.background, Some(Color::parse("#222222").unwrap()));
        assert_eq!(
            theme.selection_background,
            Some(Color::parse("#555555").unwrap())
        );
    }

    #[test]
    fn import_cycles_warn_and_terminate() {
        let dir = temp_dir("cycle");
        let a = dir.join("a.rasi");
        let b = dir.join("b.rasi");
        fs::write(&a, "@import \"b.rasi\";\n@define-color bg #111111;\n").unwrap();
        fs::write(&b, "@import \"a.rasi\";\n@define-color fg #222222;\n").unwrap();
        let main = dir.join("main.rasi");
        fs::write(
            &main,
            "@import \"a.rasi\";\nwindow { background-color: @bg; text-color: @fg; }\n",
        )
        .unwrap();
        let loaded = load_theme_with_cache_dir(&main, &dir.join("cache")).unwrap();
        assert_eq!(
            loaded.theme.background,
            Some(Color::parse("#111111").unwrap())
        );
        assert_eq!(
            loaded.theme.foreground,
            Some(Color::parse("#222222").unwrap())
        );
        assert!(loaded
            .theme
            .warnings
            .iter()
            .any(|warning| warning.contains("cycle")));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn import_count_is_capped() {
        let dir = temp_dir("count-cap");
        let mut main_body = String::new();
        for index in 0..MAX_IMPORTS + 4 {
            let name = format!("part{index}.rasi");
            fs::write(
                dir.join(&name),
                format!("@define-color c{index} #101010;\n"),
            )
            .unwrap();
            main_body.push_str(&format!("@import \"{name}\";\n"));
        }
        main_body.push_str("window { background-color: #123456; }\n");
        let main = dir.join("main.rasi");
        fs::write(&main, main_body).unwrap();
        let loaded = load_theme_with_cache_dir(&main, &dir.join("cache")).unwrap();
        assert!(loaded
            .theme
            .warnings
            .iter()
            .any(|warning| warning.contains("limit of")));
        assert_eq!(
            loaded.theme.background,
            Some(Color::parse("#123456").unwrap())
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn import_depth_is_capped() {
        let dir = temp_dir("depth-cap");
        for index in 0..MAX_IMPORT_DEPTH + 4 {
            let name = format!("d{index}.rasi");
            let body = if index == 0 {
                format!("@import \"d{}.rasi\";\n", index + 1)
            } else {
                format!(
                    "@import \"d{}.rasi\";\n@define-color c{index} #101010;\n",
                    index + 1
                )
            };
            fs::write(dir.join(&name), body).unwrap();
        }
        let main = dir.join("main.rasi");
        fs::write(&main, "@import \"d0.rasi\";\nwindow { border: 1px; }\n").unwrap();
        let loaded = load_theme_with_cache_dir(&main, &dir.join("cache")).unwrap();
        assert!(loaded
            .theme
            .warnings
            .iter()
            .any(|warning| warning.contains("nesting too deep")));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn import_total_size_is_capped() {
        let dir = temp_dir("size-cap");
        let mut main_body = String::new();
        // Each file stays below the per-file text limit but the combined
        // size exceeds the import budget after a handful of files.
        let chunk = format!("/* {} */\n", "x".repeat(512 * 1024));
        for index in 0..12 {
            let name = format!("big{index}.rasi");
            fs::write(dir.join(&name), &chunk).unwrap();
            main_body.push_str(&format!("@import \"{name}\";\n"));
        }
        main_body.push_str("window { background-color: #654321; }\n");
        let main = dir.join("main.rasi");
        fs::write(&main, main_body).unwrap();
        let loaded = load_theme_with_cache_dir(&main, &dir.join("cache")).unwrap();
        assert!(loaded
            .theme
            .warnings
            .iter()
            .any(|warning| warning.contains("total size exceeds")));
        assert_eq!(
            loaded.theme.background,
            Some(Color::parse("#654321").unwrap())
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn import_escapes_are_rejected() {
        let dir = temp_dir("escape");
        let outside = dir.parent().unwrap().join(format!(
            "foto-rasi-outside-{}-{}.rasi",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        fs::write(&outside, "@define-color leaked #ff0000;\n").unwrap();
        let theme_dir = dir.join("themes");
        fs::create_dir_all(&theme_dir).unwrap();
        let main = theme_dir.join("main.rasi");
        fs::write(
            &main,
            format!(
                "@import \"../escape.rasi\";\n@import \"{}\";\nwindow {{ background-color: #010203; }}\n",
                outside.display()
            ),
        )
        .unwrap();
        let cache = dir.join("cache");
        let loaded = load_theme_with_cache_dir(&main, &cache).unwrap();
        assert_eq!(
            loaded.theme.background,
            Some(Color::parse("#010203").unwrap())
        );
        let warnings = &loaded.theme.warnings;
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("escapes the theme directory")),
            "warnings: {warnings:?}"
        );
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("outside the theme directory")),
            "warnings: {warnings:?}"
        );
        // A symlink inside the theme directory that points outside is also
        // refused instead of leaking the target.
        let link = theme_dir.join("link.rasi");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        let main2 = theme_dir.join("main2.rasi");
        fs::write(&main2, "@import \"link.rasi\";\nwindow { border: 1px; }\n").unwrap();
        let second = load_theme_with_cache_dir(&main2, &cache).unwrap();
        assert!(
            second
                .theme
                .warnings
                .iter()
                .any(|warning| warning.contains("symlink")),
            "warnings: {:?}",
            second.theme.warnings
        );
        let _ = fs::remove_file(&outside);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rofi_theme_directive_cannot_escape_search_dirs() {
        let dir = temp_dir("theme-escape");
        let outside = dir.parent().unwrap().join(format!(
            "foto-rofi-outside-{}-{}.rasi",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        fs::write(&outside, "@define-color bg #ff0000;\n").unwrap();
        let main = dir.join("config.rasi");
        fs::write(
            &main,
            format!(
                "@theme \"{}\"\nwindow {{ background-color: #0a0b0c; }}\n",
                outside.display()
            ),
        )
        .unwrap();
        let loaded =
            load_theme_with_cache_dir_and_theme_dirs(&main, &dir.join("cache"), &[]).unwrap();
        assert_eq!(
            loaded.theme.background,
            Some(Color::parse("#0a0b0c").unwrap())
        );
        let _ = fs::remove_file(&outside);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rasi_direction_and_text_align_map_and_cache() {
        let dir = temp_dir("direction");
        let path = dir.join("rtl.rasi");
        fs::write(
            &path,
            "window { direction: rtl; text-align: right; background-color: #101010; }\n",
        )
        .unwrap();
        let cache = dir.join("cache");
        let loaded = load_theme_with_cache_dir(&path, &cache).unwrap();
        assert!(loaded.parsed && !loaded.cache_hit);
        assert_eq!(
            loaded.theme.direction,
            Some(crate::config::DirectionMode::Rtl)
        );
        assert_eq!(
            loaded.theme.text_align,
            Some(crate::config::TextAlignMode::Right)
        );
        assert!(
            loaded.theme.warnings.is_empty(),
            "{:?}",
            loaded.theme.warnings
        );

        // Cached round trip preserves both values.
        let second = load_theme_with_cache_dir(&path, &cache).unwrap();
        assert!(second.cache_hit && !second.parsed);
        assert_eq!(
            second.theme.direction,
            Some(crate::config::DirectionMode::Rtl)
        );
        assert_eq!(
            second.theme.text_align,
            Some(crate::config::TextAlignMode::Right)
        );

        // apply_rasi_theme writes both into the base layout.
        let mut cfg = crate::config::Config::defaults();
        cfg.apply_rasi_theme(&loaded.theme).unwrap();
        let layout = cfg.layout_for("dmenu").unwrap();
        assert_eq!(layout.direction, crate::config::DirectionMode::Rtl);
        assert_eq!(layout.text_align, crate::config::TextAlignMode::Right);

        // Invalid values warn and leave the fields unset (no panic).
        let bad = dir.join("bad.rasi");
        fs::write(
            &bad,
            "window { direction: sideways; text-align: justify; }\n",
        )
        .unwrap();
        let bad_loaded = load_theme_with_cache_dir(&bad, &cache).unwrap();
        assert_eq!(bad_loaded.theme.direction, None);
        assert_eq!(bad_loaded.theme.text_align, None);
        assert!(bad_loaded
            .theme
            .warnings
            .iter()
            .any(|w| w.contains("direction")));
        assert!(bad_loaded
            .theme
            .warnings
            .iter()
            .any(|w| w.contains("text-align")));

        // The old cache magic is rejected so stale entries are reparsed.
        let mut stale = encode_cache(&path, &[], &loaded.theme);
        stale[..CACHE_MAGIC.len()].copy_from_slice(b"FOTORASI1");
        assert!(decode_cache(&stale).is_err());
        let good = encode_cache(&path, &[], &loaded.theme);
        assert!(decode_cache(&good).unwrap().2.direction.is_some());
        let _ = fs::remove_dir_all(&dir);
    }
}
