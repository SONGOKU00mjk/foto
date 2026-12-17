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

const MAGIC: &[u8] = b"FOTORUN1";

#[derive(Debug, Clone, PartialEq, Eq)]
struct DirFingerprint {
    path: String,
    secs: i64,
    nanos: u32,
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

fn fingerprint(dirs: &[PathBuf]) -> Vec<DirFingerprint> {
    dirs.iter()
        .map(|dir| {
            let (secs, nanos) = fs::metadata(dir)
                .ok()
                .and_then(|meta| meta.modified().ok())
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|duration| (duration.as_secs() as i64, duration.subsec_nanos()))
                .unwrap_or((0, 0));
            DirFingerprint {
                path: dir.to_string_lossy().into_owned(),
                secs,
                nanos,
            }
        })
        .collect()
}

fn encode_cache(key: &[DirFingerprint], records: &[String]) -> Vec<u8> {
    let mut enc = Encoder::new();
    enc.bytes(MAGIC);
    enc.u32(key.len() as u32);
    for item in key {
        enc.str(&item.path);
        enc.i64(item.secs);
        enc.u32(item.nanos);
    }
    enc.u32(records.len() as u32);
    for record in records {
        enc.str(record);
    }
    enc.into_vec()
}

fn decode_cache(data: &[u8]) -> Result<(Vec<DirFingerprint>, Vec<String>), &'static str> {
    if data.len() < MAGIC.len() || &data[..MAGIC.len()] != MAGIC {
        return Err("bad run cache magic");
    }
    let mut dec = Decoder::new(&data[MAGIC.len()..]);
    let count = dec.u32()? as usize;
    if count > 512 {
        return Err("too many run cache sources");
    }
    let mut key = Vec::with_capacity(count);
    for _ in 0..count {
        key.push(DirFingerprint {
            path: dec.str()?,
            secs: dec.i64()?,
            nanos: dec.u32()?,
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
    Ok((key, entries))
}

fn read_cache(path: &Path, key: &[DirFingerprint]) -> Option<Vec<String>> {
    let data = fs::read(path).ok()?;
    let (cached_key, records) = decode_cache(&data).ok()?;
    if cached_key == key {
        Some(records)
    } else {
        None
    }
}

fn write_cache(path: &Path, key: &[DirFingerprint], records: &[String]) -> io::Result<()> {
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
    fn cache_is_used_until_directories_or_path_change() {
        let root = temp_dir("cache");
        let a = root.join("a");
        touch_exe(&a.join("first"), 0o755);
        let cache = root.join("run-index.bin");
        let loaded = load_from_dirs(std::slice::from_ref(&a), &cache);
        assert_eq!(loaded.entries.len(), 1);
        // Corrupting the cache falls back to a rescan and rewrites it.
        fs::write(&cache, b"garbage").unwrap();
        let loaded = load_from_dirs(std::slice::from_ref(&a), &cache);
        assert_eq!(loaded.entries.len(), 1);
        assert!(read_cache(&cache, &fingerprint(std::slice::from_ref(&a))).is_some());
        // A new executable changes the directory mtime and invalidates the cache.
        std::thread::sleep(Duration::from_millis(20));
        touch_exe(&a.join("second"), 0o755);
        let loaded = load_from_dirs(std::slice::from_ref(&a), &cache);
        let names: Vec<&str> = loaded
            .entries
            .iter()
            .map(|entry| entry.text.as_str())
            .collect();
        assert_eq!(names, vec!["first", "second"]);
        // A different PATH list (even with the same directory contents) misses too.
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
