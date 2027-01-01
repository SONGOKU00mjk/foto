//! Persistent mmap-backed thumbnail cache.
//!
//! Thumbnails are stored as raw premultiplied RGBA blocks keyed by canonical
//! path + mtime + file size + target bucket size, so cached thumbnails can be
//! mapped straight into memory without re-decoding.

use super::decode::DecodedImage;
use memmap2::Mmap;
use std::fs::{self, File};
use std::io;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAGIC: &[u8; 8] = b"FOTOTHUM";
const HEADER_LEN: u64 = 8 + 4 + 4 + 4 + 4 + 4;
/// Largest single cached thumbnail entry we will map or read (header included
/// in the total; covers up to 4096x4096 RGBA).
const MAX_ENTRY_BYTES: u64 = 64 * 1024 * 1024;

/// Expected total entry length declared by a valid 28-byte header, or `None`
/// when the header is invalid, has zero dimensions, or declares an entry
/// larger than the cache allows.
fn header_expected_len(header: &[u8]) -> Option<u64> {
    if header.len() < HEADER_LEN as usize || &header[..8] != MAGIC {
        return None;
    }
    let width = u32::from_le_bytes(header[8..12].try_into().ok()?);
    let height = u32::from_le_bytes(header[12..16].try_into().ok()?);
    if width == 0 || height == 0 {
        return None;
    }
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))?
        .checked_mul(4)?;
    let total = HEADER_LEN.checked_add(pixels)?;
    if total > HEADER_LEN + MAX_ENTRY_BYTES {
        return None;
    }
    Some(total)
}

