//! `drun` mode: scan applications, filter desktop entries, cache the index.

use crate::binio::{Decoder, Encoder};
use crate::desktop::{self, DesktopFile};
use crate::entry::{Action, CommandSpec, Entry, ModeId};
use crate::frecency::Frecency;
use crate::xdg;
use std::collections::HashSet;
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

const MAGIC: &[u8] = b"FOTODRUN2";
const MAX_DEPTH: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
struct FileFingerprint {
    path: String,
    secs: i64,
    nanos: u32,
    size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct CacheKey {
    locale: String,
    desktop: String,
    files: Vec<FileFingerprint>,
}

#[derive(Debug, Clone)]
struct DrunRecord {
    name: String,
    extra: Option<String>,
    icon: Option<String>,
    exec: Vec<String>,
    cwd: Option<String>,
    terminal: bool,
    id: String,
}

pub struct LoadedDrun {
    pub entries: Vec<Entry>,
    pub warnings: Vec<String>,
}

fn file_fingerprint(path: &Path) -> FileFingerprint {
    let meta = fs::metadata(path).ok();
    let (secs, nanos) = meta
        .as_ref()
        .and_then(|meta| meta.modified().ok())
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| (duration.as_secs() as i64, duration.subsec_nanos()))
        .unwrap_or((0, 0));
    FileFingerprint {
        path: path.to_string_lossy().into_owned(),
        secs,
        nanos,
        size: meta.map(|meta| meta.len()).unwrap_or(0),
    }
}

fn current_key(
    app_dirs: &[PathBuf],
    locale_candidates: &[String],
    current_desktops: &[String],
) -> CacheKey {
    // Fingerprint every desktop file rather than the top directory mtime so
    // in-place edits (same filename, changed content) invalidate the cache.
    let mut files = Vec::new();
    for dir in app_dirs {
        if !dir.is_dir() {
            continue;
        }
        let mut found = Vec::new();
        collect_recursive(dir, dir, 0, &mut found);
        for (path, _) in found {
            files.push(file_fingerprint(&path));
        }
    }
    CacheKey {
        locale: locale_candidates.join("\x1f"),
        desktop: current_desktops.join(":"),
        files,
    }
}

fn is_executable(path: &Path) -> bool {
    fs::metadata(path)
        .map(|m| m.is_file() && (m.permissions().mode() & 0o111 != 0))
        .unwrap_or(false)
}

fn try_exec_ok(name: &str) -> bool {
    let name = name.trim();
    if name.is_empty() {
        return false;
    }
    if name.contains('/') {
        return is_executable(Path::new(name));
    }
    std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).any(|dir| is_executable(&dir.join(name))))
        .unwrap_or(false)
}

fn is_visible(entry: &DesktopFile, current_desktops: &[String]) -> bool {
    if entry.hidden || entry.no_display {
        return false;
    }
    if entry.ty.as_deref() != Some("Application") {
        return false;
    }
    if !entry.only_show_in.is_empty()
        && !entry
            .only_show_in
            .iter()
            .any(|name| current_desktops.iter().any(|d| d == name))
    {
        return false;
    }
    if entry
        .not_show_in
        .iter()
        .any(|name| current_desktops.iter().any(|d| d == name))
    {
        return false;
    }
    if let Some(try_exec) = &entry.try_exec {
        if !try_exec_ok(try_exec) {
            return false;
        }
    }
    !entry.exec.is_empty()
}

fn desktop_id_for(path: &Path, base: &Path) -> String {
    let rel = path.strip_prefix(base).unwrap_or(path);
    rel.components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("-")
}

fn collect_recursive(dir: &Path, base: &Path, depth: usize, out: &mut Vec<(PathBuf, String)>) {
    if depth > MAX_DEPTH {
        return;
    }
    let Ok(read) = fs::read_dir(dir) else {
        return;
    };
    let mut items: Vec<_> = read.filter_map(Result::ok).collect();
    items.sort_by_key(|item| item.file_name());
    for item in items {
        let path = item.path();
        let Ok(file_type) = item.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            collect_recursive(&path, base, depth + 1, out);
        } else if path.extension().is_some_and(|ext| ext == "desktop") && path.is_file() {
            let id = desktop_id_for(&path, base);
            out.push((path, id));
        }
    }
}

fn record_from(mut entry: DesktopFile, id: String) -> DrunRecord {
    let mut extra_parts: Vec<String> = Vec::new();
    if let Some(generic) = entry.generic_name.take() {
        extra_parts.push(generic);
    }
    extra_parts.append(&mut entry.keywords);
    let extra = if extra_parts.is_empty() {
        None
    } else {
        Some(extra_parts.join(" "))
    };
    DrunRecord {
        name: entry.name,
        extra,
        icon: entry.icon,
        exec: entry.exec,
        cwd: entry.path.map(|p| p.to_string_lossy().into_owned()),
        terminal: entry.terminal,
        id,
    }
}

