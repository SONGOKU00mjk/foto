//! Image/file browser sources: directory scanning, favorites, stdin lists and
//! directory listings.

use crate::entry::{Action, CommandSpec, Entry, MediaInfo, ModeId};
use crate::media::decode;
use crate::util::MAX_FILE_BYTES;
use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// Default maximum recursion depth for image scans.
pub const DEFAULT_MAX_DEPTH: usize = 8;

/// A deterministic pseudo-random rank for a path (stable within a session).
pub fn stable_random_rank(path: &Path, seed: u64) -> u32 {
    let mut hash: u64 = 0xcbf29ce484222325 ^ seed;
    for byte in path.to_string_lossy().as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    (hash >> 32) as u32
}

pub fn media_info_for(path: &Path, is_dir: bool, seed: u64) -> Option<MediaInfo> {
    let meta = fs::metadata(path).ok()?;
    let modified_secs = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_secs());
    Some(MediaInfo {
        path: path.to_path_buf(),
        is_dir,
        file_size: if is_dir { 0 } else { meta.len() },
        modified_secs,
        format: if is_dir {
            None
        } else {
            decode::format_name_from_path(path).map(str::to_string)
        },
        width: None,
        height: None,
        random_rank: stable_random_rank(path, seed),
    })
}

fn open_action(path: &Path) -> Action {
    let tokens = vec!["xdg-open".to_string(), path.to_string_lossy().into_owned()];
    match CommandSpec::new(&tokens, None, false) {
        Some(spec) => Action::Launch(spec),
        None => Action::None,
    }
}

/// Build an entry for an image file.
pub fn image_entry(path: &Path, mode: ModeId, source_index: usize, seed: u64) -> Option<Entry> {
    let format = decode::format_name_from_path(path)?;
    let info = media_info_for(path, false, seed)?;
    let text = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned());
    let extra = path
        .parent()
        .map(|parent| parent.to_string_lossy().into_owned());
    Some(Entry {
        text,
        extra,
        info: None,
        icon: None,
        selectable: true,
        source_index,
        action: if mode == ModeId::Images {
            Action::Wallpaper(path.to_path_buf())
        } else {
            open_action(path)
        },
        bias: 0,
        frecency_key: None,
        origin: mode,
        media: Some(MediaInfo {
            format: Some(format.to_string()),
            ..info
        }),
    })
}

/// Build an entry for a directory (filebrowser navigation).
pub fn directory_entry(path: &Path, mode: ModeId, source_index: usize, seed: u64) -> Option<Entry> {
    let info = media_info_for(path, true, seed)?;
    let mut text = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned());
    text.push('/');
    let extra = path
        .parent()
        .map(|parent| parent.to_string_lossy().into_owned());
    Some(Entry {
        text,
        extra,
        info: None,
        icon: Some(super::icons::folder_icon().to_string()),
        selectable: true,
        source_index,
        action: Action::OpenDirectory(path.to_path_buf()),
        bias: 0,
        frecency_key: None,
        origin: mode,
        media: Some(info),
    })
}

fn is_hidden(name: &std::ffi::OsStr) -> bool {
    name.to_string_lossy().starts_with('.')
}

/// Validate a candidate image path for scanning. Symlinks are allowed, but the
/// canonical target must be a readable regular file within the source size
/// cap; FIFOs, sockets, devices, dangling links, and unreadable files are
/// skipped so scans never block on or advertise unusable entries.
fn validated_image_file(path: &Path) -> Option<PathBuf> {
    let canonical = fs::canonicalize(path).ok()?;
    let meta = fs::metadata(&canonical).ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
        return None;
    }
    if meta.permissions().mode() & 0o444 == 0 {
        return None;
    }
    Some(canonical)
}