/// Validate one cache entry's bytes against its header and key. Corrupt
/// entries are removed; key/bucket mismatches are left alone (another key owns
/// the file).
fn decode_entry(path: &Path, key: &ThumbKey, data: &[u8]) -> Option<DecodedImage> {
    if data.len() < HEADER_LEN as usize || &data[..8] != MAGIC {
        let _ = fs::remove_file(path);
        return None;
    }
    let width = u32::from_le_bytes(data[8..12].try_into().ok()?);
    let height = u32::from_le_bytes(data[12..16].try_into().ok()?);
    let bucket = u32::from_le_bytes(data[16..20].try_into().ok()?);
    let source_width = u32::from_le_bytes(data[20..24].try_into().ok()?);
    let source_height = u32::from_le_bytes(data[24..28].try_into().ok()?);
    if bucket != key.bucket || width == 0 || height == 0 {
        return None;
    }
    let expected = width as usize * height as usize * 4;
    let pixels = &data[28..];
    if pixels.len() != expected {
        let _ = fs::remove_file(path);
        return None;
    }
    Some(DecodedImage {
        width,
        height,
        rgba: pixels.to_vec(),
        source_width: if source_width == 0 {
            width
        } else {
            source_width
        },
        source_height: if source_height == 0 {
            height
        } else {
            source_height
        },
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThumbKey {
    pub canonical_path: String,
    pub mtime_secs: i64,
    pub mtime_nanos: u32,
    pub file_size: u64,
    pub bucket: u32,
}

impl ThumbKey {
    pub fn for_path(path: &Path, bucket: u32) -> io::Result<Self> {
        let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let meta = fs::metadata(&canonical)?;
        let modified = meta.modified().unwrap_or(UNIX_EPOCH);
        let duration = modified.duration_since(UNIX_EPOCH).unwrap_or_default();
        Ok(ThumbKey {
            canonical_path: canonical.to_string_lossy().into_owned(),
            mtime_secs: duration.as_secs() as i64,
            mtime_nanos: duration.subsec_nanos(),
            file_size: meta.len(),
            bucket,
        })
    }

    pub fn hash(&self) -> u64 {
        let mut hash: u64 = 0xcbf29ce484222325;
        let mut write = |bytes: &[u8]| {
            for byte in bytes {
                hash ^= *byte as u64;
                hash = hash.wrapping_mul(0x100000001b3);
            }
        };
        write(self.canonical_path.as_bytes());
        write(&self.mtime_secs.to_le_bytes());
        write(&self.mtime_nanos.to_le_bytes());
        write(&self.file_size.to_le_bytes());
        write(&self.bucket.to_le_bytes());
        hash
    }

    pub fn cache_file_name(&self) -> String {
        format!("{:016x}.thumb", self.hash())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PruneStats {
    pub removed_expired: usize,
    pub removed_size: usize,
    pub bytes_before: u64,
    pub bytes_after: u64,
}

pub struct ThumbCache {
    dir: PathBuf,
    max_bytes: u64,
    ttl: Duration,
    stores: Mutex<u64>,
}

impl ThumbCache {
    pub fn new(dir: PathBuf, max_bytes: u64, ttl: Duration) -> Self {
        ThumbCache {
            dir,
            max_bytes,
            ttl,
            stores: Mutex::new(0),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn path_for(&self, key: &ThumbKey) -> PathBuf {
        self.dir.join(key.cache_file_name())
    }

    /// Try to load a cached thumbnail. Returns `None` on a miss, corrupt entry,
    /// or metadata mismatch.
    pub fn load(&self, key: &ThumbKey) -> Option<DecodedImage> {
        let path = self.path_for(key);
        let file = File::open(&path).ok()?;
        let meta = file.metadata().ok()?;
        if !meta.is_file() {
            return None;
        }
        // SIGBUS hazard: a memory map raises SIGBUS (terminating the process)
        // when the mapped file is truncated by another writer while pages are
        // touched. Before mapping, verify the file is a regular file (checked
        // above) and read its header to confirm the claimed entry length
        // matches the current file length. If the map fails or the mapped
        // length disagrees, fall back to a bounded ordinary read, which
        // re-validates regular-file status and never maps.
        let mut header = [0u8; HEADER_LEN as usize];
        let expected_len = match file.read_exact_at(&mut header, 0) {
            Ok(()) => header_expected_len(&header),
            Err(_) => None,
        };
        let mapped = if expected_len == Some(meta.len()) {
            // SAFETY: the handle refers to an open regular file; the read-only
            // mapping is only read through `decode_entry`, which copies bytes
            // out, and the mapped length is re-checked before use.
            unsafe { Mmap::map(&file) }.ok()
        } else {
            None
        };
        let decoded = match mapped {
            Some(map) if map.len() as u64 == meta.len() => decode_entry(&path, key, &map),
            _ => {
                let limit = HEADER_LEN + MAX_ENTRY_BYTES;
                let bytes = crate::util::read_regular_bounded(&path, limit).ok()?;
                decode_entry(&path, key, &bytes)
            }
        }?;
        // LRU bookkeeping: refresh the entry mtime so prune keeps recently
        // loaded thumbnails ahead of older unused ones.
        let _ = file.set_modified(SystemTime::now());
        Some(decoded)
    }

    /// Store a thumbnail. Empty/broken images are rejected. Errors are
    /// returned to the caller; cache failures must never break browsing.
    pub fn store(&self, key: &ThumbKey, image: &DecodedImage) -> io::Result<()> {
        let expected = image.width as usize * image.height as usize * 4;
        if image.width == 0 || image.height == 0 || image.rgba.len() != expected {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid thumbnail dimensions",
            ));
        }
        fs::create_dir_all(&self.dir)?;
        let mut data = Vec::with_capacity(HEADER_LEN as usize + expected);
        data.extend_from_slice(MAGIC);
        data.extend_from_slice(&image.width.to_le_bytes());
        data.extend_from_slice(&image.height.to_le_bytes());
        data.extend_from_slice(&key.bucket.to_le_bytes());
        data.extend_from_slice(&image.source_width.to_le_bytes());
        data.extend_from_slice(&image.source_height.to_le_bytes());
        data.extend_from_slice(&image.rgba);
        let target = self.path_for(key);
        crate::util::write_atomic_private(&target, &data)?;
        let mut stores = self.stores.lock().unwrap_or_else(|e| e.into_inner());
        *stores += 1;
        let should_prune = (*stores).is_multiple_of(64);
        drop(stores);
        if should_prune {
            let _ = self.prune();
        }
        Ok(())
    }

    /// Remove expired entries, then evict least-recently-used entries until
    /// the cache is under its configured size bound. Recency comes from the
    /// entry mtime, which `load` refreshes on every cache hit.
    pub fn prune(&self) -> io::Result<PruneStats> {
        let mut stats = PruneStats::default();
        let entries = match fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(stats),
            Err(err) => return Err(err),
        };
        let now = SystemTime::now();
        let mut files: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("thumb") {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let len = meta.len();
            stats.bytes_before += len;
            let modified = meta.modified().unwrap_or(UNIX_EPOCH);
            let age = now.duration_since(modified).unwrap_or_default();
            if age > self.ttl && fs::remove_file(&path).is_ok() {
                stats.removed_expired += 1;
                stats.removed_size += 1;
                stats.bytes_before -= len;
                continue;
            }
            files.push((path, len, modified));
        }
        let mut total: u64 = files.iter().map(|(_, len, _)| *len).sum();
        if total > self.max_bytes {
            // Oldest modified first.
            files.sort_by_key(|(_, _, modified)| *modified);
            for (path, len, _) in files {
                if total <= self.max_bytes {
                    break;
                }
                if fs::remove_file(&path).is_ok() {
                    total -= len;
                    stats.removed_size += 1;
                }
            }
        }
        stats.bytes_after = total;
        Ok(stats)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::decode::DecodedImage;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn temp_dir(name: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            crate::test_root().join(format!("foto-cache-test-{}-{name}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sample(width: u32, height: u32, fill: u8) -> DecodedImage {
        DecodedImage {
            width,
            height,
            rgba: vec![fill; width as usize * height as usize * 4],
            source_width: width * 4,
            source_height: height * 2,
        }
    }

    fn write_source(path: &Path, data: &[u8]) {
        fs::write(path, data).unwrap_or_else(|err| panic!("write {}: {err}", path.display()));
    }

    #[test]
    fn roundtrips_and_keys_on_metadata() {
        let dir = temp_dir("roundtrip");
        let src = dir.join("source.png");
        write_source(&src, b"abcdef");
        let cache_dir = dir.join("thumbs");
        let cache = ThumbCache::new(cache_dir, 10 * 1024 * 1024, Duration::from_secs(3600));
        let key = ThumbKey::for_path(&src, 256).unwrap();
        assert!(cache.load(&key).is_none());
        let thumb = sample(256, 128, 77);
        cache.store(&key, &thumb).unwrap();
        assert_eq!(cache.load(&key), Some(thumb));

        // Same path/size but changed mtime must miss.
        write_source(&src, b"abcdeg");
        let changed = ThumbKey::for_path(&src, 256).unwrap();
        assert_ne!(key.hash(), changed.hash());
        assert!(cache.load(&changed).is_none());

        // Different bucket misses.
        let other_bucket = ThumbKey::for_path(&src, 512).unwrap();
        assert!(cache.load(&other_bucket).is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_entries_are_discarded() {
        let dir = temp_dir("corrupt");
        let src = dir.join("source.png");
        write_source(&src, b"abc");
        let cache = ThumbCache::new(
            dir.join("thumbs"),
            10 * 1024 * 1024,
            Duration::from_secs(3600),
        );
        let key = ThumbKey::for_path(&src, 128).unwrap();
        cache.store(&key, &sample(4, 4, 1)).unwrap();
        let file = cache.path_for(&key);
        fs::write(&file, b"corrupt").unwrap();
        assert!(cache.load(&key).is_none());
        assert!(!file.exists());

        // Wrong pixel length is also rejected.
        let mut data = Vec::new();
        data.extend_from_slice(MAGIC);
        data.extend_from_slice(&4u32.to_le_bytes());
        data.extend_from_slice(&4u32.to_le_bytes());
        data.extend_from_slice(&128u32.to_le_bytes());
        data.extend_from_slice(&4u32.to_le_bytes());
        data.extend_from_slice(&4u32.to_le_bytes());
        data.extend_from_slice(&[0u8; 10]);
        fs::write(&file, &data).unwrap();
        assert!(cache.load(&key).is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn prune_enforces_size_and_ttl() {
        let dir = temp_dir("prune");
        let cache_dir = dir.join("thumbs");
        let cache = ThumbCache::new(cache_dir, 5000, Duration::from_secs(60));
        let mut keys = Vec::new();
        for i in 0..5 {
            let src = dir.join(format!("src{i}.png"));
            write_source(&src, b"data");
            let key = ThumbKey::for_path(&src, 64).unwrap();
            cache.store(&key, &sample(16, 16, i as u8)).unwrap();
            keys.push(key);
            std::thread::sleep(Duration::from_millis(20));
        }
        let stats = cache.prune().unwrap();
        assert!(
            stats.removed_size >= 1,
            "expected size eviction, got {stats:?}"
        );
        assert!(stats.bytes_after <= 5000);

        // Expire everything with a zero TTL.
        let expired = ThumbCache::new(dir.join("thumbs"), 5000, Duration::ZERO);
        std::thread::sleep(Duration::from_millis(20));
        let stats = expired.prune().unwrap();
        // The first prune already evicted one entry to satisfy the size bound.
        assert_eq!(stats.removed_expired, 4);
        assert_eq!(stats.bytes_after, 0);
        assert!(!keys[0].cache_file_name().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn prune_handles_missing_directory() {
        let dir = temp_dir("missing");
        let cache = ThumbCache::new(dir.join("thumbs"), 100, Duration::from_secs(60));
        let stats = cache.prune().unwrap();
        assert_eq!(stats, PruneStats::default());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_refreshes_lru_order_for_prune() {
        let dir = temp_dir("lru");
        // Every 16x16 entry is HEADER_LEN + 16 * 16 * 4 bytes; allow two.
        let entry_bytes = HEADER_LEN + 16 * 16 * 4;
        let cache = ThumbCache::new(
            dir.join("thumbs"),
            entry_bytes * 2,
            Duration::from_secs(3600),
        );
        let mut keys = Vec::new();
        for i in 0..3 {
            let src = dir.join(format!("src{i}.png"));
            write_source(&src, b"data");
            let key = ThumbKey::for_path(&src, 64).unwrap();
            cache.store(&key, &sample(16, 16, i as u8)).unwrap();
            keys.push(key);
            std::thread::sleep(Duration::from_millis(20));
        }
        // Loading the oldest entry makes it the most recently used.
        assert!(cache.load(&keys[0]).is_some());
        std::thread::sleep(Duration::from_millis(20));
        let stats = cache.prune().unwrap();
        assert_eq!(stats.removed_size, 1, "expected one eviction: {stats:?}");
        assert!(
            cache.path_for(&keys[0]).exists(),
            "recently loaded entry must survive prune"
        );
        assert!(
            !cache.path_for(&keys[1]).exists(),
            "oldest untouched entry should be evicted"
        );
        assert!(cache.path_for(&keys[2]).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn store_survives_broken_payload_check() {
        let dir = temp_dir("invalid");
        let src = dir.join("source.png");
        write_source(&src, b"abc");
        let cache = ThumbCache::new(dir.join("thumbs"), 1000, Duration::from_secs(60));
        let key = ThumbKey::for_path(&src, 128).unwrap();
        let broken = DecodedImage {
            width: 4,
            height: 4,
            rgba: vec![0; 2],
            source_width: 4,
            source_height: 4,
        };
        assert!(cache.store(&key, &broken).is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
