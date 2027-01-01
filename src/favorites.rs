//! Favorites overlay: additions and tombstones layered over config
//! `[images] favorites`.
//!
//! File layout (all integers little-endian, paths are raw Unix bytes):
//! `MAGIC (8) | u32 added_n | [u32 len, len bytes]* | u32 removed_n | [u32 len, len bytes]*`.
//! The overlay never deletes config entries; removals are tombstones so a
//! config edit cannot silently resurrect a path the user hid.

use crate::binio::{Decoder, Encoder};
use crate::xdg;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

pub const MAGIC: &[u8; 8] = b"FOTOFAV1";
/// Maximum entries per list (added, removed).
pub const MAX_ENTRIES: usize = 1024;
/// Maximum raw byte length of one stored path.
pub const MAX_PATH_BYTES: usize = 4096;
/// Hard cap for the on-disk overlay read (bounds allocation; a valid file is
/// far smaller: 2 lists * 1024 entries * (4 + 4096) bytes).
pub const MAX_OVERLAY_FILE_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FavoritesOverlay {
    pub added: Vec<PathBuf>,
    pub removed: Vec<PathBuf>,
}

impl FavoritesOverlay {
    /// Serialize in the documented layout.
    pub fn encode(&self) -> Vec<u8> {
        let mut enc = Encoder::new();
        enc.bytes(MAGIC);
        enc.u32(self.added.len() as u32);
        for path in &self.added {
            let bytes = path.as_os_str().as_bytes();
            enc.u32(bytes.len() as u32);
            enc.bytes(bytes);
        }
        enc.u32(self.removed.len() as u32);
        for path in &self.removed {
            let bytes = path.as_os_str().as_bytes();
            enc.u32(bytes.len() as u32);
            enc.bytes(bytes);
        }
        enc.into_vec()
    }

    /// Decode a full overlay payload. Strict: trailing bytes and oversized
    /// lists/paths are errors.
    pub fn decode(data: &[u8]) -> Result<Self, String> {
        if data.len() < MAGIC.len() || &data[..MAGIC.len()] != MAGIC {
            return Err("bad favorites magic".to_string());
        }
        let mut dec = Decoder::new(&data[MAGIC.len()..]);
        let added = decode_list(&mut dec)?;
        let removed = decode_list(&mut dec)?;
        if dec.remaining() != 0 {
            return Err("invalid favorites overlay: trailing data".to_string());
        }
        Ok(FavoritesOverlay { added, removed })
    }

    /// Load for normal use: missing file is an empty overlay with no warning;
    /// corrupt/unreadable is an empty overlay plus a warning (startup never
    /// fails on this file). Reads through the bounded regular-file helper so
    /// FIFOs/devices are rejected and allocation is capped before the read.
    pub fn load(path: &Path) -> (Self, Option<String>) {
        match read_overlay_bytes(path) {
            Ok(Some(data)) => match Self::decode(&data) {
                Ok(overlay) => (overlay, None),
                Err(err) => (Self::default(), Some(overlay_error(path, &err))),
            },
            Ok(None) => (Self::default(), None),
            Err(err) => (Self::default(), Some(overlay_error(path, &err))),
        }
    }

    /// Strict variant for the CLI: missing file is empty Ok; corrupt or
    /// unreadable is Err (never overwrite a file we could not parse).
    pub fn load_strict(path: &Path) -> Result<Self, String> {
        match read_overlay_bytes(path) {
            Ok(Some(data)) => Self::decode(&data).map_err(|err| overlay_error(path, &err)),
            Ok(None) => Ok(Self::default()),
            Err(err) => Err(overlay_error(path, &err)),
        }
    }