fn walk_images(
    dir: &Path,
    depth: usize,
    max_depth: usize,
    recursive: bool,
    out: &mut Vec<PathBuf>,
    seen_files: &mut HashSet<PathBuf>,
    seen_dirs: &mut HashSet<PathBuf>,
) {
    let Ok(read) = fs::read_dir(dir) else {
        return;
    };
    for entry in read.filter_map(Result::ok) {
        let name = entry.file_name();
        if is_hidden(&name) {
            continue;
        }
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        // Follow symlinks only when they resolve to a file/directory we can
        // read. Directories are deduplicated by canonical path so symlink
        // loops and duplicate directory roots are skipped.
        let is_dir = file_type.is_dir() || (file_type.is_symlink() && path.is_dir());
        if is_dir {
            if recursive && depth < max_depth {
                let canonical = fs::canonicalize(&path).unwrap_or(path);
                if seen_dirs.insert(canonical.clone()) {
                    walk_images(
                        &canonical,
                        depth + 1,
                        max_depth,
                        recursive,
                        out,
                        seen_files,
                        seen_dirs,
                    );
                }
            }
        } else if decode::is_supported_extension(&path) {
            // The walk starts from a canonical directory, so regular children
            // are already deduplicated absolute paths. Symlinks still need
            // their target validated; either way the target must be a readable
            // regular file.
            let resolved = if file_type.is_symlink() {
                let Some(resolved) = validated_image_file(&path) else {
                    continue;
                };
                resolved
            } else if !file_type.is_file() {
                continue;
            } else {
                let Ok(meta) = fs::metadata(&path) else {
                    continue;
                };
                if meta.len() > MAX_FILE_BYTES || meta.permissions().mode() & 0o444 == 0 {
                    continue;
                }
                path
            };
            if seen_files.insert(resolved.clone()) {
                out.push(resolved);
            }
        }
    }
}

/// Load image entries from files and/or directories.
///
/// Directories are scanned with the supplied recursion settings; hidden
/// entries are skipped. Paths that do not exist or are not supported images
/// are ignored (the caller can keep browsing).
pub fn load_images(paths: &[PathBuf], recursive: bool, max_depth: usize, seed: u64) -> Vec<Entry> {
    let timing = std::env::var_os("FOTO_DEBUG_TIMING").is_some();
    let t0 = std::time::Instant::now();
    let mut files = Vec::new();
    let mut seen = HashSet::new();
    let mut seen_dirs = HashSet::new();
    for path in paths {
        let Ok(meta) = fs::metadata(path) else {
            continue;
        };
        if meta.is_dir() {
            // Canonicalize the root once instead of every child.
            let root = fs::canonicalize(path).unwrap_or_else(|_| path.clone());
            if seen_dirs.insert(root.clone()) {
                walk_images(
                    &root,
                    0,
                    max_depth,
                    recursive,
                    &mut files,
                    &mut seen,
                    &mut seen_dirs,
                );
            }
        } else if meta.is_file() && decode::is_supported_extension(path) {
            if let Some(canonical) = validated_image_file(path) {
                if seen.insert(canonical.clone()) {
                    files.push(canonical);
                }
            }
        }
    }
    if timing {
        eprintln!("  sources: walk {:?} files={}", t0.elapsed(), files.len());
    }
    let t1 = std::time::Instant::now();
    // Build entries in parallel: metadata lookups and allocations are the
    // expensive part of opening a large wallpaper folder. The result is
    // then sorted by display name for deterministic API output; the App
    // applies the user's selected sort order afterwards.
    let entries: Vec<Entry> = if files.len() < 64 {
        files
            .into_iter()
            .enumerate()
            .filter_map(|(index, path)| image_entry(&path, ModeId::Images, index, seed))
            .collect()
    } else {
        let threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(2)
            .clamp(2, 8);
        let chunk_size = files.len().div_ceil(threads);
        std::thread::scope(|scope| {
            let mut handles = Vec::new();
            for (chunk_index, chunk) in files.chunks(chunk_size).enumerate() {
                let base = chunk_index * chunk_size;
                handles.push(scope.spawn(move || {
                    chunk
                        .iter()
                        .enumerate()
                        .filter_map(|(offset, path)| {
                            image_entry(path, ModeId::Images, base + offset, seed)
                        })
                        .collect::<Vec<_>>()
                }));
            }
            handles
                .into_iter()
                .flat_map(|handle| handle.join().unwrap_or_default())
                .collect()
        })
    };
    let mut entries = entries;
    entries.sort_by(|a, b| a.text.cmp(&b.text).then_with(|| a.extra.cmp(&b.extra)));
    if timing {
        eprintln!("  sources: entries {:?}", t1.elapsed());
    }
    entries
}

