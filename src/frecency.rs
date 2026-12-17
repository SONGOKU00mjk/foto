//! Persistent frecency state (launch count + recency).

use crate::binio::{Decoder, Encoder};
use crate::util::now_unix;
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::PathBuf;

const MAGIC: &[u8] = b"FOTOFRE1";
const HOUR: u64 = 3600;
const DAY: u64 = 24 * HOUR;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Record {
    pub count: u64,
    pub last_launch: u64,
}

#[derive(Debug, Clone, Default)]
pub struct Frecency {
    path: Option<PathBuf>,
    records: HashMap<String, Record>,
}

impl Frecency {
    pub fn empty() -> Self {
        Self::default()
    }

    pub fn with_path(path: PathBuf) -> Self {
        Frecency {
            path: Some(path),
            records: HashMap::new(),
        }
    }

    pub fn load(path: PathBuf) -> Self {
        let records = fs::read(&path)
            .ok()
            .and_then(|data| decode(&data).ok())
            .unwrap_or_default();
        Frecency {
            path: Some(path),
            records,
        }
    }

    pub fn set(&mut self, key: &str, record: Record) {
        self.records.insert(key.to_string(), record);
    }

    pub fn get(&self, key: &str) -> Option<Record> {
        self.records.get(key).copied()
    }

    pub fn record_launch(&mut self, key: &str) {
        let now = now_unix();
        self.record_launch_at(key, now);
    }

    pub fn record_launch_at(&mut self, key: &str, now: u64) {
        let record = self.records.entry(key.to_string()).or_default();
        record.count = record.count.saturating_add(1);
        record.last_launch = now;
    }

    pub fn bias(&self, key: &str) -> i32 {
        self.bias_at(key, now_unix())
    }

    pub fn bias_at(&self, key: &str, now: u64) -> i32 {
        let Some(record) = self.records.get(key) else {
            return 0;
        };
        let age = now.saturating_sub(record.last_launch);
        let recency = if age < HOUR {
            60
        } else if age < DAY {
            40
        } else if age < 7 * DAY {
            20
        } else if age < 30 * DAY {
            8
        } else {
            0
        };
        let frequency = (record.count.min(20) as i32) * 2;
        recency + frequency
    }

    pub fn save(&self) -> io::Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let mut enc = Encoder::new();
        enc.bytes(MAGIC);
        enc.u32(self.records.len() as u32);
        let mut keys: Vec<&String> = self.records.keys().collect();
        keys.sort();
        for key in keys {
            let record = self.records[key];
            enc.str(key);
            enc.u64(record.count);
            enc.u64(record.last_launch);
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension(format!("tmp{}", std::process::id()));
        fs::write(&tmp, enc.into_vec())?;
        fs::rename(tmp, path)?;
        Ok(())
    }
}

fn decode(data: &[u8]) -> Result<HashMap<String, Record>, &'static str> {
    let mut dec = Decoder::new(data);
    // Verify magic.
    let mut magic = [0u8; 8];
    for slot in &mut magic {
        *slot = dec.u8()?;
    }
    if magic != MAGIC {
        return Err("bad frecency magic");
    }
    let count = dec.u32()? as usize;
    if count > 1_000_000 {
        return Err("frecency record count too large");
    }
    let mut records = HashMap::with_capacity(count);
    for _ in 0..count {
        let key = dec.str()?;
        let count = dec.u64()?;
        let last_launch = dec.u64()?;
        records.insert(key, Record { count, last_launch });
    }
    Ok(records)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        crate::test_root().join(format!("foto-test-{}-{name}", std::process::id()))
    }

    #[test]
    fn records_and_roundtrips() {
        let path = temp_path("frecency.bin");
        let _ = fs::remove_file(&path);
        let mut f = Frecency::load(path.clone());
        f.record_launch_at("firefox", 1000);
        f.record_launch_at("firefox", 2000);
        f.record_launch_at("foot", 2000);
        f.save().unwrap();

        let loaded = Frecency::load(path.clone());
        assert_eq!(
            loaded.get("firefox"),
            Some(Record {
                count: 2,
                last_launch: 2000
            })
        );
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn bias_prefers_recent_and_frequent() {
        let mut f = Frecency::empty();
        f.set(
            "a",
            Record {
                count: 1,
                last_launch: 100,
            },
        );
        f.set(
            "b",
            Record {
                count: 20,
                last_launch: 0,
            },
        );
        // Recent single launch beats an old frequently-launched entry.
        assert!(f.bias_at("a", 100) > f.bias_at("b", 100 * DAY));
        assert!(f.bias_at("b", 100) > 0);
        assert_eq!(f.bias_at("missing", 100), 0);
        assert!(f.bias_at("b", 100) > 0);
        // Old launches still get frequency credit.
        f.set(
            "old",
            Record {
                count: 1,
                last_launch: 0,
            },
        );
        assert!(f.bias_at("old", 100 * DAY) > 0);
    }

    #[test]
    fn corrupt_state_loads_as_empty() {
        let path = temp_path("bad.bin");
        fs::write(&path, b"garbage").unwrap();
        let f = Frecency::load(path.clone());
        assert!(f.get("anything").is_none());
        let _ = fs::remove_file(&path);
    }
}