fn scan(
    app_dirs: &[PathBuf],
    locale_candidates: &[String],
    current_desktops: &[String],
    warnings: &mut Vec<String>,
) -> Vec<DrunRecord> {
    let mut records = Vec::new();
    let mut seen_ids: HashSet<String> = HashSet::new();

    for dir in app_dirs {
        if !dir.is_dir() {
            continue;
        }
        let mut files = Vec::new();
        collect_recursive(dir, dir, 0, &mut files);
        files.sort_by(|a, b| a.0.cmp(&b.0));
        for (path, id) in files {
            // Higher priority directories shadow lower ones, even if the
            // higher-priority file is hidden or invalid.
            if !seen_ids.insert(id.clone()) {
                continue;
            }
            let content = match fs::read_to_string(&path) {
                Ok(content) => content,
                Err(err) => {
                    warnings.push(format!("cannot read {}: {err}", path.display()));
                    continue;
                }
            };
            let Some(entry) = desktop::parse_desktop(&content, locale_candidates) else {
                continue;
            };
            if !is_visible(&entry, current_desktops) {
                continue;
            }
            records.push(record_from(entry, id));
        }
    }

    records.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    records
}

fn encode_cache(key: &CacheKey, records: &[DrunRecord]) -> Vec<u8> {
    let mut enc = Encoder::new();
    enc.bytes(MAGIC);
    enc.str(&key.locale);
    enc.str(&key.desktop);
    enc.u32(key.files.len() as u32);
    for file in &key.files {
        enc.str(&file.path);
        enc.i64(file.secs);
        enc.u32(file.nanos);
        enc.u64(file.size);
    }
    enc.u32(records.len() as u32);
    for record in records {
        enc.str(&record.name);
        enc.opt_str(record.extra.as_deref());
        enc.opt_str(record.icon.as_deref());
        enc.u32(record.exec.len() as u32);
        for arg in &record.exec {
            enc.str(arg);
        }
        enc.opt_str(record.cwd.as_deref());
        enc.u8(record.terminal as u8);
        enc.str(&record.id);
    }
    enc.into_vec()
}

fn decode_cache(data: &[u8]) -> Result<(CacheKey, Vec<DrunRecord>), &'static str> {
    if data.len() < MAGIC.len() || &data[..MAGIC.len()] != MAGIC {
        return Err("bad drun cache magic");
    }
    let mut dec = Decoder::new(&data[MAGIC.len()..]);
    let locale = dec.str()?;
    let desktop = dec.str()?;
    let file_count = dec.u32()? as usize;
    if file_count > 200_000 {
        return Err("too many cache files");
    }
    let mut files = Vec::with_capacity(file_count);
    for _ in 0..file_count {
        let path = dec.str()?;
        let secs = dec.i64()?;
        let nanos = dec.u32()?;
        let size = dec.u64()?;
        files.push(FileFingerprint {
            path,
            secs,
            nanos,
            size,
        });
    }
    let key = CacheKey {
        locale,
        desktop,
        files,
    };
    let record_count = dec.u32()? as usize;
    if record_count > 200_000 {
        return Err("too many cache records");
    }
    let mut records = Vec::with_capacity(record_count);
    for _ in 0..record_count {
        let name = dec.str()?;
        let extra = dec.opt_str()?;
        let icon = dec.opt_str()?;
        let arg_count = dec.u32()? as usize;
        if arg_count > 4096 {
            return Err("too many exec arguments");
        }
        let mut exec = Vec::with_capacity(arg_count);
        for _ in 0..arg_count {
            exec.push(dec.str()?);
        }
        let cwd = dec.opt_str()?;
        let terminal = match dec.u8()? {
            0 => false,
            1 => true,
            _ => return Err("invalid boolean in cache"),
        };
        let id = dec.str()?;
        records.push(DrunRecord {
            name,
            extra,
            icon,
            exec,
            cwd,
            terminal,
            id,
        });
    }
    Ok((key, records))
}

fn write_cache(path: &Path, key: &CacheKey, records: &[DrunRecord]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    fs::write(&tmp, encode_cache(key, records))?;
    fs::rename(tmp, path)?;
    Ok(())
}

fn read_cache(path: &Path, key: &CacheKey) -> Option<Vec<DrunRecord>> {
    let data = fs::read(path).ok()?;
    let (cached_key, records) = decode_cache(&data).ok()?;
    if cached_key == *key {
        Some(records)
    } else {
        None
    }
}