    /// Atomic private write (mode 0600, temp file + rename).
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        crate::util::write_atomic_private(path, &self.encode())
    }

    /// Add a path: drop any tombstone, append to `added` if absent.
    /// Returns true when the overlay changed. At MAX_ENTRIES the call is a
    /// no-op returning false.
    pub fn add(&mut self, path: &Path) -> bool {
        let mut changed = false;
        if !self.is_added(path) {
            if self.added.len() >= MAX_ENTRIES {
                return false;
            }
            self.added.push(path.to_path_buf());
            changed = true;
        }
        if self.is_removed(path) {
            self.removed.retain(|p| p != path);
            changed = true;
        }
        changed
    }

    /// Remove a path: drop it from `added`, append a tombstone if absent.
    /// Returns true when the overlay changed. At MAX_ENTRIES the call is a
    /// no-op returning false.
    pub fn remove(&mut self, path: &Path) -> bool {
        let mut changed = false;
        if self.is_added(path) {
            self.added.retain(|p| p != path);
            changed = true;
        }
        if !self.is_removed(path) {
            if self.removed.len() >= MAX_ENTRIES {
                return false;
            }
            self.removed.push(path.to_path_buf());
            changed = true;
        }
        changed
    }

    pub fn is_added(&self, path: &Path) -> bool {
        self.added.iter().any(|p| p == path)
    }

    pub fn is_removed(&self, path: &Path) -> bool {
        self.removed.iter().any(|p| p == path)
    }
}

fn overlay_error(path: &Path, err: &str) -> String {
    format!("favorites overlay {}: {err}", path.display())
}

/// Bounded, regular-file-only read of the overlay. `Ok(None)` = missing file
/// (empty overlay, no warning); `Err(reason)` = unreadable/non-regular/too
/// large (reason excludes the path prefix; callers wrap it with overlay_error).
fn read_overlay_bytes(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match crate::util::read_regular_bounded(path, MAX_OVERLAY_FILE_BYTES) {
        Ok(data) => Ok(Some(data)),
        Err(crate::util::ReadFileError::Io(err)) if err.kind() == io::ErrorKind::NotFound => {
            Ok(None)
        }
        Err(err) => Err(err.describe()),
    }
}

fn decode_list(dec: &mut Decoder<'_>) -> Result<Vec<PathBuf>, String> {
    let count = dec
        .u32()
        .map_err(|_| "truncated favorites overlay".to_string())? as usize;
    if count > MAX_ENTRIES {
        return Err("too many favorites entries (max 1024)".to_string());
    }
    let mut out = Vec::with_capacity(count.min(64));
    for _ in 0..count {
        let len = dec
            .u32()
            .map_err(|_| "truncated favorites overlay".to_string())? as usize;
        if len > MAX_PATH_BYTES {
            return Err("favorites path too long".to_string());
        }
        let bytes = dec
            .bytes(len)
            .map_err(|_| "truncated favorites overlay".to_string())?;
        out.push(PathBuf::from(OsString::from_vec(bytes.to_vec())));
    }
    Ok(out)
}

/// Effective favorites: `base` in order minus tombstones, then `added` in
/// order; `PathBuf` equality (component-based, so trailing slashes and
/// duplicate separators compare equal; no symlink/`..` canonicalization),
/// dedupe keeping the first occurrence. `added` wins over a conflicting
/// tombstone (defensive; `add`/`remove` keep the two lists disjoint).
pub fn merge(base: &[PathBuf], overlay: &FavoritesOverlay) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for path in base {
        if overlay.is_removed(path) {
            continue;
        }
        if !out.contains(path) {
            out.push(path.clone());
        }
    }
    for path in &overlay.added {
        if !out.contains(path) {
            out.push(path.clone());
        }
    }
    out
}

/// Expand a leading `~` or `~/` through `$HOME`; make relative paths absolute
/// against the cwd. Paths are NOT canonicalized (symlinks and `..` stay
/// literal, matching how config paths are stored).
pub fn normalize_cli_path(raw: &str) -> Result<PathBuf, String> {
    if raw.is_empty() {
        return Err("empty path".to_string());
    }
    if raw == "~" || raw.starts_with("~/") {
        let home = std::env::var_os("HOME").filter(|v| !v.is_empty());
        let Some(home) = home else {
            return Err(format!("cannot expand '~' in '{raw}': HOME is unset"));
        };
        let home = PathBuf::from(home);
        if raw == "~" {
            return Ok(home);
        }
        return Ok(home.join(&raw[2..]));
    }
    let path = PathBuf::from(raw);
    if path.is_absolute() {
        Ok(path)
    } else {
        let cwd = std::env::current_dir().map_err(|err| format!("cannot resolve cwd: {err}"))?;
        Ok(cwd.join(path))
    }
}

