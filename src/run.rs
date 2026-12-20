//! `run` mode: scan `$PATH` executables with a small binary index cache.

use crate::binio::{Decoder, Encoder};
use crate::entry::{Action, CommandSpec, Entry, ModeId};
use crate::xdg;
use std::collections::HashSet;
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

const MAGIC: &[u8] = b"FOTORUN2";

#[derive(Debug, Clone, PartialEq, Eq)]
struct DirFingerprint {
    path: String,
    secs: i64,
    nanos: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct EntryFingerprint {
    path: String,
    secs: i64,
    nanos: u32,
    size: u64,
    mode: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct RunFingerprint {
    dirs: Vec<DirFingerprint>,
    entries: Vec<EntryFingerprint>,
}

#[derive(Debug, Clone, Default)]
pub struct LoadedRun {
    pub entries: Vec<Entry>,
    pub warnings: Vec<String>,
}

fn path_dirs() -> Vec<PathBuf> {
    let raw = std::env::var_os("PATH").unwrap_or_default();
    let mut dirs = Vec::new();
    for dir in std::env::split_paths(&raw) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    dirs
}

fn modified_time(meta: Option<&fs::Metadata>) -> (i64, u32) {
    meta.and_then(|meta| meta.modified().ok())
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| (duration.as_secs() as i64, duration.subsec_nanos()))
        .unwrap_or((0, 0))
}

fn fingerprint(dirs: &[PathBuf]) -> RunFingerprint {
    // Directory mtimes alone miss in-place edits and chmod; fingerprint every
    // PATH entry (plus the directories themselves and their order).
    let mut fingerprint = RunFingerprint::default();
    for dir in dirs {
        let dir_meta = fs::metadata(dir).ok();
        let (secs, nanos) = modified_time(dir_meta.as_ref());
        fingerprint.dirs.push(DirFingerprint {
            path: dir.to_string_lossy().into_owned(),
            secs,
            nanos,
        });
        let Ok(read) = fs::read_dir(dir) else {
            continue;
        };
        let mut entries: Vec<_> = read.filter_map(Result::ok).collect();
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.is_empty() || name.starts_with('.') {
                continue;
            }
            let path = entry.path();
            let meta = fs::metadata(&path).ok();
            let (secs, nanos) = modified_time(meta.as_ref());
            fingerprint.entries.push(EntryFingerprint {
                path: path.to_string_lossy().into_owned(),
                secs,
                nanos,
                size: meta.as_ref().map(|meta| meta.len()).unwrap_or(0),
                mode: meta
                    .as_ref()
                    .map(|meta| meta.permissions().mode())
                    .unwrap_or(0),
            });
        }
    }
    fingerprint
}

fn encode_cache(key: &RunFingerprint, records: &[String]) -> Vec<u8> {
    let mut enc = Encoder::new();
    enc.bytes(MAGIC);
    enc.u32(key.dirs.len() as u32);
    for dir in &key.dirs {
        enc.str(&dir.path);
        enc.i64(dir.secs);
        enc.u32(dir.nanos);
    }
    enc.u32(key.entries.len() as u32);
    for entry in &key.entries {
        enc.str(&entry.path);
        enc.i64(entry.secs);
        enc.u32(entry.nanos);
        enc.u64(entry.size);
        enc.u32(entry.mode);
    }
    enc.u32(records.len() as u32);
    for record in records {
        enc.str(record);
    }
    enc.into_vec()
}

fn decode_cache(data: &[u8]) -> Result<(RunFingerprint, Vec<String>), &'static str> {
    if data.len() < MAGIC.len() || &data[..MAGIC.len()] != MAGIC {
        return Err("bad run cache magic");
    }
    let mut dec = Decoder::new(&data[MAGIC.len()..]);
    let dir_count = dec.u32()? as usize;
    if dir_count > 1024 {
        return Err("too many run cache dirs");
    }
    let mut dirs = Vec::with_capacity(dir_count);
    for _ in 0..dir_count {
        dirs.push(DirFingerprint {
            path: dec.str()?,
            secs: dec.i64()?,
            nanos: dec.u32()?,
        });
    }
    let entry_count = dec.u32()? as usize;
    if entry_count > 2_000_000 {
        return Err("too many run cache entries");
    }
    let mut entries_fp = Vec::with_capacity(entry_count);
    for _ in 0..entry_count {
        entries_fp.push(EntryFingerprint {
            path: dec.str()?,
            secs: dec.i64()?,
            nanos: dec.u32()?,
            size: dec.u64()?,
            mode: dec.u32()?,
        });
    }
    let records = dec.u32()? as usize;
    if records > 2_000_000 {
        return Err("too many run cache records");
    }
    let mut entries = Vec::with_capacity(records);
    for _ in 0..records {
        entries.push(dec.str()?);
    }
    Ok((
        RunFingerprint {
            dirs,
            entries: entries_fp,
        },
        entries,
    ))
}

fn read_cache(path: &Path, key: &RunFingerprint) -> Option<Vec<String>> {
    let data = fs::read(path).ok()?;
    let (cached_key, records) = decode_cache(&data).ok()?;
    if cached_key == *key {
        Some(records)
    } else {
        None
    }
}