fn build_entries(records: Vec<DrunRecord>, frecency: &Frecency) -> Vec<Entry> {
    records
        .into_iter()
        .filter_map(|record| {
            let spec = CommandSpec::new(
                &record.exec,
                record.cwd.as_ref().map(PathBuf::from),
                record.terminal,
            )?;
            Some((record, spec))
        })
        .enumerate()
        .map(|(index, (record, spec))| Entry {
            text: record.name,
            extra: record.extra,
            info: None,
            icon: record.icon,
            selectable: true,
            source_index: index,
            action: Action::Launch(spec),
            bias: frecency.bias(&record.id),
            frecency_key: Some(record.id),
            origin: ModeId::Drun,
            media: None,
        })
        .collect()
}

/// Load entries using explicit sources; useful for tests.
pub fn load(
    app_dirs: &[PathBuf],
    locale_candidates: &[String],
    current_desktops: &[String],
    frecency: &Frecency,
    cache_path: &Path,
) -> LoadedDrun {
    let key = current_key(app_dirs, locale_candidates, current_desktops);
    let mut warnings = Vec::new();
    let records = match read_cache(cache_path, &key) {
        Some(records) => records,
        None => {
            let records = scan(app_dirs, locale_candidates, current_desktops, &mut warnings);
            if let Err(err) = write_cache(cache_path, &key, &records) {
                warnings.push(format!(
                    "cannot write cache {}: {err}",
                    cache_path.display()
                ));
            }
            records
        }
    };
    LoadedDrun {
        entries: build_entries(records, frecency),
        warnings,
    }
}

