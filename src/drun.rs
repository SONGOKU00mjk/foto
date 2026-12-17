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

const MAGIC: &[u8] = b"FOTODRUN1";
const MAX_DEPTH: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
struct SourceFingerprint {
    path: String,
    secs: i64,
    nanos: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct CacheKey {
    locale: String,
    desktop: String,
    sources: Vec<SourceFingerprint>,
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

fn current_key(
    app_dirs: &[PathBuf],
    locale_candidates: &[String],
    current_desktops: &[String],
) -> CacheKey {
    let mut sources = Vec::new();
    for dir in app_dirs {
        let Ok(meta) = fs::metadata(dir) else {
            continue;
        };
        if !meta.is_dir() {
            continue;
        }
        let modified = meta.modified().unwrap_or(UNIX_EPOCH);
        let dur = modified.duration_since(UNIX_EPOCH).unwrap_or_default();
        sources.push(SourceFingerprint {
            path: dir.to_string_lossy().into_owned(),
            secs: dur.as_secs() as i64,
            nanos: dur.subsec_nanos(),
        });
    }
    CacheKey {
        locale: locale_candidates.join("\x1f"),
        desktop: current_desktops.join(":"),
        sources,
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
    enc.u32(key.sources.len() as u32);
    for source in &key.sources {
        enc.str(&source.path);
        enc.i64(source.secs);
        enc.u32(source.nanos);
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
    let mut dec = Decoder::new(data);
    let mut magic = [0u8; 9];
    for slot in &mut magic {
        *slot = dec.u8()?;
    }
    if magic != MAGIC {
        return Err("bad drun cache magic");
    }
    let locale = dec.str()?;
    let desktop = dec.str()?;
    let source_count = dec.u32()? as usize;
    if source_count > 1024 {
        return Err("too many cache sources");
    }
    let mut sources = Vec::with_capacity(source_count);
    for _ in 0..source_count {
        let path = dec.str()?;
        let secs = dec.i64()?;
        let nanos = dec.u32()?;
        sources.push(SourceFingerprint { path, secs, nanos });
    }
    let key = CacheKey {
        locale,
        desktop,
        sources,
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
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let content =
            format!("[Desktop Entry]\nType=Application\nName={name}\nExec=/bin/true\n{extra}\n");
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
    fn directory_mtime_change_rebuilds_cache() {
        let dir = temp_dir("invalidate");
        let apps = dir.join("applications");
        fs::create_dir_all(&apps).unwrap();
        let app = apps.join("app.desktop");
        write_desktop(&app, "Alpha", "");
        let cache = dir.join("cache.bin");
        let first = load(
            std::slice::from_ref(&apps),
            &[],
            &[],
            &Frecency::empty(),
            &cache,
        );
        assert_eq!(first.entries[0].text, "Alpha");

        // Changing file content does not change the directory mtime, so the
        // cached index is reused.
        write_desktop(&app, "Beta", "");
        let second = load(
            std::slice::from_ref(&apps),
            &[],
            &[],
            &Frecency::empty(),
            &cache,
        );
        assert_eq!(second.entries[0].text, "Alpha");

        // Adding a directory entry changes the directory mtime and forces a
        // rebuild which now sees the edited file.
        std::thread::sleep(Duration::from_millis(10));
        write_desktop(&apps.join("new.desktop"), "New App", "");
        let third = load(
            std::slice::from_ref(&apps),
            &[],
            &[],
            &Frecency::empty(),
            &cache,
        );
        let names: Vec<&str> = third.entries.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(names, vec!["Beta", "New App"]);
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
