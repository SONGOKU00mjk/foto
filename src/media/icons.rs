//! Desktop icon theme lookup for drun, dmenu metadata, and the filebrowser.

use crate::xdg;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

const SIZES: [&str; 8] = [
    "48x48", "64x64", "128x128", "256x256", "32x32", "96x96", "512x512", "scalable",
];
const CATEGORIES: [&str; 6] = [
    "apps",
    "mimetypes",
    "places",
    "devices",
    "actions",
    "status",
];
const EXTENSIONS: [&str; 3] = ["png", "svg", "xpm"];
const PREFERRED_THEMES: [&str; 8] = [
    "hicolor",
    "Adwaita",
    "gnome",
    "Papirus",
    "Papirus-Dark",
    "breeze",
    "breeze-dark",
    "elementary",
];

pub struct IconLoader {
    themes: Vec<PathBuf>,
    pixmap_dirs: Vec<PathBuf>,
    cache: HashMap<String, Option<PathBuf>>,
}

impl IconLoader {
    pub fn new() -> Self {
        let mut icon_roots: Vec<PathBuf> = Vec::new();
        icon_roots.push(xdg::home().join(".icons"));
        icon_roots.push(xdg::data_home().join("icons"));
        for dir in xdg::data_dirs() {
            icon_roots.push(dir.join("icons"));
        }
        let mut pixmap_dirs: Vec<PathBuf> = Vec::new();
        pixmap_dirs.push(xdg::data_home().join("pixmaps"));
        for dir in xdg::data_dirs() {
            pixmap_dirs.push(dir.join("pixmaps"));
        }
        Self::with_roots(icon_roots, pixmap_dirs)
    }

    /// Build a loader from explicit icon roots (directories containing theme
    /// folders) and direct pixmap directories. Used by tests and by `new`.
    pub fn with_roots(icon_roots: Vec<PathBuf>, pixmap_dirs: Vec<PathBuf>) -> Self {
        let mut themes: Vec<PathBuf> = Vec::new();
        for root in icon_roots {
            let Ok(read) = std::fs::read_dir(&root) else {
                continue;
            };
            for entry in read.filter_map(Result::ok) {
                let path = entry.path();
                if path.is_dir() {
                    themes.push(path);
                }
            }
        }
        // Preferred themes first, then the rest by name for determinism.
        themes.sort_by_key(|path| {
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            let rank = PREFERRED_THEMES
                .iter()
                .position(|theme| theme.eq_ignore_ascii_case(&name))
                .unwrap_or(PREFERRED_THEMES.len());
            (rank, name.to_lowercase())
        });
        themes.dedup();
        IconLoader {
            themes,
            pixmap_dirs,
            cache: HashMap::new(),
        }
    }

    /// Resolve an icon name or path to a readable image file. Results
    /// (including misses) are cached per loader.
    pub fn resolve(&mut self, icon: &str) -> Option<PathBuf> {
        let icon = icon.trim();
        if icon.is_empty() {
            return None;
        }
        if let Some(cached) = self.cache.get(icon) {
            return cached.clone();
        }
        let resolved = self.lookup_uncached(icon);
        self.cache.insert(icon.to_string(), resolved.clone());
        resolved
    }

    fn lookup_uncached(&self, icon: &str) -> Option<PathBuf> {
        // Absolute or relative paths are accepted directly (dmenu icon paths
        // and absolute Icon= values in desktop files), but never paths that
        // traverse upwards via '..': those could escape the theme/pixmap
        // roots and read arbitrary files.
        if icon.split('/').any(|part| part == "..") {
            return None;
        }
        let expanded = if let Some(rest) = icon.strip_prefix("~/") {
            xdg::home().join(rest)
        } else {
            PathBuf::from(icon)
        };
        if icon.contains('/') {
            // A direct path is only reported when it resolves to a readable
            // regular file (never a directory, socket, or dangling symlink).
            return crate::util::is_readable_regular_file(&expanded).then_some(expanded);
        }

        let (base, preferred_ext) = match icon.rsplit_once('.') {
            Some((base, ext)) if matches!(ext, "png" | "svg" | "xpm") => (base, Some(ext)),
            _ => (icon, None),
        };
        let extensions: Vec<&str> = match preferred_ext {
            Some(ext) => std::iter::once(ext)
                .chain(EXTENSIONS.iter().copied().filter(|other| *other != ext))
                .collect(),
            None => EXTENSIONS.to_vec(),
        };

        for theme in &self.themes {
            for size in SIZES {
                for category in CATEGORIES {
                    for ext in &extensions {
                        let candidate = theme
                            .join(size)
                            .join(category)
                            .join(format!("{base}.{ext}"));
                        if let Some(validated) = self.validated_inside(theme, &candidate) {
                            return Some(validated);
                        }
                    }
                }
            }
            // Some themes keep a flat or scalable-only layout.
            for ext in &extensions {
                let candidate = theme.join(format!("{base}.{ext}"));
                if let Some(validated) = self.validated_inside(theme, &candidate) {
                    return Some(validated);
                }
            }
        }
        for dir in &self.pixmap_dirs {
            for ext in &extensions {
                let candidate = dir.join(format!("{base}.{ext}"));
                if let Some(validated) = self.validated_inside(dir, &candidate) {
                    return Some(validated);
                }
            }
        }
        None
    }

