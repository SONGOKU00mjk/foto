//! Persistent input history and opt-in recents pinning.
//!
//! File format (`$XDG_STATE_HOME/foto/history.bin`, little-endian via [`crate::binio`]):
//!
//! ```text
//! magic         8 bytes   b"FOTOHIS1"
//! version       u8        1
//! count         u32       0..=1000; MRU first
//! repeat count:
//!   text        String    u32 byte length + UTF-8 bytes
//!   mode        u8        1..=8 (see [`HistoryMode`]); unknown tags are skipped
//!   last_used   u64       Unix seconds (`util::now_unix()`)
//!   count       u32       accept count, saturating
//! ```

use crate::binio::{Decoder, Encoder};
use crate::clipboard;
use crate::entry::{Action, Entry, ModeId};
use crate::util::{self, now_unix};
use std::fs;
use std::io;
use std::path::PathBuf;

pub const MAGIC: &[u8; 8] = b"FOTOHIS1";
pub const FORMAT_VERSION: u8 = 1;
pub const DEFAULT_MAX_ENTRIES: usize = 100;
pub const MIN_MAX_ENTRIES: usize = 10;
pub const MAX_MAX_ENTRIES: usize = 1000;
/// Bounded read cap; a larger file is ignored as if absent.
pub const MAX_HISTORY_FILE_BYTES: u64 = 256 * 1024;
/// Per-entry cap (the file cap dominates).
pub const MAX_HISTORY_TEXT_BYTES: usize = 64 * 1024;
/// Decode guard for the entry count field.
pub const MAX_DECODE_COUNT: u32 = 1000;

/// Mode tag stored in each history entry (frozen: 1=dmenu, 2=browser path,
/// 3=drun, 4=run, 5=window, 6=ssh, 7=combi, 8=script/custom).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HistoryMode {
    Dmenu = 1,
    Browser = 2,
    Drun = 3,
    Run = 4,
    Window = 5,
    Ssh = 6,
    Combi = 7,
    Script = 8,
}

impl HistoryMode {
    pub fn from_tag(tag: u8) -> Option<HistoryMode> {
        match tag {
            1 => Some(HistoryMode::Dmenu),
            2 => Some(HistoryMode::Browser),
            3 => Some(HistoryMode::Drun),
            4 => Some(HistoryMode::Run),
            5 => Some(HistoryMode::Window),
            6 => Some(HistoryMode::Ssh),
            7 => Some(HistoryMode::Combi),
            8 => Some(HistoryMode::Script),
            _ => None,
        }
    }

    pub fn tag(self) -> u8 {
        self as u8
    }

    /// Tag used when recording an accept in `mode`; History behaves as Dmenu.
    pub fn for_mode(mode: ModeId) -> Option<HistoryMode> {
        match mode {
            ModeId::Dmenu | ModeId::History => Some(HistoryMode::Dmenu),
            ModeId::Images | ModeId::Filebrowser => Some(HistoryMode::Browser),
            ModeId::Drun => Some(HistoryMode::Drun),
            ModeId::Run => Some(HistoryMode::Run),
            ModeId::Window => Some(HistoryMode::Window),
            ModeId::Ssh => Some(HistoryMode::Ssh),
            ModeId::Combi => Some(HistoryMode::Combi),
            ModeId::Script => Some(HistoryMode::Script),
        }
    }