/// The default overlay path (`$XDG_STATE_HOME/foto/favorites`).
pub fn default_path() -> PathBuf {
    xdg::favorites_path()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_root;
    use std::os::unix::fs::PermissionsExt;

    fn tmp_dir(name: &str) -> PathBuf {
        let dir = test_root().join(format!("favorites-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn overlay_roundtrip_empty_added_removed() {
        let empty = FavoritesOverlay::default();
        assert_eq!(FavoritesOverlay::decode(&empty.encode()).unwrap(), empty);
        let overlay = FavoritesOverlay {
            added: vec![
                PathBuf::from("/tmp/a b"),
                PathBuf::from("/tmp/new\nline"),
                PathBuf::from(OsString::from_vec(vec![b'/', 0xff, 0xfe])),
            ],
            removed: vec![PathBuf::from("/tmp/gone")],
        };
        let decoded = FavoritesOverlay::decode(&overlay.encode()).unwrap();
        assert_eq!(decoded, overlay);
        assert_eq!(decoded.added[2].as_os_str().as_bytes(), &[b'/', 0xff, 0xfe]);
    }

    #[test]
    fn overlay_magic_and_truncation() {
        let overlay = FavoritesOverlay {
            added: vec![PathBuf::from("/tmp/a")],
            removed: vec![],
        };
        let data = overlay.encode();
        let mut bad = data.clone();
        bad[0] = b'X';
        assert_eq!(
            FavoritesOverlay::decode(&bad).unwrap_err(),
            "bad favorites magic"
        );
        assert_eq!(
            FavoritesOverlay::decode(b"FOTO").unwrap_err(),
            "bad favorites magic"
        );
        // Truncated at every boundary after the magic.
        for cut in MAGIC.len()..data.len() {
            let err = FavoritesOverlay::decode(&data[..cut]).unwrap_err();
            assert_eq!(err, "truncated favorites overlay", "cut={cut}");
        }
        let mut trailing = data.clone();
        trailing.push(0);
        assert_eq!(
            FavoritesOverlay::decode(&trailing).unwrap_err(),
            "invalid favorites overlay: trailing data"
        );
        // Oversized count and path length are rejected before allocation.
        let mut many = MAGIC.to_vec();
        many.extend_from_slice(&(MAX_ENTRIES as u32 + 1).to_le_bytes());
        assert_eq!(
            FavoritesOverlay::decode(&many).unwrap_err(),
            "too many favorites entries (max 1024)"
        );
        let mut long = MAGIC.to_vec();
        long.extend_from_slice(&1u32.to_le_bytes());
        long.extend_from_slice(&(MAX_PATH_BYTES as u32 + 1).to_le_bytes());
        assert_eq!(
            FavoritesOverlay::decode(&long).unwrap_err(),
            "favorites path too long"
        );
    }

    #[test]
    fn overlay_load_missing_is_empty_no_warning() {
        let dir = tmp_dir("missing");
        let path = dir.join("nested/favorites");
        let (overlay, warn) = FavoritesOverlay::load(&path);
        assert_eq!(overlay, FavoritesOverlay::default());
        assert!(warn.is_none());
        assert_eq!(
            FavoritesOverlay::load_strict(&path).unwrap(),
            FavoritesOverlay::default()
        );
        assert!(!path.exists(), "load must not create the file");
    }

    #[test]
    fn overlay_corrupt_load_warns_unreadable() {
        let dir = tmp_dir("corrupt");
        let path = dir.join("favorites");
        fs::write(&path, b"NOPE").unwrap();
        let (overlay, warn) = FavoritesOverlay::load(&path);
        assert_eq!(overlay, FavoritesOverlay::default());
        let warn = warn.unwrap();
        assert!(warn.contains("favorites overlay"), "{warn}");
        assert!(warn.contains("bad favorites magic"), "{warn}");
        let err = FavoritesOverlay::load_strict(&path).unwrap_err();
        assert!(err.contains("bad favorites magic"), "{err}");
    }

    #[test]
    fn overlay_add_removes_tombstone_and_dedupes() {
        let mut overlay = FavoritesOverlay::default();
        assert!(overlay.add(Path::new("/a")));
        assert!(!overlay.add(Path::new("/a")));
        assert_eq!(overlay.added, vec![PathBuf::from("/a")]);
        assert!(overlay.remove(Path::new("/a")));
        assert_eq!(overlay.added, Vec::<PathBuf>::new());
        assert_eq!(overlay.removed, vec![PathBuf::from("/a")]);
        assert!(!overlay.remove(Path::new("/a")));
        // Re-adding a tombstoned path drops the tombstone.
        assert!(overlay.add(Path::new("/a")));
        assert_eq!(overlay.added, vec![PathBuf::from("/a")]);
        assert!(overlay.removed.is_empty());
        // Removing a path only in config still records a tombstone.
        assert!(overlay.remove(Path::new("/config-only")));
        assert!(overlay.is_removed(Path::new("/config-only")));
        assert!(!overlay.is_added(Path::new("/config-only")));
    }

    #[test]
    fn merge_config_plus_overlay() {
        let base = vec![
            PathBuf::from("/c"),
            PathBuf::from("/a"),
            PathBuf::from("/c"),
        ];
        let overlay = FavoritesOverlay {
            added: vec![
                PathBuf::from("/b"),
                PathBuf::from("/a"),
                PathBuf::from("/z"),
            ],
            removed: vec![PathBuf::from("/c"), PathBuf::from("/b")],
        };
        // Base order minus tombstones, added appended; added wins over tombstone.
        assert_eq!(
            merge(&base, &overlay),
            vec![
                PathBuf::from("/a"),
                PathBuf::from("/b"),
                PathBuf::from("/z"),
            ]
        );
        assert_eq!(
            merge(&[], &FavoritesOverlay::default()),
            Vec::<PathBuf>::new()
        );
        // Equality is `Path` equality (component-wise, so a trailing slash is
        // the same path); a distinct spelling stays distinct.
        let mut trailing = FavoritesOverlay::default();
        trailing.add(Path::new("/c/"));
        assert_eq!(
            merge(&base, &trailing),
            vec![PathBuf::from("/c"), PathBuf::from("/a")]
        );
        let mut other = FavoritesOverlay::default();
        other.add(Path::new("/c/./d"));
        assert_eq!(
            merge(&base, &other),
            vec![
                PathBuf::from("/c"),
                PathBuf::from("/a"),
                PathBuf::from("/c/./d")
            ]
        );
    }

    #[test]
    fn save_atomic_private_permissions() {
        let dir = tmp_dir("save");
        let path = dir.join("state/favorites");
        let overlay = FavoritesOverlay {
            added: vec![PathBuf::from("/tmp/a")],
            removed: vec![PathBuf::from("/tmp/b")],
        };
        overlay.save(&path).unwrap();
        let meta = fs::metadata(&path).unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        let (loaded, warn) = FavoritesOverlay::load(&path);
        assert!(warn.is_none());
        assert_eq!(loaded, overlay);
        // Replace existing file atomically; no temp files remain.
        let updated = FavoritesOverlay {
            added: vec![PathBuf::from("/tmp/c")],
            removed: vec![],
        };
        updated.save(&path).unwrap();
        assert_eq!(FavoritesOverlay::load_strict(&path).unwrap(), updated);
        let names: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, vec![OsString::from("favorites")]);
    }

    #[test]
    fn normalize_cli_path_expands_tilde_and_relative() {
        // Uses the ambient HOME (no env mutation; tests run in parallel).
        let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/".into()));
        assert_eq!(normalize_cli_path("~/Pics").unwrap(), home.join("Pics"));
        assert_eq!(normalize_cli_path("~").unwrap(), home);
        assert_eq!(
            normalize_cli_path("/abs/p").unwrap(),
            PathBuf::from("/abs/p")
        );
        // Relative paths become absolute without canonicalizing.
        let rel = normalize_cli_path("some/../p").unwrap();
        assert!(rel.is_absolute());
        assert!(rel.ends_with("some/../p"));
        assert!(normalize_cli_path("").is_err());
        // "~user" is not expanded (only bare "~" and "~/...").
        let user = normalize_cli_path("~bob/p").unwrap();
        assert!(user.ends_with("~bob/p"));
    }

    #[test]
    fn overlay_entry_caps_reject_growth() {
        let mut overlay = FavoritesOverlay {
            added: (0..MAX_ENTRIES)
                .map(|i| PathBuf::from(format!("/p{i}")))
                .collect(),
            removed: vec![],
        };
        assert!(!overlay.add(Path::new("/overflow")));
        assert_eq!(overlay.added.len(), MAX_ENTRIES);
        // Existing entry can still re-add (drops tombstone) even at the cap.
        let mut overlay = FavoritesOverlay {
            added: vec![PathBuf::from("/a")],
            removed: vec![PathBuf::from("/a")],
        };
        assert!(overlay.add(Path::new("/a")));
        assert!(overlay.removed.is_empty());
    }
}
