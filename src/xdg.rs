//! XDG base directory helpers.

use std::path::PathBuf;

fn env_path(var: &str) -> Option<PathBuf> {
    std::env::var_os(var)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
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

pub fn drun_cache_path() -> PathBuf {
    cache_home().join("foto").join("drun-index.bin")
}

pub fn thumbs_dir() -> PathBuf {
    cache_home().join("foto").join("thumbs")
}
