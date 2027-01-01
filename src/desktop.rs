//! Parsing freedesktop.org `.desktop` files.

use crate::util::split_command_line;
use std::path::PathBuf;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DesktopFile {
    pub name: String,
    pub generic_name: Option<String>,
    pub keywords: Vec<String>,
    pub exec: Vec<String>,
    pub icon: Option<String>,
    pub startup_wm_class: Option<String>,
    pub terminal: bool,
    pub path: Option<PathBuf>,
    pub hidden: bool,
    pub no_display: bool,
    pub only_show_in: Vec<String>,
    pub not_show_in: Vec<String>,
    pub try_exec: Option<String>,
    pub ty: Option<String>,
}

fn unescape(value: &str) -> String {
    let mut out = String::new();
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('s') => out.push(' '),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('\\') => out.push('\\'),
            Some(';') => out.push(';'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

fn split_list(value: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut current = String::new();
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some(';') => current.push(';'),
                Some('s') => current.push(' '),
                Some('n') => current.push('\n'),
                Some('t') => current.push('\t'),
                Some('r') => current.push('\r'),
                Some('\\') => current.push('\\'),
                Some(other) => {
                    current.push('\\');
                    current.push(other);
                }
                None => current.push('\\'),
            }
        } else if c == ';' {
            let item = current.trim();
            if !item.is_empty() {
                items.push(item.to_string());
            }
            current.clear();
        } else {
            current.push(c);
        }
    }
    let item = current.trim();
    if !item.is_empty() {
        items.push(item.to_string());
    }
    items
}

fn strip_field_codes(token: &str) -> String {
    let mut out = String::new();
    let mut chars = token.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('%') => out.push('%'),
            // f F u U d D n N i c k v m are field codes; nothing is added.
            Some('f' | 'F' | 'u' | 'U' | 'd' | 'D' | 'n' | 'N' | 'i' | 'c' | 'k' | 'v' | 'm') => {}
            Some(other) => {
                // Unknown field code: drop the '%' and keep the character.
                out.push(other);
            }
            None => {}
        }
    }
    out
}

/// Build the locale fallback chain used for localized keys.
pub fn locale_candidates_for(locale: &str) -> Vec<String> {
    let locale = locale.trim();
    if locale.is_empty() || locale == "C" || locale == "POSIX" {
        return Vec::new();
    }
    let (base_mod, modifier) = match locale.split_once('@') {
        Some((b, m)) => (b, Some(m)),
        None => (locale, None),
    };
    let (base, encoding) = match base_mod.split_once('.') {
        Some((b, e)) => (b, Some(e)),
        None => (base_mod, None),
    };
    let (lang, country) = match base.split_once('_') {
        Some((l, c)) => (l, Some(c)),
        None => (base, None),
    };

    let mut out: Vec<String> = Vec::new();
    let mut push = |value: String| {
        if !value.is_empty() && !out.contains(&value) {
            out.push(value);
        }
    };
    let full = locale.to_string();
    push(full);
    if let Some(c) = country {
        if let Some(e) = encoding {
            if let Some(m) = modifier {
                push(format!("{lang}_{c}.{e}@{m}"));
            }
            push(format!("{lang}_{c}.{e}"));
        }
        if let Some(m) = modifier {
            push(format!("{lang}_{c}@{m}"));
        }
        push(format!("{lang}_{c}"));
    }
    if let Some(e) = encoding {
        if let Some(m) = modifier {
            push(format!("{lang}.{e}@{m}"));
        }
        push(format!("{lang}.{e}"));
    }
    if let Some(m) = modifier {
        push(format!("{lang}@{m}"));
    }
    push(lang.to_string());
    out
}

/// Locale fallback chain from the process environment (`LC_ALL`, then
/// `LC_MESSAGES`, then `LANG`, plus the `LANGUAGE` priority list).
pub fn locale_candidates_from_env() -> Vec<String> {
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|name| {
        std::env::var(name)
            .ok()
            .filter(|value| !value.trim().is_empty())
    });
    let mut out = locale
        .map(|l| locale_candidates_for(&l))
        .unwrap_or_default();
    if let Ok(language) = std::env::var("LANGUAGE") {
        for part in language.split(':') {
            for candidate in locale_candidates_for(part) {
                if !out.contains(&candidate) {
                    out.push(candidate);
                }
            }
        }
    }
    out
}

/// `XDG_CURRENT_DESKTOP` split into names.
pub fn current_desktops_from_env() -> Vec<String> {
    std::env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .split(':')
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .collect()
}