    /// Recents tag for a mode, or None when recents do not apply.
    pub fn recents_tag(mode: ModeId) -> Option<HistoryMode> {
        match mode {
            ModeId::Drun => Some(HistoryMode::Drun),
            ModeId::Run => Some(HistoryMode::Run),
            ModeId::Ssh => Some(HistoryMode::Ssh),
            ModeId::Images | ModeId::Filebrowser => Some(HistoryMode::Browser),
            ModeId::Combi => Some(HistoryMode::Combi),
            ModeId::Window => Some(HistoryMode::Window),
            ModeId::Dmenu | ModeId::History | ModeId::Script => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    pub text: String,
    pub mode: HistoryMode,
    pub last_used: u64,
    pub count: u32,
}

#[derive(Debug, Clone, Default)]
pub struct History {
    path: Option<PathBuf>,
    entries: Vec<HistoryEntry>,
    max_entries: usize,
}

fn clamp_max_entries(max_entries: usize) -> usize {
    if max_entries == 0 {
        DEFAULT_MAX_ENTRIES
    } else {
        max_entries.clamp(MIN_MAX_ENTRIES, MAX_MAX_ENTRIES)
    }
}

impl History {
    pub fn empty() -> Self {
        History {
            path: None,
            entries: Vec::new(),
            max_entries: DEFAULT_MAX_ENTRIES,
        }
    }

    pub fn with_path(path: PathBuf, max_entries: usize) -> Self {
        History {
            path: Some(path),
            entries: Vec::new(),
            max_entries: clamp_max_entries(max_entries),
        }
    }

    /// Bounded read ([`MAX_HISTORY_FILE_BYTES`]) + decode; any error or
    /// corruption yields an empty history.
    pub fn load(path: PathBuf, max_entries: usize) -> Self {
        let max_entries = clamp_max_entries(max_entries);
        let entries = util::read_regular_bounded(&path, MAX_HISTORY_FILE_BYTES)
            .ok()
            .and_then(|data| decode(&data).ok())
            .unwrap_or_default();
        let mut history = History {
            path: Some(path),
            entries,
            max_entries,
        };
        history.entries.truncate(max_entries);
        history
    }

    /// MRU insert: dedupe by exact text, count += 1 (saturating), last_used = now,
    /// move to front, set mode to `mode`, truncate to max_entries. Empty text is refused.
    pub fn record_at(&mut self, text: &str, mode: HistoryMode, now: u64) -> bool {
        if text.is_empty() || text.len() > MAX_HISTORY_TEXT_BYTES {
            return false;
        }
        let max_entries = clamp_max_entries(self.max_entries);
        self.max_entries = max_entries;
        if let Some(pos) = self.entries.iter().position(|entry| entry.text == text) {
            let mut entry = self.entries.remove(pos);
            entry.count = entry.count.saturating_add(1);
            entry.last_used = now;
            entry.mode = mode;
            self.entries.insert(0, entry);
        } else {
            self.entries.insert(
                0,
                HistoryEntry {
                    text: text.to_string(),
                    mode,
                    last_used: now,
                    count: 1,
                },
            );
        }
        self.entries.truncate(max_entries);
        true
    }

    pub fn record(&mut self, text: &str, mode: HistoryMode) -> bool {
        self.record_at(text, mode, now_unix())
    }

    /// Atomic save: create_dir_all(parent) + [`util::write_atomic_private`].
    pub fn save(&self) -> io::Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let bytes = encode(&self.entries);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        util::write_atomic_private(path, &bytes)
    }

    pub fn entries(&self) -> &[HistoryEntry] {
        &self.entries
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

fn encode(entries: &[HistoryEntry]) -> Vec<u8> {
    let mut enc = Encoder::new();
    enc.bytes(MAGIC);
    enc.u8(FORMAT_VERSION);
    enc.u32(entries.len() as u32);
    for entry in entries {
        enc.str(&entry.text);
        enc.u8(entry.mode.tag());
        enc.u64(entry.last_used);
        enc.u32(entry.count);
    }
    enc.into_vec()
}

pub(crate) fn decode(data: &[u8]) -> Result<Vec<HistoryEntry>, &'static str> {
    let mut dec = Decoder::new(data);
    let mut magic = [0u8; 8];
    for slot in &mut magic {
        *slot = dec.u8()?;
    }
    if &magic != MAGIC {
        return Err("bad history magic");
    }
    let version = dec.u8()?;
    if version != FORMAT_VERSION {
        return Err("unsupported history version");
    }
    let count = dec.u32()?;
    if count > MAX_DECODE_COUNT {
        return Err("history entry count too large");
    }
    let mut entries = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let text = dec.str()?;
        let mode = dec.u8()?;
        let last_used = dec.u64()?;
        let count = dec.u32()?;
        if text.is_empty() || text.len() > MAX_HISTORY_TEXT_BYTES {
            continue;
        }
        let Some(mode) = HistoryMode::from_tag(mode) else {
            continue;
        };
        entries.push(HistoryEntry {
            text,
            mode,
            last_used,
            count,
        });
    }
    Ok(entries)
}

/// Pin matching recent entries to the front of `entries` by raising their
/// `bias`. Matching uses the same payload text that copy/history use.
pub fn apply_recents(entries: &mut [Entry], history: &History, mode: ModeId) {
    let Some(tag) = HistoryMode::recents_tag(mode) else {
        return;
    };
    let recent: Vec<&str> = history
        .entries
        .iter()
        .filter(|entry| entry.mode == tag)
        .map(|entry| entry.text.as_str())
        .collect();
    if recent.is_empty() {
        return;
    }
    // First (MRU) occurrence wins; unmatched history entries are ignored.
    for (rank, text) in recent.iter().enumerate() {
        let bias = 10_000i32 + (recent.len() - rank) as i32;
        let mut matched = false;
        for entry in entries.iter_mut() {
            if matched {
                continue;
            }
            let payload = clipboard::entry_payload(entry, None);
            let Some((entry_text, _)) = payload else {
                continue;
            };
            if entry_text == *text && !entry_text.is_empty() {
                entry.bias = bias;
                matched = true;
            }
        }
    }
}

/// Build history-mode entries (MRU rank, action Dmenu, origin History).
pub fn mode_entries(history: &History) -> Vec<Entry> {
    history
        .entries
        .iter()
        .enumerate()
        .map(|(rank, entry)| Entry {
            text: entry.text.clone(),
            extra: None,
            info: None,
            icon: None,
            selectable: true,
            source_index: rank,
            action: Action::Dmenu,
            bias: 0,
            frecency_key: None,
            origin: ModeId::History,
            media: None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn temp_path(name: &str) -> PathBuf {
        crate::test_root().join(format!("foto-history-test-{}-{name}", std::process::id()))
    }

    #[test]
    fn roundtrip_preserves_entries_and_mru_order() {
        let path = temp_path("roundtrip.bin");
        let _ = fs::remove_file(&path);
        let mut history = History::load(path.clone(), DEFAULT_MAX_ENTRIES);
        history.record_at("first", HistoryMode::Dmenu, 100);
        history.record_at("second", HistoryMode::Browser, 200);
        history.record_at("third", HistoryMode::Ssh, 300);
        history.save().unwrap();
        let loaded = History::load(path.clone(), DEFAULT_MAX_ENTRIES);
        assert_eq!(
            loaded.entries(),
            &[
                HistoryEntry {
                    text: "third".into(),
                    mode: HistoryMode::Ssh,
                    last_used: 300,
                    count: 1,
                },
                HistoryEntry {
                    text: "second".into(),
                    mode: HistoryMode::Browser,
                    last_used: 200,
                    count: 1,
                },
                HistoryEntry {
                    text: "first".into(),
                    mode: HistoryMode::Dmenu,
                    last_used: 100,
                    count: 1,
                },
            ]
        );
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn recording_dedupes_updates_count_and_moves_to_front() {
        let mut history = History::empty();
        history.record_at("A", HistoryMode::Dmenu, 10);
        history.record_at("B", HistoryMode::Drun, 20);
        history.record_at("A", HistoryMode::Run, 30);
        let entries = history.entries();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].text, "A");
        assert_eq!(entries[0].count, 2);
        assert_eq!(entries[0].last_used, 30);
        assert_eq!(entries[0].mode, HistoryMode::Run);
        assert_eq!(entries[1].text, "B");
    }

    #[test]
    fn dedupe_is_exact_text_only() {
        let mut history = History::empty();
        history.record_at("Foo", HistoryMode::Dmenu, 1);
        history.record_at("foo", HistoryMode::Dmenu, 2);
        history.record_at("Foo ", HistoryMode::Dmenu, 3);
        assert_eq!(history.len(), 3);
        assert!(!history.record_at("", HistoryMode::Dmenu, 4));
    }

    #[test]
    fn cap_drops_oldest_entries() {
        let mut history = History::with_path(temp_path("cap.bin"), 10);
        for i in 0..15 {
            history.record_at(&format!("entry-{i}"), HistoryMode::Dmenu, i);
        }
        assert_eq!(history.len(), 10);
        assert_eq!(history.entries()[0].text, "entry-14");
        assert_eq!(history.entries()[9].text, "entry-5");
    }

    #[test]
    fn with_path_clamps_max_entries() {
        let low = History::with_path(temp_path("low.bin"), 1);
        assert_eq!(low.max_entries, MIN_MAX_ENTRIES);
        let high = History::with_path(temp_path("high.bin"), 1_000_000);
        assert_eq!(high.max_entries, MAX_MAX_ENTRIES);
        let zero = History::with_path(temp_path("zero.bin"), 0);
        assert_eq!(zero.max_entries, DEFAULT_MAX_ENTRIES);
    }

    #[test]
    fn corrupt_files_load_as_empty() {
        let base = temp_path("corrupt.bin");
        // bad magic
        fs::write(&base, b"XXXXXXXX\x01\x00\x00\x00\x00").unwrap();
        assert!(History::load(base.clone(), 100).is_empty());
        // wrong version
        fs::write(&base, b"FOTOHIS1\x02\x00\x00\x00\x00").unwrap();
        assert!(History::load(base.clone(), 100).is_empty());
        // count > 1000
        let mut bad_count = Vec::new();
        bad_count.extend_from_slice(b"FOTOHIS1");
        bad_count.push(1);
        bad_count.extend_from_slice(&1001u32.to_le_bytes());
        fs::write(&base, &bad_count).unwrap();
        assert!(History::load(base.clone(), 100).is_empty());
        // truncated at every prefix of a valid file
        let mut valid = History::empty();
        valid.record_at("entry", HistoryMode::Dmenu, 5);
        let bytes = encode(valid.entries());
        for cut in 0..bytes.len() {
            fs::write(&base, &bytes[..cut]).unwrap();
            assert!(History::load(base.clone(), 100).is_empty(), "cut {cut}");
        }
        // invalid UTF-8 text
        let mut bad_utf8 = Vec::new();
        bad_utf8.extend_from_slice(b"FOTOHIS1");
        bad_utf8.push(1);
        bad_utf8.extend_from_slice(&1u32.to_le_bytes());
        bad_utf8.extend_from_slice(&2u32.to_le_bytes());
        bad_utf8.extend_from_slice(&[0xff, 0xfe]);
        bad_utf8.push(1);
        bad_utf8.extend_from_slice(&0u64.to_le_bytes());
        bad_utf8.extend_from_slice(&1u32.to_le_bytes());
        fs::write(&base, &bad_utf8).unwrap();
        assert!(History::load(base.clone(), 100).is_empty());
        // unknown mode tag is skipped, trailing bytes ignored
        let mut unknown = Vec::new();
        unknown.extend_from_slice(b"FOTOHIS1");
        unknown.push(1);
        unknown.extend_from_slice(&2u32.to_le_bytes());
        unknown.extend_from_slice(&5u32.to_le_bytes());
        unknown.extend_from_slice(b"good!");
        unknown.push(HistoryMode::Dmenu.tag());
        unknown.extend_from_slice(&7u64.to_le_bytes());
        unknown.extend_from_slice(&3u32.to_le_bytes());
        unknown.extend_from_slice(&1u32.to_le_bytes());
        unknown.extend_from_slice(b"x");
        unknown.push(200); // unknown tag => skipped
        unknown.extend_from_slice(&0u64.to_le_bytes());
        unknown.extend_from_slice(&1u32.to_le_bytes());
        unknown.extend_from_slice(b"trailing");
        fs::write(&base, &unknown).unwrap();
        let loaded = History::load(base.clone(), 100);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded.entries()[0].text, "good!");
        // oversize file ignored (300 KiB > 256 KiB cap)
        let oversize = vec![0u8; 300 * 1024];
        fs::write(&base, &oversize).unwrap();
        assert!(History::load(base.clone(), 100).is_empty());
        // missing file and directory-as-file
        let _ = fs::remove_file(&base);
        assert!(History::load(base.clone(), 100).is_empty());
        fs::create_dir_all(&base).unwrap();
        assert!(History::load(base.clone(), 100).is_empty());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn save_creates_parent_dirs_and_replaces_corrupt_file() {
        let root = temp_path("save-dir");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let path = root.join("history.bin");
        fs::write(&path, b"garbage").unwrap();
        let mut history = History::with_path(path.clone(), 100);
        history.record_at("saved", HistoryMode::Window, 42);
        history.save().unwrap();
        let loaded = History::load(path.clone(), 100);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded.entries()[0].text, "saved");
        // Missing parent directories are created on demand.
        let nested = root.join("nested").join("deeper").join("history.bin");
        let mut nested_history = History::with_path(nested.clone(), 100);
        nested_history.record_at("nested", HistoryMode::Dmenu, 7);
        nested_history.save().unwrap();
        assert_eq!(History::load(nested, 100).len(), 1);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn mode_tables() {
        assert_eq!(
            HistoryMode::for_mode(ModeId::Dmenu),
            Some(HistoryMode::Dmenu)
        );
        assert_eq!(
            HistoryMode::for_mode(ModeId::History),
            Some(HistoryMode::Dmenu)
        );
        assert_eq!(
            HistoryMode::for_mode(ModeId::Images),
            Some(HistoryMode::Browser)
        );
        assert_eq!(
            HistoryMode::for_mode(ModeId::Filebrowser),
            Some(HistoryMode::Browser)
        );
        assert_eq!(
            HistoryMode::for_mode(ModeId::Combi),
            Some(HistoryMode::Combi)
        );
        assert_eq!(HistoryMode::recents_tag(ModeId::Dmenu), None);
        assert_eq!(HistoryMode::recents_tag(ModeId::History), None);
        assert_eq!(HistoryMode::recents_tag(ModeId::Script), None);
        assert_eq!(
            HistoryMode::recents_tag(ModeId::Images),
            Some(HistoryMode::Browser)
        );
        for tag in 1..=8u8 {
            assert_eq!(HistoryMode::from_tag(tag).unwrap().tag(), tag);
        }
        assert_eq!(HistoryMode::from_tag(0), None);
        assert_eq!(HistoryMode::from_tag(9), None);
        assert_eq!(HistoryMode::from_tag(255), None);
    }

    #[test]
    fn apply_recents_pins_matching_entries_by_bias() {
        fn media(path: &str) -> Entry {
            let mut entry = Entry::simple(path, ModeId::Filebrowser);
            entry.media = Some(crate::entry::MediaInfo {
                path: PathBuf::from(path),
                is_dir: false,
                file_size: 1,
                modified_secs: None,
                format: None,
                width: None,
                height: None,
                random_rank: 0,
            });
            entry
        }
        let mut history = History::empty();
        history.record_at("second", HistoryMode::Browser, 10);
        history.record_at("first", HistoryMode::Browser, 20);
        let mut entries = vec![media("first"), media("other"), media("second")];
        apply_recents(&mut entries, &history, ModeId::Filebrowser);
        assert!(entries[0].bias > entries[1].bias);
        assert!(entries[0].bias > entries[2].bias);
        assert!(entries[2].bias > entries[1].bias);
        assert_eq!(entries[0].bias, 10_002);
        assert_eq!(entries[2].bias, 10_001);
        assert_eq!(entries[1].bias, 0);
    }

    #[test]
    fn apply_recents_ignores_non_recents_modes_and_unmatched() {
        let mut history = History::empty();
        history.record_at("first", HistoryMode::Dmenu, 10);
        let mut entries = vec![Entry::simple("first", ModeId::Dmenu)];
        apply_recents(&mut entries, &history, ModeId::Dmenu);
        assert_eq!(entries[0].bias, 0);
        let mut history = History::empty();
        history.record_at("missing", HistoryMode::Drun, 10);
        let mut entries = vec![Entry::simple("present", ModeId::Drun)];
        apply_recents(&mut entries, &history, ModeId::Drun);
        assert_eq!(entries[0].bias, 0);
    }

    #[test]
    fn mode_entries_are_mru_ranked_dmenu_rows() {
        let mut history = History::empty();
        history.record_at("b", HistoryMode::Dmenu, 1);
        history.record_at("a", HistoryMode::Dmenu, 2);
        let entries = mode_entries(&history);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].text, "a");
        assert_eq!(entries[0].source_index, 0);
        assert_eq!(entries[1].source_index, 1);
        assert!(entries.iter().all(|entry| entry.origin == ModeId::History));
        assert!(entries
            .iter()
            .all(|entry| matches!(entry.action, Action::Dmenu)));
    }

    #[test]
    fn load_truncates_to_max_entries() {
        let path = temp_path("truncate.bin");
        let _ = fs::remove_file(&path);
        let mut history = History::with_path(path.clone(), 100);
        for i in 0..20 {
            history.record_at(&format!("entry-{i}"), HistoryMode::Dmenu, i);
        }
        history.save().unwrap();
        let loaded = History::load(path.clone(), 10);
        assert_eq!(loaded.len(), 10);
        assert_eq!(loaded.entries()[0].text, "entry-19");
        assert_eq!(loaded.entries()[9].text, "entry-10");
        let _ = fs::remove_file(Path::new(&path));
    }
}
