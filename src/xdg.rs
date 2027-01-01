//! XDG base directory helpers.

use std::path::{Path, PathBuf};

/// Parse a path from an environment variable. Only absolute, non-empty paths
/// are accepted: relative values (including "." and "..") are ignored so a
/// hostile or accidental value cannot redirect config/cache/state lookups
/// into the current directory or a parent.
fn parse_absolute_env_path(value: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    let value = value?;
    if value.is_empty() {
        return None;
    }
    let path = Path::new(value);
    if path.is_absolute() {
        Some(path.to_path_buf())
    } else {
        None
    }
}

fn env_path(var: &str) -> Option<PathBuf> {
    parse_absolute_env_path(std::env::var_os(var).as_deref())
}

pub fn home() -> PathBuf {
    env_path("HOME").unwrap_or_else(|| PathBuf::from("/"))
}

pub fn config_home() -> PathBuf {
    env_path("XDG_CONFIG_HOME").unwrap_or_else(|| home().join(".config"))
}

pub fn cache_home() -> PathBuf {
    env_path("XDG_CACHE_HOME").unwrap_or_else(|| home().join(".cache"))
}

pub fn state_home() -> PathBuf {
    env_path("XDG_STATE_HOME").unwrap_or_else(|| home().join(".local/state"))
}

pub fn data_home() -> PathBuf {
    env_path("XDG_DATA_HOME").unwrap_or_else(|| home().join(".local/share"))
}

/// XDG data directories in search order (XDG_DATA_HOME excluded).
pub fn data_dirs() -> Vec<PathBuf> {
    match env_path("XDG_DATA_DIRS") {
        Some(dirs) => {
            let list: Vec<PathBuf> = dirs
                .to_string_lossy()
                .split(':')
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .collect();
            if list.is_empty() {
                default_data_dirs()
            } else {
                list
            }
        }
        None => default_data_dirs(),
    }
}

fn default_data_dirs() -> Vec<PathBuf> {
    vec![
        PathBuf::from("/usr/local/share"),
        PathBuf::from("/usr/share"),
    ]
}

pub fn applications_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![data_home().join("applications")];
    dirs.extend(data_dirs().into_iter().map(|d| d.join("applications")));
    // De-duplicate while preserving search order.
    let mut seen = std::collections::HashSet::new();
    dirs.retain(|d| seen.insert(d.clone()));
    dirs
}

pub fn frecency_path() -> PathBuf {
    state_home().join("foto").join("frecency.bin")
}

pub fn history_path() -> PathBuf {
    state_home().join("foto").join("history.bin")
}

/// Favorites overlay (additions and tombstones over config `[images] favorites`).
pub fn favorites_path() -> PathBuf {
    state_home().join("foto").join("favorites")
}

pub fn drun_cache_path() -> PathBuf {
    cache_home().join("foto").join("drun-index.bin")
}

pub fn thumbs_dir() -> PathBuf {
    cache_home().join("foto").join("thumbs")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_paths_must_be_absolute() {
        assert_eq!(
            parse_absolute_env_path(Some(std::ffi::OsStr::new("/run/user/1000"))),
            Some(PathBuf::from("/run/user/1000"))
        );
        assert_eq!(
            parse_absolute_env_path(Some(std::ffi::OsStr::new("relative/dir"))),
            None
        );
        assert_eq!(
            parse_absolute_env_path(Some(std::ffi::OsStr::new(".."))),
            None
        );
        assert_eq!(
            parse_absolute_env_path(Some(std::ffi::OsStr::new("."))),
            None
        );
        assert_eq!(
            parse_absolute_env_path(Some(std::ffi::OsStr::new(""))),
            None
        );
        assert_eq!(parse_absolute_env_path(None), None);
    }
}