pub fn load_default(frecency: &Frecency) -> LoadedDrun {
    let dirs = xdg::applications_dirs();
    let locale = desktop::locale_candidates_from_env();
    let desktops = desktop::current_desktops_from_env();
    load(&dirs, &locale, &desktops, frecency, &xdg::drun_cache_path())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn temp_dir(name: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            crate::test_root().join(format!("foto-drun-test-{}-{name}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_desktop(path: &Path, name: &str, extra: &str) {
        write_desktop_exec(path, name, "/bin/true", extra);
    }

    fn write_desktop_exec(path: &Path, name: &str, exec: &str, extra: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let content =
            format!("[Desktop Entry]\nType=Application\nName={name}\nExec={exec}\n{extra}\n");
        fs::write(path, content).unwrap();
    }

    #[test]
    fn filters_and_collects_recursively() {
        let dir = temp_dir("filter");
        let apps = dir.join("applications");
        write_desktop(&apps.join("visible.desktop"), "Visible App", "");
        write_desktop(&apps.join("hidden.desktop"), "Hidden App", "Hidden=true");
        write_desktop(
            &apps.join("nodisplay.desktop"),
            "NoDisplay App",
            "NoDisplay=true",
        );
        write_desktop(
            &apps.join("other.desktop"),
            "Other Desktop",
            "OnlyShowIn=GNOME;",
        );
        write_desktop(
            &apps.join("bad-try.desktop"),
            "Bad Try",
            "TryExec=/does/not/exist",
        );
        fs::write(
            apps.join("not-app.desktop"),
            "[Desktop Entry]\nType=Link\nName=Link\nExec=/bin/true\n",
        )
        .unwrap();
        let sub = apps.join("sub");
        write_desktop(&sub.join("nested.desktop"), "Nested App", "");
        let cache = dir.join("cache.bin");
        let loaded = load(
            std::slice::from_ref(&apps),
            &[],
            &["sway".to_string()],
            &Frecency::empty(),
            &cache,
        );
        let names: Vec<&str> = loaded.entries.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(names, vec!["Nested App", "Visible App"]);
        assert!(cache.is_file());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn shadows_lower_priority_directory() {
        let dir = temp_dir("shadow");
        let high = dir.join("high");
        let low = dir.join("low");
        write_desktop(&high.join("app.desktop"), "High App", "");
        write_desktop(&low.join("app.desktop"), "Low App", "");
        let cache = dir.join("cache.bin");
        let loaded = load(&[high, low], &[], &[], &Frecency::empty(), &cache);
        assert_eq!(loaded.entries.len(), 1);
        assert_eq!(loaded.entries[0].text, "High App");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn locale_and_desktop_changes_invalidate_cache() {
        let dir = temp_dir("locale");
        let apps = dir.join("applications");
        fs::create_dir_all(&apps).unwrap();
        fs::write(
            apps.join("app.desktop"),
            "[Desktop Entry]\nType=Application\nName=Base\nName[de]=Deutsch\nExec=/bin/true\nOnlyShowIn=sway;\n",
        )
        .unwrap();
        let cache = dir.join("cache.bin");
        let first = load(
            std::slice::from_ref(&apps),
            &[],
            &["sway".to_string()],
            &Frecency::empty(),
            &cache,
        );
        assert_eq!(first.entries[0].text, "Base");
        // Change locale only: cache key must change and the localized name
        // must be picked up even though the directory mtime is unchanged.
        let second = load(
            std::slice::from_ref(&apps),
            &["de".to_string()],
            &["sway".to_string()],
            &Frecency::empty(),
            &cache,
        );
        assert_eq!(second.entries[0].text, "Deutsch");
        // Change current desktop: OnlyShowIn now excludes the entry.
        let third = load(
            std::slice::from_ref(&apps),
            &["de".to_string()],
            &["hyprland".to_string()],
            &Frecency::empty(),
            &cache,
        );
        assert!(third.entries.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn editing_desktop_file_in_place_invalidates_cache() {
        let dir = temp_dir("invalidate");
        let apps = dir.join("applications");
        fs::create_dir_all(&apps).unwrap();
        let app = apps.join("app.desktop");
        write_desktop(&app, "Alpha", "");
        let cache = dir.join("cache.bin");
        let load_once = || {
            load(
                std::slice::from_ref(&apps),
                &[],
                &[],
                &Frecency::empty(),
                &cache,
            )
        };
        let key = |locale: &[String], desktops: &[String]| {
            current_key(std::slice::from_ref(&apps), locale, desktops)
        };
        let first = load_once();
        assert_eq!(first.entries[0].text, "Alpha");
        assert!(read_cache(&cache, &key(&[], &[])).is_some());

        // Editing Name in place (without adding/removing a directory entry)
        // changes the file fingerprint and invalidates the cache.
        std::thread::sleep(Duration::from_millis(20));
        write_desktop(&app, "Beta", "");
        assert!(read_cache(&cache, &key(&[], &[])).is_none());
        assert_eq!(load_once().entries[0].text, "Beta");

        // Editing Exec in place invalidates too; the rebuilt index uses the
        // new command even though the displayed name is unchanged.
        std::thread::sleep(Duration::from_millis(20));
        write_desktop_exec(&app, "Beta", "/bin/echo", "");
        assert!(read_cache(&cache, &key(&[], &[])).is_none());
        let second = load_once();
        match &second.entries[0].action {
            Action::Launch(spec) => assert_eq!(spec.program, "/bin/echo"),
            other => panic!("unexpected action: {other:?}"),
        }

        // Adding a file changes the fingerprint and the rebuilt index sees it.
        std::thread::sleep(Duration::from_millis(20));
        write_desktop(&apps.join("new.desktop"), "New App", "");
        assert!(read_cache(&cache, &key(&[], &[])).is_none());
        let third = load_once();
        let names: Vec<&str> = third.entries.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(names, vec!["Beta", "New App"]);

        // Removing a file invalidates as well.
        std::thread::sleep(Duration::from_millis(20));
        fs::remove_file(&app).unwrap();
        assert!(read_cache(&cache, &key(&[], &[])).is_none());
        let fourth = load_once();
        let names: Vec<&str> = fourth.entries.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(names, vec!["New App"]);
        assert!(read_cache(&cache, &key(&[], &[])).is_some());

        // A nested desktop file is fingerprinted as well.
        let nested = apps.join("sub").join("nested.desktop");
        write_desktop(&nested, "Nested One", "");
        let fifth = load_once();
        assert!(fifth.entries.iter().any(|e| e.text == "Nested One"));
        std::thread::sleep(Duration::from_millis(20));
        write_desktop(&nested, "Nested Two", "");
        assert!(read_cache(&cache, &key(&[], &[])).is_none());
        let sixth = load_once();
        assert!(sixth.entries.iter().any(|e| e.text == "Nested Two"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_cache_is_rebuilt() {
        let dir = temp_dir("corrupt");
        let apps = dir.join("applications");
        write_desktop(&apps.join("app.desktop"), "Alpha", "");
        let cache = dir.join("cache.bin");
        fs::write(&cache, b"garbage").unwrap();
        let loaded = load(
            std::slice::from_ref(&apps),
            &[],
            &[],
            &Frecency::empty(),
            &cache,
        );
        assert_eq!(loaded.entries.len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn carries_frecency_bias_and_frecency_key() {
        let dir = temp_dir("frecency");
        let apps = dir.join("applications");
        write_desktop(&apps.join("app.desktop"), "Alpha", "");
        let cache = dir.join("cache.bin");
        let mut frecency = Frecency::empty();
        frecency.set(
            "app.desktop",
            crate::frecency::Record {
                count: 5,
                last_launch: crate::util::now_unix(),
            },
        );
        let loaded = load(std::slice::from_ref(&apps), &[], &[], &frecency, &cache);
        assert!(loaded.entries[0].bias > 0);
        assert_eq!(
            loaded.entries[0].frecency_key.as_deref(),
            Some("app.desktop")
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