fn write_cache(path: &Path, key: &RunFingerprint, records: &[String]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, encode_cache(key, records))?;
    fs::rename(&tmp, path)
}

fn scan(dirs: &[PathBuf]) -> (Vec<String>, Vec<String>) {
    let mut seen = HashSet::new();
    let mut records = Vec::new();
    let mut warnings = Vec::new();
    for dir in dirs {
        let read = match fs::read_dir(dir) {
            Ok(read) => read,
            Err(err) => {
                if err.kind() != io::ErrorKind::NotFound {
                    warnings.push(format!("cannot read {}: {err}", dir.display()));
                }
                continue;
            }
        };
        for entry in read.filter_map(Result::ok) {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || name.is_empty() {
                continue;
            }
            let path = entry.path();
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            if !meta.is_file() || meta.permissions().mode() & 0o111 == 0 {
                continue;
            }
            if seen.insert(name.clone()) {
                records.push(format!("{name}\t{}", path.to_string_lossy()));
            }
        }
    }
    records.sort_by(|a, b| {
        let name_a = a.split('\t').next().unwrap_or(a);
        let name_b = b.split('\t').next().unwrap_or(b);
        name_a
            .to_lowercase()
            .cmp(&name_b.to_lowercase())
            .then_with(|| name_a.cmp(name_b))
    });
    (records, warnings)
}

fn build_entries(records: &[String]) -> Vec<Entry> {
    records
        .iter()
        .enumerate()
        .filter_map(|(index, record)| {
            let (name, path) = record.split_once('\t')?;
            let spec = CommandSpec::new(&[path.to_string()], None, false)?;
            Some(Entry {
                text: name.to_string(),
                extra: Some(path.to_string()),
                info: None,
                icon: Some("application-x-executable".to_string()),
                selectable: true,
                source_index: index,
                action: Action::Launch(spec),
                bias: 0,
                frecency_key: None,
                origin: ModeId::Run,
                media: None,
            })
        })
        .collect()
}

/// Load executables from `dirs`, using `cache_path` when its fingerprint matches.
pub fn load_from_dirs(dirs: &[PathBuf], cache_path: &Path) -> LoadedRun {
    let key = fingerprint(dirs);
    let mut warnings = Vec::new();
    let records = match read_cache(cache_path, &key) {
        Some(records) => records,
        None => {
            let (records, scan_warnings) = scan(dirs);
            warnings.extend(scan_warnings);
            if let Err(err) = write_cache(cache_path, &key, &records) {
                warnings.push(format!(
                    "cannot write cache {}: {err}",
                    cache_path.display()
                ));
            }
            records
        }
    };
    LoadedRun {
        entries: build_entries(&records),
        warnings,
    }
}