    /// Validate a theme/pixmap lookup candidate: the file must be a readable
    /// regular file whose canonical target stays inside `root` (so a planted
    /// symlink cannot make the loader read files outside the icon roots).
    fn validated_inside(&self, root: &Path, candidate: &Path) -> Option<PathBuf> {
        if !crate::util::is_readable_regular_file(candidate) {
            return None;
        }
        let canonical_root = fs::canonicalize(root).ok()?;
        let canonical_candidate = fs::canonicalize(candidate).ok()?;
        if canonical_candidate.starts_with(&canonical_root) {
            Some(candidate.to_path_buf())
        } else {
            None
        }
    }

    /// Resolve a list of alternative names in order (e.g. folder fallbacks).
    pub fn resolve_any(&mut self, names: &[&str]) -> Option<PathBuf> {
        for name in names {
            if let Some(path) = self.resolve(name) {
                return Some(path);
            }
        }
        None
    }

    pub fn cache_len(&self) -> usize {
        self.cache.len()
    }
}

impl Default for IconLoader {
    fn default() -> Self {
        Self::new()
    }
}

/// Primary icon name for a directory.
pub fn folder_icon() -> &'static str {
    "folder"
}

/// Primary icon name for a non-image file based on its extension.
pub fn mime_icon_for(path: &Path) -> &'static str {
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match extension.as_str() {
        "pdf" => "application-pdf",
        "zip" | "tar" | "gz" | "xz" | "bz2" | "7z" | "rar" | "zst" => "package-x-generic",
        "txt" | "md" | "log" | "rst" | "nfo" | "cfg" | "conf" | "toml" | "json" | "yaml"
        | "yml" => "text-x-generic",
        "doc" | "docx" | "odt" | "rtf" => "x-office-document",
        "xls" | "xlsx" | "ods" | "csv" => "x-office-spreadsheet",
        "ppt" | "pptx" | "odp" => "x-office-presentation",
        "html" | "htm" => "text-html",
        "mp3" | "flac" | "ogg" | "opus" | "wav" | "m4a" => "audio-x-generic",
        "mp4" | "mkv" | "webm" | "avi" | "mov" | "flv" => "video-x-generic",
        "sh" | "bash" | "zsh" | "py" | "rs" | "c" | "h" | "js" | "ts" => "text-x-script",
        "iso" | "img" => "application-x-cd-image",
        _ => "text-x-generic",
    }
}