/// List a directory for the filebrowser mode (directories and files).
pub fn list_directory(path: &Path, seed: u64, include_hidden: bool) -> Result<Vec<Entry>, String> {
    let read = fs::read_dir(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let mut children: Vec<PathBuf> = read
        .filter_map(Result::ok)
        .filter(|entry| include_hidden || !is_hidden(&entry.file_name()))
        .map(|entry| entry.path())
        .collect();
    children.sort();
    let mut directories = Vec::new();
    let mut image_files = Vec::new();
    let mut other_files = Vec::new();
    for child in children {
        let Ok(file_type) = fs::metadata(&child) else {
            continue;
        };
        if file_type.is_dir() {
            directories.push(child);
        } else if file_type.is_file() && decode::is_supported_extension(&child) {
            image_files.push(child);
        } else if file_type.is_file() {
            other_files.push(child);
        }
    }
    let mut entries = Vec::new();
    let mut index = 0usize;
    for dir in directories {
        if let Some(entry) = directory_entry(&dir, ModeId::Filebrowser, index, seed) {
            entries.push(entry);
            index += 1;
        }
    }
    for file in image_files {
        if let Some(entry) = image_entry(&file, ModeId::Filebrowser, index, seed) {
            entries.push(entry);
            index += 1;
        }
    }
    for file in other_files {
        let Some(info) = media_info_for(&file, false, seed) else {
            continue;
        };
        let text = file
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| file.to_string_lossy().into_owned());
        entries.push(Entry {
            text,
            extra: Some(path.to_string_lossy().into_owned()),
            info: None,
            icon: Some(super::icons::mime_icon_for(&file).to_string()),
            selectable: true,
            source_index: index,
            action: open_action(&file),
            bias: 0,
            frecency_key: None,
            origin: ModeId::Filebrowser,
            media: Some(info),
        });
        index += 1;
    }
    Ok(entries)
}

/// Build image entries from a stream of newline-delimited paths (stdin).
pub fn load_images_from_lines<I>(lines: I, seed: u64) -> Vec<Entry>
where
    I: IntoIterator<Item = String>,
{
    let paths: Vec<PathBuf> = lines
        .into_iter()
        .map(|line| line.trim().to_string())
        .filter(|line| !line.is_empty())
        .map(PathBuf::from)
        .collect();
    load_images(&paths, false, 0, seed)
}