/// Parse the content of a `.desktop` file.
///
/// Only the `[Desktop Entry]` group is used. Localized fields are resolved
/// against `locale_candidates` (most specific first). Returns `None` when no
/// entry name can be found.
pub fn parse_desktop(content: &str, locale_candidates: &[String]) -> Option<DesktopFile> {
    let mut entries: Vec<(String, String)> = Vec::new();
    let mut in_desktop_entry = false;
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_desktop_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_desktop_entry {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            entries.push((key.trim().to_string(), value.trim().to_string()));
        }
    }

    let lookup = |key: &str| -> Option<&str> {
        entries
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    };
    let localized = |key: &str| -> Option<String> {
        for locale in locale_candidates {
            let locale_key = format!("{key}[{locale}]");
            if let Some(value) = lookup(&locale_key) {
                return Some(unescape(value));
            }
        }
        lookup(key).map(unescape)
    };
    let localized_list = |key: &str| -> Vec<String> {
        for locale in locale_candidates {
            let locale_key = format!("{key}[{locale}]");
            if let Some(value) = lookup(&locale_key) {
                return split_list(value);
            }
        }
        lookup(key).map(split_list).unwrap_or_default()
    };
    let boolean = |key: &str| -> bool {
        lookup(key)
            .map(|v| v.trim().eq_ignore_ascii_case("true"))
            .unwrap_or(false)
    };

    let name = localized("Name").unwrap_or_default();
    if name.is_empty() {
        return None;
    }
    let exec_raw = lookup("Exec").unwrap_or("");
    let exec: Vec<String> = split_command_line(exec_raw)
        .into_iter()
        .map(|token| strip_field_codes(&unescape(&token)))
        .filter(|token| !token.is_empty())
        .collect();

    Some(DesktopFile {
        name,
        generic_name: localized("GenericName").filter(|s| !s.is_empty()),
        keywords: localized_list("Keywords"),
        exec,
        icon: lookup("Icon").map(unescape).filter(|s| !s.is_empty()),
        startup_wm_class: lookup("StartupWMClass")
            .map(unescape)
            .filter(|s| !s.is_empty()),
        terminal: boolean("Terminal"),
        path: lookup("Path")
            .map(|p| PathBuf::from(unescape(p)))
            .filter(|p| !p.as_os_str().is_empty()),
        hidden: boolean("Hidden"),
        no_display: boolean("NoDisplay"),
        only_show_in: lookup("OnlyShowIn").map(split_list).unwrap_or_default(),
        not_show_in: lookup("NotShowIn").map(split_list).unwrap_or_default(),
        try_exec: lookup("TryExec").map(unescape).filter(|s| !s.is_empty()),
        ty: lookup("Type").map(unescape),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"[Desktop Entry]
Type=Application
Name=Firefox
Name[de]=Feuerfuchs
GenericName=Web Browser
GenericName[de]=Webbrowser
Keywords=internet;browser;
Exec=/usr/lib/firefox/firefox %u --profile %f
Icon=firefox
Terminal=false
Path=/tmp/work
OnlyShowIn=sway;Hyprland;
NotShowIn=GNOME;
TryExec=firefox
"#;

    #[test]
    fn parses_fields_and_strips_exec_field_codes() {
        let f = parse_desktop(SAMPLE, &["de".to_string()]).unwrap();
        assert_eq!(f.name, "Feuerfuchs");
        assert_eq!(f.generic_name.as_deref(), Some("Webbrowser"));
        assert_eq!(f.keywords, vec!["internet", "browser"]);
        assert_eq!(f.exec, vec!["/usr/lib/firefox/firefox", "--profile"]);
        assert_eq!(f.icon.as_deref(), Some("firefox"));
        assert!(!f.terminal);
        assert_eq!(f.path, Some(PathBuf::from("/tmp/work")));
        assert_eq!(f.only_show_in, vec!["sway", "Hyprland"]);
        assert_eq!(f.not_show_in, vec!["GNOME"]);
        assert_eq!(f.try_exec.as_deref(), Some("firefox"));
        assert_eq!(f.ty.as_deref(), Some("Application"));
    }

    #[test]
    fn locale_chain_picks_most_specific_available() {
        let candidates = locale_candidates_for("sr_RS.UTF-8@latin");
        assert!(candidates.contains(&"sr_RS@latin".to_string()));
        assert!(candidates.contains(&"sr_RS".to_string()));
        assert!(candidates.contains(&"sr".to_string()));
        assert!(candidates.contains(&"sr@latin".to_string()));
        let content =
            "[Desktop Entry]\nName=Base\nName[sr]=Serbian\nName[sr_RS@latin]=Latin\nExec=app\n";
        let f = parse_desktop(content, &candidates).unwrap();
        assert_eq!(f.name, "Latin");
        let f = parse_desktop(content, &locale_candidates_for("sr_RS")).unwrap();
        assert_eq!(f.name, "Serbian");
        let f = parse_desktop(content, &locale_candidates_for("C")).unwrap();
        assert_eq!(f.name, "Base");
    }

    #[test]
    fn parses_escapes_and_flags() {
        let content = "[Desktop Entry]\nName=My\\sApp\\nTwo\nExec=app %% --x\\\\y\nTerminal=true\nHidden=true\nNoDisplay=true\n";
        let f = parse_desktop(content, &[]).unwrap();
        assert_eq!(f.name, "My App\nTwo");
        assert_eq!(f.exec, vec!["app", "%", "--x\\y"]);
        assert!(f.terminal);
        assert!(f.hidden);
        assert!(f.no_display);
    }

    #[test]
    fn missing_name_returns_none() {
        assert!(parse_desktop("[Desktop Entry]\nExec=app", &[]).is_none());
        assert!(parse_desktop("[Other]\nName=X", &[]).is_none());
    }

    #[test]
    fn reads_and_unescapes_startup_wm_class() {
        let content = "[Desktop Entry]\nName=App\nExec=app\nStartupWMClass=My\\sApp\n";
        let f = parse_desktop(content, &[]).unwrap();
        assert_eq!(f.startup_wm_class.as_deref(), Some("My App"));
        // Empty or missing StartupWMClass stays None.
        let f = parse_desktop(
            "[Desktop Entry]\nName=App\nExec=app\nStartupWMClass=\n",
            &[],
        )
        .unwrap();
        assert_eq!(f.startup_wm_class, None);
        let f = parse_desktop("[Desktop Entry]\nName=App\nExec=app\n", &[]).unwrap();
        assert_eq!(f.startup_wm_class, None);
    }
}
