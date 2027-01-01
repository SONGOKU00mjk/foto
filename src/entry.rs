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