/// Expand a leading `~/` in a configured path.
pub fn expand_tilde(input: &str) -> PathBuf {
    if input == "~" {
        return crate::xdg::home();
    }
    if let Some(rest) = input.strip_prefix("~/") {
        return crate::xdg::home().join(rest);
    }
    PathBuf::from(input)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn temp_dir(name: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            crate::test_root().join(format!("foto-src-test-{}-{name}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn touch(path: &Path, data: &[u8]) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, data).unwrap();
    }

    #[test]
    fn scans_directories_recursively_and_skips_hidden_and_others() {
        let dir = temp_dir("scan");
        touch(&dir.join("a.png"), b"x");
        touch(&dir.join("b.txt"), b"x");
        touch(&dir.join(".hidden.png"), b"x");
        touch(&dir.join("sub/c.jpg"), b"x");
        touch(&dir.join(".git/d.png"), b"x");
        touch(&dir.join("sub/deeper/e.svg"), b"x");
        let entries = load_images(std::slice::from_ref(&dir), true, 8, 1);
        let names: Vec<&str> = entries.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(names, vec!["a.png", "c.jpg", "e.svg"]);
        assert_eq!(entries[0].origin, ModeId::Images);
        assert!(entries[0].media.as_ref().unwrap().format.as_deref() == Some("PNG"));

        // Depth 1 does not descend past direct subdirectories.
        let entries = load_images(std::slice::from_ref(&dir), true, 1, 1);
        let names: Vec<&str> = entries.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(names, vec!["a.png", "c.jpg"]);

        // Non-recursive scans only direct children.
        let entries = load_images(std::slice::from_ref(&dir), false, 8, 1);
        assert_eq!(entries.len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn skips_fifo_and_dangling_symlink_image_sources() {
        use std::os::unix::fs::symlink;
        let dir = temp_dir("nonregular");
        touch(&dir.join("ok.png"), b"x");
        let fifo = dir.join("pipe.png");
        let fifo_c = std::ffi::CString::new(fifo.to_string_lossy().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo_c.as_ptr(), 0o644) }, 0);
        symlink(dir.join("missing-target.png"), dir.join("dangling.png")).unwrap();
        let entries = load_images(std::slice::from_ref(&dir), false, 0, 1);
        // An empty image file has no dimensions, so metadata-only entries are
        // dropped later; scanning must still not hang on the FIFO or follow a
        // dangling link.
        assert!(entries.iter().all(|e| e.text == "ok.png"), "{entries:?}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn deduplicates_paths_and_ignores_missing_inputs() {
        let dir = temp_dir("dedupe");
        let pic = dir.join("one.png");
        touch(&pic, b"x");
        let entries = load_images(
            &[
                pic.clone(),
                pic.clone(),
                dir.join("missing.png"),
                dir.clone(),
            ],
            true,
            8,
            7,
        );
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].text, "one.png");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lists_directories_then_images_then_other_files() {
        let dir = temp_dir("list");
        touch(&dir.join("z.txt"), b"x");
        touch(&dir.join("pic.png"), b"x");
        touch(&dir.join("a.txt"), b"x");
        fs::create_dir_all(dir.join("sub")).unwrap();
        touch(&dir.join(".hidden"), b"x");
        let entries = list_directory(&dir, 3, false).unwrap();
        let names: Vec<&str> = entries.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(names, vec!["sub/", "pic.png", "a.txt", "z.txt"]);
        assert_eq!(entries[0].action, Action::OpenDirectory(dir.join("sub")));
        assert!(entries[0].icon.is_some());
        assert!(entries[1].media.as_ref().unwrap().format.is_some());
        assert!(entries[2].media.as_ref().unwrap().format.is_none());
        assert!(entries[2].icon.is_some());
        // Hidden entries are loaded when requested; the App filters them.
        let all = list_directory(&dir, 3, true).unwrap();
        assert!(all.iter().any(|e| e.text == ".hidden"));
        assert_eq!(all.len(), 5);
        assert!(list_directory(&dir.join("missing"), 3, false).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn symlink_directory_loops_are_skipped() {
        let dir = temp_dir("symlink-loop");
        touch(&dir.join("a.png"), b"x");
        touch(&dir.join("sub/b.png"), b"x");
        std::os::unix::fs::symlink(&dir, dir.join("sub/loop")).unwrap();
        // The symlink points back at the root; canonical seen-directories must
        // stop the recursion even though depth 16 allows more levels.
        let entries = load_images(std::slice::from_ref(&dir), true, 16, 1);
        let names: Vec<&str> = entries.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(names, vec!["a.png", "b.png"]);

        // A symlinked root resolves to the same canonical directory as the
        // real root and is walked only once.
        let link = dir.join("link");
        std::os::unix::fs::symlink(dir.join("sub"), &link).unwrap();
        let entries = load_images(&[dir.clone(), link], true, 16, 1);
        assert_eq!(entries.len(), 2);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn image_entries_use_wallpaper_action_in_images_mode() {
        let dir = temp_dir("actions");
        let pic = dir.join("one.png");
        touch(&pic, b"x");
        let entries = load_images(std::slice::from_ref(&dir), true, 8, 1);
        assert_eq!(entries.len(), 1);
        assert!(matches!(entries[0].action, Action::Wallpaper(_)));
        let fb = list_directory(&dir, 1, false).unwrap();
        let image = fb.iter().find(|entry| entry.text == "one.png").unwrap();
        assert!(matches!(image.action, Action::Launch(_)));
        // Explicit file arguments work the same way as scanned files.
        let direct = load_images(std::slice::from_ref(&pic), true, 8, 1);
        assert!(matches!(direct[0].action, Action::Wallpaper(_)));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn loads_paths_from_lines() {
        let dir = temp_dir("lines");
        let pic = dir.join("one.png");
        touch(&pic, b"x");
        let lines = vec![
            pic.to_string_lossy().into_owned(),
            "".to_string(),
            dir.join("missing.jpg").to_string_lossy().into_owned(),
        ];
        let entries = load_images_from_lines(lines, 5);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].text, "one.png");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn expands_tilde() {
        assert_eq!(
            expand_tilde("~/Pictures"),
            crate::xdg::home().join("Pictures")
        );
        assert_eq!(expand_tilde("~"), crate::xdg::home());
        assert_eq!(expand_tilde("/tmp/x"), PathBuf::from("/tmp/x"));
    }

    #[test]
    fn random_rank_is_stable_and_varies() {
        let a = stable_random_rank(Path::new("/a.png"), 42);
        assert_eq!(a, stable_random_rank(Path::new("/a.png"), 42));
        assert_ne!(
            stable_random_rank(Path::new("/a.png"), 41),
            stable_random_rank(Path::new("/a.png"), 42)
        );
    }
}
