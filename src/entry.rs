//! Unified entry and action model shared by all modes.

use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModeId {
    Drun,
    Run,
    Dmenu,
    Images,
    Filebrowser,
    Window,
    Ssh,
    Combi,
    Script,
    History,
}

impl ModeId {
    pub fn as_str(self) -> &'static str {
        match self {
            ModeId::Drun => "drun",
            ModeId::Run => "run",
            ModeId::Dmenu => "dmenu",
            ModeId::Images => "images",
            ModeId::Filebrowser => "filebrowser",
            ModeId::Window => "window",
            ModeId::Ssh => "ssh",
            ModeId::Combi => "combi",
            ModeId::Script => "script",
            ModeId::History => "history",
        }
    }

    pub fn parse(name: &str) -> Option<ModeId> {
        match name {
            "drun" => Some(ModeId::Drun),
            "run" => Some(ModeId::Run),
            "dmenu" => Some(ModeId::Dmenu),
            // "wallpaper" is the images browser with entries bound to the
            // wallpaper action; it is accepted as a CLI/config mode alias.
            "images" | "wallpaper" => Some(ModeId::Images),
            "filebrowser" => Some(ModeId::Filebrowser),
            "window" => Some(ModeId::Window),
            "ssh" => Some(ModeId::Ssh),
            "combi" => Some(ModeId::Combi),
            "script" | "modi" => Some(ModeId::Script),
            "history" => Some(ModeId::History),
            _ => None,
        }
    }

    /// Whether this mode browses media and directories (images/filebrowser).
    pub fn is_browser(self) -> bool {
        matches!(self, ModeId::Images | ModeId::Filebrowser)
    }

    pub fn default_prompt(self) -> &'static str {
        match self {
            ModeId::Drun => "Applications",
            ModeId::Run => "Run",
            ModeId::Dmenu => "",
            ModeId::Images => "Images",
            ModeId::Filebrowser => "Files",
            ModeId::Window => "Windows",
            ModeId::Ssh => "SSH",
            ModeId::Combi => "Search",
            ModeId::Script => "Script",
            ModeId::History => "History",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ModeId;

    #[test]
    fn parse_accepts_wallpaper_as_images_alias() {
        assert_eq!(ModeId::parse("wallpaper"), Some(ModeId::Images));
        assert_eq!(ModeId::parse("images"), Some(ModeId::Images));
        assert_eq!(ModeId::parse("unknown"), None);
    }

    #[test]
    fn is_browser_only_true_for_media_browsers() {
        assert!(ModeId::Images.is_browser());
        assert!(ModeId::Filebrowser.is_browser());
        for mode in [
            ModeId::Drun,
            ModeId::Run,
            ModeId::Dmenu,
            ModeId::Window,
            ModeId::Ssh,
            ModeId::Combi,
            ModeId::Script,
            ModeId::History,
        ] {
            assert!(!mode.is_browser(), "{mode:?}");
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandSpec {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub terminal: bool,
}

impl CommandSpec {
    pub fn new(tokens: &[String], cwd: Option<PathBuf>, terminal: bool) -> Option<Self> {
        let (program, args) = tokens.split_first()?;
        if program.is_empty() {
            return None;
        }
        Some(CommandSpec {
            program: program.clone(),
            args: args.to_vec(),
            cwd,
            terminal,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Launch(CommandSpec),
    /// Open a directory in the image/file browser.
    OpenDirectory(PathBuf),
    /// Apply the configured wallpaper action to this image.
    Wallpaper(PathBuf),
    /// Activate a foreign-toplevel window identified by this runtime key.
    Window(String),
    /// Accept the entry's text (dmenu and other text-output modes).
    Dmenu,
    None,
}

/// File metadata carried by image/file browser entries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaInfo {
    pub path: PathBuf,
    pub is_dir: bool,
    pub file_size: u64,
    pub modified_secs: Option<u64>,
    pub format: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// Stable random ordering key (assigned once when entries are loaded).
    pub random_rank: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortMode {
    Name,
    NameDesc,
    Newest,
    Oldest,
    Largest,
    Smallest,
    Random,
}

impl SortMode {
    pub fn parse(input: &str) -> Option<Self> {
        match input.trim().to_ascii_lowercase().as_str() {
            "name" | "name-asc" | "name-a-z" => Some(SortMode::Name),
            "name-desc" | "name-z-a" => Some(SortMode::NameDesc),
            "newest" | "modified" | "modified-newest" | "date" => Some(SortMode::Newest),
            "oldest" | "modified-oldest" => Some(SortMode::Oldest),
            "largest" | "size" | "size-largest" => Some(SortMode::Largest),
            "smallest" | "size-smallest" => Some(SortMode::Smallest),
            "random" | "shuffle" => Some(SortMode::Random),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            SortMode::Name => "name",
            SortMode::NameDesc => "name-desc",
            SortMode::Newest => "newest",
            SortMode::Oldest => "oldest",
            SortMode::Largest => "largest",
            SortMode::Smallest => "smallest",
            SortMode::Random => "random",
        }
    }

    pub fn next(self) -> Self {
        match self {
            SortMode::Name => SortMode::NameDesc,
            SortMode::NameDesc => SortMode::Newest,
            SortMode::Newest => SortMode::Oldest,
            SortMode::Oldest => SortMode::Largest,
            SortMode::Largest => SortMode::Smallest,
            SortMode::Smallest => SortMode::Random,
            SortMode::Random => SortMode::Name,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub text: String,
    /// Extra searchable text which is not highlighted (meta, keywords, ...).
    pub extra: Option<String>,
    /// Hidden data passed back to callers/scripts (dmenu `\0info\x1f`).
    pub info: Option<String>,
    pub icon: Option<String>,
    pub selectable: bool,
    /// Index in the source list (used by `--index`).
    pub source_index: usize,
    pub action: Action,
    /// Ranking bias applied on top of match scores (frecency).
    pub bias: i32,
    pub frecency_key: Option<String>,
    pub origin: ModeId,
    pub media: Option<MediaInfo>,
}

impl Entry {
    pub fn simple(text: impl Into<String>, origin: ModeId) -> Self {
        Entry {
            text: text.into(),
            extra: None,
            info: None,
            icon: None,
            selectable: true,
            source_index: 0,
            action: Action::None,
            bias: 0,
            frecency_key: None,
            origin,
            media: None,
        }
    }
}

/// Format Unix seconds as UTC `YYYY-MM-DD HH:MM` (pure, no libc).
///
/// Uses Howard Hinnant's civil-from-days algorithm, so it is testable and
/// serves as the fallback when `localtime_r` fails.
pub fn format_timestamp_utc(unix_secs: i64) -> String {
    let secs = unix_secs;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = rem / 3_600;
    let minute = (rem % 3_600) / 60;
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        year, month, day, hour, minute
    )
}

/// Format Unix seconds as local `YYYY-MM-DD HH:MM`.
///
/// Uses `libc::localtime_r` (reentrant) and falls back to
/// [`format_timestamp_utc`] when the conversion fails or yields an
/// out-of-range year.
pub fn format_timestamp_local(unix_secs: i64) -> String {
    let secs = unix_secs.clamp(i64::MIN / 2, i64::MAX / 2) as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: localtime_r is reentrant, writes only into the stack `tm`
    // passed in, and we check the returned pointer before reading `tm`;
    // no allocation.
    let result = unsafe { libc::localtime_r(&secs, &mut tm) };
    if result.is_null() {
        return format_timestamp_utc(unix_secs);
    }
    let year = i64::from(tm.tm_year) + 1900;
    if !(0..=9999).contains(&year) {
        return format_timestamp_utc(unix_secs);
    }
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        year,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min
    )
}

/// Days since 1970-01-01 -> (year, month, day). Hinnant civil-from-days.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

#[cfg(test)]
mod timestamp_tests {
    use super::{format_timestamp_local, format_timestamp_utc};

    #[test]
    fn timestamp_utc_known_dates() {
        assert_eq!(format_timestamp_utc(0), "1970-01-01 00:00");
        assert_eq!(format_timestamp_utc(951_782_400), "2000-02-29 00:00");
        assert_eq!(format_timestamp_utc(1_704_067_199), "2023-12-31 23:59");
        assert_eq!(format_timestamp_utc(-1), "1969-12-31 23:59");
        assert_eq!(format_timestamp_utc(1_709_164_800), "2024-02-29 00:00");
        assert_eq!(format_timestamp_utc(1_735_689_599), "2024-12-31 23:59");
    }

    #[test]
    fn timestamp_local_matches_utc_when_utc_env() {
        // Shape is always YYYY-MM-DD HH:MM; exact local time depends on TZ, so
        // only shape is asserted here (UTC oracle is format_timestamp_utc).
        let text = format_timestamp_local(1_704_067_199);
        assert_eq!(text.len(), 16, "{text}");
        let bytes = text.as_bytes();
        assert_eq!(bytes[4], b'-');
        assert_eq!(bytes[7], b'-');
        assert_eq!(bytes[10], b' ');
        assert_eq!(bytes[13], b':');
        assert_eq!(text.bytes().filter(|b| b.is_ascii_digit()).count(), 12);
        assert_eq!(format_timestamp_local(0).len(), 16);
    }
}
