//! `ssh` mode: list host aliases from ~/.ssh/config and ~/.ssh/known_hosts.

use crate::entry::{Action, CommandSpec, Entry, ModeId};
use crate::xdg;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

pub struct LoadedSsh {
    pub entries: Vec<Entry>,
    pub warnings: Vec<String>,
}

fn is_plain_host(host: &str) -> bool {
    !host.is_empty()
        && !host.starts_with('!')
        && !host.starts_with('|')
        && !host.contains('*')
        && !host.contains('?')
        && !host.contains('%')
}

/// Extract host aliases from an OpenSSH client config.
pub fn parse_ssh_config(content: &str) -> Vec<String> {
    let mut hosts = BTreeSet::new();
    for raw in content.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(keyword) = parts.next() else {
            continue;
        };
        if !keyword.eq_ignore_ascii_case("host") {
            continue;
        }
        for candidate in parts {
            let candidate = candidate.trim_matches('"');
            if is_plain_host(candidate) {
                hosts.insert(candidate.to_string());
            }
        }
    }
    hosts.into_iter().collect()
}

/// Extract host names from a known_hosts file, skipping hashed entries.
pub fn parse_known_hosts(content: &str) -> Vec<String> {
    let mut hosts = BTreeSet::new();
    for raw in content.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let mut first = parts.next().unwrap_or("");
        if first.starts_with('@') {
            first = parts.next().unwrap_or("");
        }
        for candidate in first.split(',') {
            let candidate = candidate.trim();
            // Strip a `[host]:port` suffix and skip hashed or wildcard entries.
            let candidate = candidate
                .strip_prefix('[')
                .and_then(|rest| rest.split_once("]"))
                .map(|(host, _)| host)
                .unwrap_or(candidate);
            if is_plain_host(candidate) && !candidate.contains(':') {
                hosts.insert(candidate.to_string());
            }
        }
    }
    hosts.into_iter().collect()
}

pub fn load_from_files(config_path: &Path, known_hosts_path: &Path) -> LoadedSsh {
    let mut warnings = Vec::new();
    let mut hosts = BTreeSet::new();
    if let Ok(content) = fs::read_to_string(config_path) {
        hosts.extend(parse_ssh_config(&content));
    } else if config_path.exists() {
        warnings.push(format!("cannot read {}", config_path.display()));
    }
    if let Ok(content) = fs::read_to_string(known_hosts_path) {
        hosts.extend(parse_known_hosts(&content));
    } else if known_hosts_path.exists() {
        warnings.push(format!("cannot read {}", known_hosts_path.display()));
    }
    let entries = hosts
        .into_iter()
        .enumerate()
        .filter_map(|(index, host)| {
            let spec = CommandSpec::new(&["ssh".to_string(), host.clone()], None, true)?;
            Some(Entry {
                text: host,
                extra: Some("ssh".to_string()),
                info: None,
                icon: Some("network-server".to_string()),
                selectable: true,
                source_index: index,
                action: Action::Launch(spec),
                bias: 0,
                frecency_key: None,
                origin: ModeId::Ssh,
                media: None,
            })
        })
        .collect();
    LoadedSsh { entries, warnings }
}

pub fn load_default() -> LoadedSsh {
    let ssh_dir = xdg::home().join(".ssh");
    load_from_files(&ssh_dir.join("config"), &ssh_dir.join("known_hosts"))
}

pub fn known_hosts_path() -> PathBuf {
    xdg::home().join(".ssh").join("known_hosts")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn temp_dir(name: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            crate::test_root().join(format!("foto-ssh-test-{}-{name}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parses_host_aliases_and_skips_wildcards() {
        let config = "# comment\nHost alpha beta\n  HostName alpha.example\n\nHost *.example !bad\n  User me\nHost gamma\n  Port 2222\nHost *\n  ServerAliveInterval 30\n";
        assert_eq!(parse_ssh_config(config), vec!["alpha", "beta", "gamma"]);
    }

    #[test]
    fn parses_known_hosts_and_skips_hashed_entries() {
        let content = "# comment\n\n|1|hashed=|hash=\nserver-a,server-b ssh-ed25519 AAAA\n[server-c]:2222 ssh-rsa BBBB\nserver-d ssh-ed25519 CCCC\n@cert-authority ca.example ssh-rsa DDDD\n";
        assert_eq!(
            parse_known_hosts(content),
            vec!["ca.example", "server-a", "server-b", "server-c", "server-d"]
        );
    }

    #[test]
    fn entries_merge_sources_dedupe_and_launch_terminal_ssh() {
        let dir = temp_dir("load");
        let config = dir.join("config");
        let known = dir.join("known_hosts");
        fs::write(&config, "Host alpha\nHost beta\n").unwrap();
        fs::write(&known, "beta ssh-ed25519 AAAA\ngamma ssh-ed25519 BBBB\n").unwrap();
        let loaded = load_from_files(&config, &known);
        let names: Vec<&str> = loaded
            .entries
            .iter()
            .map(|entry| entry.text.as_str())
            .collect();
        assert_eq!(names, vec!["alpha", "beta", "gamma"]);
        match &loaded.entries[0].action {
            Action::Launch(spec) => {
                assert_eq!(spec.program, "ssh");
                assert_eq!(spec.args, vec!["alpha"]);
                assert!(spec.terminal);
            }
            other => panic!("unexpected action: {other:?}"),
        }
        assert_eq!(loaded.entries[0].origin, ModeId::Ssh);
        // Missing files are not fatal.
        let empty = load_from_files(&dir.join("missing-config"), &dir.join("missing-known"));
        assert!(empty.entries.is_empty());
        assert!(empty.warnings.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }
}