/// Fallback names to try when the primary file/directory icon is missing.
pub fn fallbacks_for(icon: &str) -> Vec<&'static str> {
    match icon {
        "folder" => vec!["inode-directory", "folder-open", "places-folder"],
        "text-x-generic" => vec!["application-x-generic", "text-plain"],
        "package-x-generic" => vec!["application-x-archive", "text-x-generic"],
        "text-x-script" => vec!["text-x-generic"],
        "application-pdf" => vec!["x-office-document", "text-x-generic"],
        "x-office-document" => vec!["text-x-generic"],
        "x-office-spreadsheet" => vec!["x-office-document", "text-x-generic"],
        "x-office-presentation" => vec!["x-office-document", "text-x-generic"],
        "text-html" => vec!["text-x-generic"],
        "audio-x-generic" => vec!["video-x-generic", "application-octet-stream"],
        "video-x-generic" => vec!["audio-x-generic", "application-octet-stream"],
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn fixture(name: &str) -> (PathBuf, PathBuf, PathBuf) {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let root =
            crate::test_root().join(format!("foto-icons-test-{}-{name}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let icons = root.join("icons");
        let pixmaps = root.join("pixmaps");
        std::fs::create_dir_all(&icons).unwrap();
        std::fs::create_dir_all(&pixmaps).unwrap();
        (root, icons, pixmaps)
    }

    fn touch(path: &Path) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, b"icon").unwrap();
    }

    #[test]
    fn resolves_themed_icons_with_preference_order() {
        let (root, icons, pixmaps) = fixture("theme");
        touch(&icons.join("hicolor/48x48/apps/firefox.png"));
        touch(&icons.join("hicolor/128x128/apps/firefox.png"));
        touch(&icons.join("Adwaita/48x48/apps/firefox.svg"));
        touch(&icons.join("Adwaita/48x48/apps/folder.png"));
        touch(&icons.join("hicolor/scalable/apps/custom.svg"));
        touch(&pixmaps.join("legacy.png"));
        let mut loader = IconLoader::with_roots(vec![icons.clone()], vec![pixmaps.clone()]);

        // hicolor is preferred over Adwaita and 48x48 over larger sizes.
        assert_eq!(
            loader.resolve("firefox"),
            Some(icons.join("hicolor/48x48/apps/firefox.png"))
        );
        assert_eq!(
            loader.resolve("folder"),
            Some(icons.join("Adwaita/48x48/apps/folder.png"))
        );
        assert_eq!(
            loader.resolve("custom"),
            Some(icons.join("hicolor/scalable/apps/custom.svg"))
        );
        assert_eq!(loader.resolve("legacy"), Some(pixmaps.join("legacy.png")));
        assert_eq!(loader.resolve("missing-icon"), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn resolves_paths_and_caches_results() {
        let (root, icons, pixmaps) = fixture("paths");
        let direct = root.join("direct.png");
        std::fs::write(&direct, b"x").unwrap();
        touch(&icons.join("hicolor/48x48/apps/only.png"));
        let mut loader = IconLoader::with_roots(vec![icons.clone()], vec![pixmaps]);
        assert_eq!(
            loader.resolve(direct.to_str().unwrap()),
            Some(direct.clone())
        );
        // Paths with a '..' component are rejected outright, even if they
        // would resolve to a regular file.
        let sneaky = format!("{}/../direct.png", root.join("sub").display());
        fs::create_dir_all(root.join("sub")).unwrap();
        assert_eq!(loader.resolve(&sneaky), None);
        // A directory is never reported as an icon path.
        assert_eq!(loader.resolve(root.to_str().unwrap()), None);
        assert_eq!(loader.resolve("not-there.png"), None);
        assert_eq!(loader.cache_len(), 4);
        assert!(loader.resolve("only").is_some());
        assert_eq!(loader.cache_len(), 5);
        // The second call is a cache hit and does not hit the filesystem.
        assert!(loader.resolve("only").is_some());
        assert_eq!(loader.cache_len(), 5);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn themed_lookup_rejects_escapes_and_symlink_targets_outside_roots() {
        let (root, icons, pixmaps) = fixture("escape");
        let outside = root.join("outside.png");
        std::fs::write(&outside, b"secret").unwrap();
        touch(&icons.join("hicolor/48x48/apps/escaped.png"));
        // Replace the themed icon with a symlink pointing outside the roots.
        let planted = icons.join("hicolor/48x48/apps/escaped.png");
        std::fs::remove_file(&planted).unwrap();
        std::os::unix::fs::symlink(&outside, &planted).unwrap();
        touch(&pixmaps.join("good.png"));
        let mut loader = IconLoader::with_roots(vec![icons.clone()], vec![pixmaps.clone()]);
        assert_eq!(loader.resolve("escaped"), None);
        assert_eq!(loader.resolve("good"), Some(pixmaps.join("good.png")));
        // A symlink to a file inside the root is allowed.
        let inside = icons.join("hicolor/inside-real.png");
        std::fs::write(&inside, b"icon").unwrap();
        let link = icons.join("hicolor/48x48/apps/linked.png");
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&inside, &link).unwrap();
        assert_eq!(loader.resolve("linked"), Some(link));
        // Escaping path strings are always rejected.
        assert_eq!(loader.resolve("../outside.png"), None);
        assert_eq!(
            loader.resolve(&format!(
                "{}/../outside.png",
                icons.join("hicolor").display()
            )),
            None
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn extension_hint_and_mime_icons() {
        let (root, icons, pixmaps) = fixture("mime");
        touch(&icons.join("hicolor/48x48/mimetypes/application-pdf.png"));
        touch(&icons.join("hicolor/48x48/mimetypes/text-x-generic.svg"));
        let mut loader = IconLoader::with_roots(vec![icons.clone()], vec![pixmaps]);
        assert_eq!(
            loader.resolve_any(&["application-pdf", "text-x-generic"]),
            Some(icons.join("hicolor/48x48/mimetypes/application-pdf.png"))
        );
        assert_eq!(
            loader.resolve_any(&["unknown-doc", "text-x-generic"]),
            Some(icons.join("hicolor/48x48/mimetypes/text-x-generic.svg"))
        );
        assert_eq!(mime_icon_for(Path::new("a.pdf")), "application-pdf");
        assert_eq!(mime_icon_for(Path::new("a.unknown")), "text-x-generic");
        assert_eq!(folder_icon(), "folder");
        assert!(!fallbacks_for("text-x-generic").is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }
}