/// Scan the current `$PATH` and use the default cache location.
pub fn load_default() -> LoadedRun {
    let dirs = path_dirs();
    let cache = xdg::cache_home().join("foto").join("run-index.bin");
    load_from_dirs(&dirs, &cache)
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
            crate::test_root().join(format!("foto-run-test-{}-{name}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn touch_exe(path: &Path, mode: u32) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, b"#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn scans_path_deduplicates_and_skips_non_executables() {
        let root = temp_dir("scan");
        let a = root.join("a");
        let b = root.join("b");
        touch_exe(&a.join("tool"), 0o755);
        touch_exe(&a.join("only-a"), 0o755);
        touch_exe(&b.join("tool"), 0o755);
        touch_exe(&b.join("only-b"), 0o755);
        touch_exe(&b.join("not-exec"), 0o644);
        fs::create_dir_all(b.join("dir-entry")).unwrap();
        touch_exe(&a.join(".hidden"), 0o755);
        let cache = root.join("run-index.bin");
        let loaded = load_from_dirs(&[a.clone(), b.clone()], &cache);
        let names: Vec<&str> = loaded
            .entries
            .iter()
            .map(|entry| entry.text.as_str())
            .collect();
        assert_eq!(names, vec!["only-a", "only-b", "tool"]);
        // The first PATH occurrence wins for duplicate names.
        let tool = loaded
            .entries
            .iter()
            .find(|entry| entry.text == "tool")
            .unwrap();
        assert_eq!(
            tool.extra.as_deref(),
            Some(a.join("tool").to_string_lossy().as_ref())
        );
        assert_eq!(tool.origin, ModeId::Run);
        assert!(cache.is_file());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn cache_is_used_until_entries_or_path_change() {
        let root = temp_dir("cache");
        let a = root.join("a");
        touch_exe(&a.join("first"), 0o755);
        touch_exe(&a.join("maybe"), 0o644);
        touch_exe(&a.join(".hidden"), 0o755);
        let cache = root.join("run-index.bin");
        let key = || fingerprint(std::slice::from_ref(&a));
        let loaded = load_from_dirs(std::slice::from_ref(&a), &cache);
        let names: Vec<&str> = loaded
            .entries
            .iter()
            .map(|entry| entry.text.as_str())
            .collect();
        assert_eq!(names, vec!["first"]);
        assert!(read_cache(&cache, &key()).is_some());

        // Corrupting the cache falls back to a rescan and rewrites it.
        fs::write(&cache, b"garbage").unwrap();
        let loaded = load_from_dirs(std::slice::from_ref(&a), &cache);
        assert_eq!(loaded.entries.len(), 1);
        assert!(read_cache(&cache, &key()).is_some());

        // chmod +x on an existing entry changes its mode fingerprint and invalidates.
        let before_chmod = key();
        fs::set_permissions(a.join("maybe"), fs::Permissions::from_mode(0o755)).unwrap();
        let after_chmod = key();
        assert_ne!(after_chmod, before_chmod);
        assert!(read_cache(&cache, &after_chmod).is_none());
        let loaded = load_from_dirs(std::slice::from_ref(&a), &cache);
        let names: Vec<&str> = loaded
            .entries
            .iter()
            .map(|entry| entry.text.as_str())
            .collect();
        assert_eq!(names, vec!["first", "maybe"]);
        assert!(read_cache(&cache, &after_chmod).is_some());

        // Editing an executable in place (directory mtime unchanged) invalidates.
        let before_edit = key();
        std::thread::sleep(Duration::from_millis(20));
        fs::write(a.join("first"), b"#!/bin/sh\nexit 1\n").unwrap();
        let after_edit = key();
        assert_ne!(after_edit, before_edit);
        assert!(read_cache(&cache, &after_edit).is_none());
        let loaded = load_from_dirs(std::slice::from_ref(&a), &cache);
        assert_eq!(loaded.entries.len(), 2);
        assert!(read_cache(&cache, &after_edit).is_some());

        // chmod -x removes the entry and invalidates too.
        fs::set_permissions(a.join("maybe"), fs::Permissions::from_mode(0o644)).unwrap();
        let after_remove_exec = key();
        assert_ne!(after_remove_exec, after_edit);
        assert!(read_cache(&cache, &after_remove_exec).is_none());
        let loaded = load_from_dirs(std::slice::from_ref(&a), &cache);
        let names: Vec<&str> = loaded
            .entries
            .iter()
            .map(|entry| entry.text.as_str())
            .collect();
        assert_eq!(names, vec!["first"]);

        // A new executable changes the entry list and invalidates the cache.
        let before_add = key();
        touch_exe(&a.join("second"), 0o755);
        let after_add = key();
        assert_ne!(after_add, before_add);
        assert!(read_cache(&cache, &after_add).is_none());
        let loaded = load_from_dirs(std::slice::from_ref(&a), &cache);
        let names: Vec<&str> = loaded
            .entries
            .iter()
            .map(|entry| entry.text.as_str())
            .collect();
        assert_eq!(names, vec!["first", "second"]);

        // PATH order is part of the cache key and decides which duplicate wins.
        let c = root.join("c");
        let d = root.join("d");
        touch_exe(&c.join("tool"), 0o755);
        touch_exe(&d.join("tool"), 0o755);
        let cd = fingerprint(&[c.clone(), d.clone()]);
        let dc = fingerprint(&[d.clone(), c.clone()]);
        assert_ne!(cd, dc);
        let loaded = load_from_dirs(&[c.clone(), d.clone()], &cache);
        let tool = loaded
            .entries
            .iter()
            .find(|entry| entry.text == "tool")
            .unwrap();
        assert_eq!(
            tool.extra.as_deref(),
            Some(c.join("tool").to_string_lossy().as_ref())
        );
        assert!(read_cache(&cache, &cd).is_some());
        assert!(read_cache(&cache, &dc).is_none());
        let loaded = load_from_dirs(&[d.clone(), c.clone()], &cache);
        let tool = loaded
            .entries
            .iter()
            .find(|entry| entry.text == "tool")
            .unwrap();
        assert_eq!(
            tool.extra.as_deref(),
            Some(d.join("tool").to_string_lossy().as_ref())
        );
        assert!(read_cache(&cache, &dc).is_some());

        // A different PATH list (even with the same contents) misses too.
        let b = root.join("b");
        touch_exe(&b.join("third"), 0o755);
        let loaded = load_from_dirs(&[a.clone(), b], &cache);
        let names: Vec<&str> = loaded
            .entries
            .iter()
            .map(|entry| entry.text.as_str())
            .collect();
        assert_eq!(names, vec!["first", "second", "third"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn entries_launch_absolute_paths() {
        let root = temp_dir("launch");
        let a = root.join("a");
        touch_exe(&a.join("tool"), 0o755);
        let cache = root.join("run-index.bin");
        let loaded = load_from_dirs(std::slice::from_ref(&a), &cache);
        match &loaded.entries[0].action {
            Action::Launch(spec) => {
                assert_eq!(spec.program, a.join("tool").to_string_lossy());
                assert!(spec.args.is_empty());
                assert!(!spec.terminal);
            }
            other => panic!("unexpected action: {other:?}"),
        }
        let _ = fs::remove_dir_all(&root);
    }
}
