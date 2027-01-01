//! Command line parsing.
//!
//! Accepts both Fuzzel-style `--long` flags and Rofi-style `-single` flags.
//! Unknown flags are rejected with a clear message.

use crate::entry::SortMode;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Command {
    #[default]
    Launcher,
    Images {
        paths: Vec<PathBuf>,
    },
    Wallpaper {
        paths: Vec<PathBuf>,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Cli {
    pub dmenu: bool,
    pub show: Option<String>,
    pub prompt: Option<String>,
    pub config: Option<PathBuf>,
    pub theme: Option<PathBuf>,
    pub lines: Option<usize>,
    pub width: Option<String>,
    pub anchor: Option<String>,
    pub ignore_case: bool,
    pub multi_select: bool,
    pub index: bool,
    pub password: bool,
    pub only_match: bool,
    /// Fold Unicode variants/diacritics while matching (fuzzy/prefix/exact).
    pub normalize_match: bool,
    pub accept_nth: Option<usize>,
    /// Treat stdin as newline-delimited image paths (`--dmenu --image-preview`).
    pub image_preview: bool,
    /// Sort mode override for image/filebrowser modes.
    pub sort: Option<String>,
    /// `-selected-row N`: 0-based row index into the filtered list.
    pub selected_row: Option<usize>,
    /// `-hover-select`: turn on pointer hover selection (CLI overrides config).
    pub hover_select: bool,
    /// `-auto-select`: select a sole match while the query is non-empty.
    pub auto_select: bool,
    /// `-mesg STR`: message shown in the header.
    pub mesg: Option<String>,
    /// `-select TEXT`: preselect the row whose text equals TEXT.
    pub select: Option<String>,
    /// `-filter TEXT`: initial input query.
    pub filter: Option<String>,
    /// `-placeholder STR`: hint shown in the empty input.
    pub placeholder: Option<String>,
    /// `-counter`: show the matched/total counter in the header.
    pub counter: bool,
    pub command: Command,
    pub help: bool,
    pub version: bool,
    /// Internal: act as the clipboard selection-owner helper (hidden flag).
    pub clipboard_owner: bool,
}

pub const HELP: &str = "\
foto — keyboard-driven Wayland launcher and browser

USAGE:
    foto [OPTIONS]
    foto images [PATH...]
    foto wallpaper [PATH...]
    foto favorites list|add|remove [PATH] [--config <path>]

FAVORITES:
    foto favorites list          Print effective favorites (config [images] favorites
                                 merged with the state overlay), one per line
    foto favorites add <path>    Add PATH to the overlay (re-adds a tombstoned path)
    foto favorites remove <path> Hide PATH with a tombstone
    Run 'foto favorites --help' for details; these commands need no compositor.

MODES:
    --show <mode>, -show <mode>    Open a specific mode: drun, run, dmenu,
                                 images, filebrowser, wallpaper, window, ssh,
                                 combi, script, history
    --dmenu, -dmenu               Run in stdin dmenu mode

    `foto wallpaper PATH` applies PATH directly as the wallpaper when it is the
    only path and is not \"-\" or a directory. Otherwise the wallpaper picker
    opens; a \"-\" path reads paths from stdin.

OPTIONS:
    --prompt <str>, -p <str>, -prompt <str>
                                 Prompt label
    --config <path>, -config <path>
                                 Use a specific config file
    --theme <path>, -theme <path> Use a Rofi .rasi theme
    --lines <n>, -lines <n>       Visible rows
    --width <px|%>, -width <px|%> Width
    --anchor <pos>, -anchor <pos>, --location <pos>, -location <0-8|name>
                                 Anchor position
    --ignore-case, -i             Force case-insensitive matching
    --multi-select, -multi-select Multi-select mode: Ctrl+Space/Shift+Enter/Ctrl+click
                                 mark rows, Shift+click marks a range, Enter applies/opens all
                                 marked rows in row order
    --index, -index, --format i, -format i
                                 Print the selected index
    --password, -password         Mask typed input
    --only-match, -only-match, --no-custom, -no-custom
                                 Only accept an actual matching entry
    --normalize-match, -normalize-match
                                 Fold Unicode variants and diacritics when
                                 matching (fuzzy, prefix, exact); regex is
                                 unaffected
    --accept-nth <n>, -accept-nth <n>
                                 Print the n-th whitespace-separated field
    --image-preview, -image-preview
                                 Treat stdin as image paths and show thumbnails
    --sort <mode>, -sort <mode>   Sort images/files (name, name-desc, newest,
                                 oldest, largest, smallest, random)
    --selected-row <n>, -selected-row <n>
                                 Preselect row n of the filtered list (0-based)
    --hover-select, -hover-select Move the selection with the pointer
    --auto-select, -auto-select   Select the only match when filtering leaves one
    --mesg <str>, -mesg <str>     Message shown in the header
    --select <text>, -select <text>
                                 Preselect the row whose text equals <text>
    --filter <text>, -filter <text>
                                 Start with <text> as the input query
    --placeholder <str>, -placeholder <str>
                                 Hint shown in the empty input
    --counter, -counter           Show the match counter (matched/total)
    -h, --help                    Show this help
    -v, --version                 Show version
";

impl Cli {
    pub fn parse() -> Result<Cli, String> {
        Self::parse_from(std::env::args_os().skip(1))
    }

    pub fn parse_from<I, S>(args: I) -> Result<Cli, String>
    where
        I: IntoIterator<Item = S>,
        S: Into<OsString>,
    {
        let args: Vec<String> = args
            .into_iter()
            .map(|a| a.into().to_string_lossy().into_owned())
            .collect();
        let mut cli = Cli::default();
        let mut positional: Vec<String> = Vec::new();
        let mut i = 0usize;
        while i < args.len() {
            let arg = args[i].clone();
            if arg == "--" {
                positional.extend(args[i + 1..].iter().cloned());
                break;
            }
            if !arg.starts_with('-') || arg == "-" {
                positional.push(arg);
                i += 1;
                continue;
            }

            // Split --flag=value / -flag=value.
            let (flag, inline_value) = match arg.split_once('=') {
                Some((f, v)) => (f.to_string(), Some(v.to_string())),
                None => (arg.clone(), None),
            };

            // Options that take a value.
            let value_flag = matches!(
                flag.as_str(),
                "--config"
                    | "-config"
                    | "--theme"
                    | "-theme"
                    | "--show"
                    | "-show"
                    | "--prompt"
                    | "-p"
                    | "-prompt"
                    | "--lines"
                    | "-lines"
                    | "--width"
                    | "-width"
                    | "--anchor"
                    | "--location"
                    | "-location"
                    | "-anchor"
                    | "--accept-nth"
                    | "-accept-nth"
                    | "--sort"
                    | "-sort"
                    | "--format"
                    | "-format"
                    | "--selected-row"
                    | "-selected-row"
                    | "--mesg"
                    | "-mesg"
                    | "--select"
                    | "-select"
                    | "--filter"
                    | "-filter"
                    | "--placeholder"
                    | "-placeholder"
            );
            if value_flag {
                let value = match inline_value {
                    Some(v) => v,
                    None => {
                        i += 1;
                        if i >= args.len() {
                            return Err(format!("option '{flag}' requires a value"));
                        }
                        args[i].clone()
                    }
                };
                match flag.as_str() {
                    "--config" | "-config" => cli.config = Some(PathBuf::from(value)),
                    "--theme" | "-theme" => cli.theme = Some(PathBuf::from(value)),
                    "--show" | "-show" => cli.show = Some(value),
                    "--prompt" | "-p" | "-prompt" => cli.prompt = Some(value),
                    "--lines" | "-lines" => {
                        let n: usize = value
                            .parse()
                            .map_err(|_| format!("invalid value for '{flag}': {value}"))?;
                        if n == 0 {
                            return Err("option '--lines' must be at least 1".to_string());
                        }
                        cli.lines = Some(n);
                    }
                    "--width" | "-width" => cli.width = Some(value),
                    "--anchor" | "--location" | "-location" | "-anchor" => cli.anchor = Some(value),
                    "--accept-nth" | "-accept-nth" => {
                        let n: usize = value
                            .parse()
                            .map_err(|_| format!("invalid value for '{flag}': {value}"))?;
                        if n == 0 {
                            return Err("option '--accept-nth' must be at least 1".to_string());
                        }
                        cli.accept_nth = Some(n);
                    }
                    "--sort" | "-sort" => {
                        if SortMode::parse(&value).is_none() {
                            return Err(format!("unknown sort mode '{value}'"));
                        }
                        cli.sort = Some(value);
                    }
                    "--format" | "-format" => match value.as_str() {
                        "i" => cli.index = true,
                        "s" => cli.index = false,
                        other => {
                            return Err(format!(
                                "unsupported output format '{other}' (supported: i, s)"
                            ));
                        }
                    },
                    "--selected-row" | "-selected-row" => {
                        let n: usize = value
                            .parse()
                            .map_err(|_| format!("invalid value for '{flag}': {value}"))?;
                        cli.selected_row = Some(n);
                    }
                    "--mesg" | "-mesg" => cli.mesg = Some(value),
                    "--select" | "-select" => cli.select = Some(value),
                    "--filter" | "-filter" => cli.filter = Some(value),
                    "--placeholder" | "-placeholder" => cli.placeholder = Some(value),
                    _ => unreachable!(),
                }
                i += 1;
                continue;
            }

            // Boolean options.
            if inline_value.is_some() {
                return Err(format!("option '{flag}' does not take a value"));
            }
            match flag.as_str() {
                "--dmenu" | "-dmenu" => cli.dmenu = true,
                "--ignore-case" | "-i" => cli.ignore_case = true,
                "--multi-select" | "-multi-select" => cli.multi_select = true,
                "--index" | "-index" => cli.index = true,
                "--password" | "-password" => cli.password = true,
                "--image-preview" | "-image-preview" => cli.image_preview = true,
                "--only-match" | "-only-match" | "-no-custom" | "--no-custom" => {
                    cli.only_match = true;
                }
                "--normalize-match" | "-normalize-match" => cli.normalize_match = true,
                "--hover-select" | "-hover-select" => cli.hover_select = true,
                "--auto-select" | "-auto-select" => cli.auto_select = true,
                "--counter" | "-counter" => cli.counter = true,
                "--help" | "-h" => cli.help = true,
                "--version" | "-v" => cli.version = true,
                "--clipboard-owner" => cli.clipboard_owner = true,
                _ => return Err(format!("unknown option '{flag}'")),
            }
            i += 1;
        }

        if cli.dmenu && cli.show.as_deref().is_some_and(|m| m != "dmenu") {
            return Err("--dmenu cannot be combined with --show for a different mode".to_string());
        }
        if cli.image_preview && cli.show.as_deref().is_some_and(|m| m != "images") {
            return Err(
                "--image-preview cannot be combined with --show for a different mode".to_string(),
            );
        }
        if cli.clipboard_owner {
            let other_args = cli.dmenu
                || cli.show.is_some()
                || cli.prompt.is_some()
                || cli.config.is_some()
                || cli.theme.is_some()
                || cli.lines.is_some()
                || cli.width.is_some()
                || cli.anchor.is_some()
                || cli.ignore_case
                || cli.multi_select
                || cli.index
                || cli.password
                || cli.only_match
                || cli.normalize_match
                || cli.accept_nth.is_some()
                || cli.image_preview
                || cli.sort.is_some()
                || cli.selected_row.is_some()
                || cli.hover_select
                || cli.auto_select
                || cli.mesg.is_some()
                || cli.select.is_some()
                || cli.filter.is_some()
                || cli.placeholder.is_some()
                || cli.counter
                || cli.help
                || cli.version
                || matches!(
                    cli.command,
                    Command::Images { .. } | Command::Wallpaper { .. }
                )
                || !positional.is_empty();
            if other_args {
                return Err("--clipboard-owner cannot be combined with other arguments".to_string());
            }
        }

        if !positional.is_empty() {
            match positional[0].as_str() {
                "images" => {
                    cli.command = Command::Images {
                        paths: positional[1..].iter().map(PathBuf::from).collect(),
                    };
                }
                "wallpaper" => {
                    cli.command = Command::Wallpaper {
                        paths: positional[1..].iter().map(PathBuf::from).collect(),
                    };
                }
                other => {
                    return Err(format!("unexpected argument '{other}'; try --help"));
                }
            }
        }
        Ok(cli)
    }

    /// Effective requested mode, if any.
    pub fn mode(&self) -> Option<&str> {
        if self.image_preview {
            Some("images")
        } else if self.dmenu {
            Some("dmenu")
        } else {
            match &self.command {
                Command::Launcher => self.show.as_deref(),
                Command::Images { .. } => Some("images"),
                Command::Wallpaper { .. } => Some("images"),
            }
        }
    }

    /// Resolve a direct wallpaper target from `foto wallpaper PATH`.
    ///
    /// Returns `Some` only when the command is [`Command::Wallpaper`] with
    /// exactly one path that is neither `-` (stdin) nor a directory. With no
    /// path, multiple paths, a directory, or a conflicting picker mode flag the
    /// wallpaper picker runs instead.
    pub fn wallpaper_direct_path(&self) -> Option<&Path> {
        if self.dmenu || self.image_preview {
            return None;
        }
        let Command::Wallpaper { paths } = &self.command else {
            return None;
        };
        let [path] = paths.as_slice() else {
            return None;
        };
        if path == Path::new("-") || path.is_dir() {
            return None;
        }
        Some(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_to_launcher() {
        let cli = Cli::parse_from(Vec::<String>::new()).unwrap();
        assert_eq!(cli.command, Command::Launcher);
        assert_eq!(cli.mode(), None);
        assert!(!cli.dmenu);
    }

    #[test]
    fn parses_dmenu_flags_both_styles() {
        let cli = Cli::parse_from(
            [
                "--dmenu",
                "-p",
                "Pick",
                "-i",
                "--index",
                "-multi-select",
                "--password",
            ]
            .iter()
            .map(|s| s.to_string()),
        )
        .unwrap();
        assert!(cli.dmenu);
        assert_eq!(cli.prompt.as_deref(), Some("Pick"));
        assert!(cli.ignore_case);
        assert!(cli.index);
        assert!(cli.multi_select);
        assert!(cli.password);
        assert_eq!(cli.mode(), Some("dmenu"));

        let cli =
            Cli::parse_from(["-dmenu", "-format", "i"].iter().map(|s| s.to_string())).unwrap();
        assert!(cli.dmenu);
        assert!(cli.index);
    }

    #[test]
    fn parses_show_and_width_inline() {
        let cli = Cli::parse_from(
            [
                "--show=images",
                "--width=50%",
                "-location",
                "5",
                "--config",
                "/tmp/c.toml",
            ]
            .iter()
            .map(|s| s.to_string()),
        )
        .unwrap();
        assert_eq!(cli.show.as_deref(), Some("images"));
        assert_eq!(cli.width.as_deref(), Some("50%"));
        assert_eq!(cli.anchor.as_deref(), Some("5"));
        assert_eq!(cli.config, Some(PathBuf::from("/tmp/c.toml")));
    }

    #[test]
    fn fuzzel_and_rofi_flag_styles_are_equivalent() {
        let fuzzel = Cli::parse_from(
            [
                "--dmenu",
                "--prompt",
                "Pick",
                "--config",
                "/tmp/c.toml",
                "--theme",
                "/tmp/t.rasi",
                "--lines",
                "5",
                "--width",
                "50%",
                "--anchor",
                "top",
                "--ignore-case",
                "--multi-select",
                "--index",
                "--password",
                "--selected-row",
                "2",
                "--hover-select",
                "--auto-select",
                "--mesg",
                "Hello",
                "--select",
                "beta",
                "--filter",
                "al",
                "--placeholder",
                "type here",
                "--counter",
            ]
            .iter()
            .map(|s| s.to_string()),
        )
        .unwrap();
        let rofi = Cli::parse_from(
            [
                "-dmenu",
                "-p",
                "Pick",
                "-config",
                "/tmp/c.toml",
                "-theme",
                "/tmp/t.rasi",
                "-lines",
                "5",
                "-width",
                "50%",
                "-location",
                "top",
                "-i",
                "-multi-select",
                "-format",
                "i",
                "-index",
                "-password",
                "-selected-row",
                "2",
                "-hover-select",
                "-auto-select",
                "-mesg",
                "Hello",
                "-select",
                "beta",
                "-filter",
                "al",
                "-placeholder",
                "type here",
                "-counter",
            ]
            .iter()
            .map(|s| s.to_string()),
        )
        .unwrap();
        assert_eq!(fuzzel, rofi);
        assert!(rofi.dmenu && rofi.ignore_case && rofi.multi_select);
        assert!(rofi.index && rofi.password);
        assert_eq!(rofi.selected_row, Some(2));
        assert!(rofi.hover_select && rofi.auto_select && rofi.counter);
        assert_eq!(rofi.mesg.as_deref(), Some("Hello"));
        assert_eq!(rofi.select.as_deref(), Some("beta"));
        assert_eq!(rofi.filter.as_deref(), Some("al"));
        assert_eq!(rofi.placeholder.as_deref(), Some("type here"));
        assert_eq!(rofi.prompt.as_deref(), Some("Pick"));
        assert_eq!(rofi.lines, Some(5));
        assert_eq!(rofi.width.as_deref(), Some("50%"));
        assert_eq!(rofi.anchor.as_deref(), Some("top"));

        // `--show` and `--format i` also accept their single-dash forms.
        let show = Cli::parse_from(["-show", "images"].iter().map(|s| s.to_string())).unwrap();
        assert_eq!(show.show.as_deref(), Some("images"));
        let fmt = Cli::parse_from(["--format", "i"].iter().map(|s| s.to_string())).unwrap();
        assert!(fmt.index);
        let fmt_short = Cli::parse_from(["-format=i"].iter().map(|s| s.to_string())).unwrap();
        assert!(fmt_short.index);
    }

    #[test]
    fn conflicting_output_flags_resolve_by_last_one_wins() {
        let off =
            Cli::parse_from(["--index", "-format", "s"].iter().map(|s| s.to_string())).unwrap();
        assert!(!off.index);
        let on =
            Cli::parse_from(["-format", "s", "--index"].iter().map(|s| s.to_string())).unwrap();
        assert!(on.index);
    }

    #[test]
    fn parses_subcommands_and_flags_after_paths() {
        let cli = Cli::parse_from(
            ["images", "/tmp/a.png", "--lines", "4", "/tmp/b"]
                .iter()
                .map(|s| s.to_string()),
        )
        .unwrap();
        assert_eq!(
            cli.command,
            Command::Images {
                paths: vec![PathBuf::from("/tmp/a.png"), PathBuf::from("/tmp/b")]
            }
        );
        assert_eq!(cli.lines, Some(4));
        assert_eq!(cli.mode(), Some("images"));
    }

    #[test]
    fn aliases_and_errors() {
        let cli = Cli::parse_from(
            ["-no-custom", "--accept-nth", "2"]
                .iter()
                .map(|s| s.to_string()),
        )
        .unwrap();
        assert!(cli.only_match);
        assert_eq!(cli.accept_nth, Some(2));

        assert!(Cli::parse_from(["--nope"].iter().map(|s| s.to_string())).is_err());
        assert!(Cli::parse_from(["--width"].iter().map(|s| s.to_string())).is_err());
        assert!(Cli::parse_from(["--lines", "0"].iter().map(|s| s.to_string())).is_err());
        assert!(
            Cli::parse_from(["--dmenu", "--show", "drun"].iter().map(|s| s.to_string())).is_err()
        );
        assert!(Cli::parse_from(["wat"].iter().map(|s| s.to_string())).is_err());
    }

    #[test]
    fn parses_normalize_match_in_both_flag_styles() {
        let off = Cli::parse_from(Vec::<String>::new()).unwrap();
        assert!(!off.normalize_match);
        let rofi = Cli::parse_from(["-normalize-match"].iter().map(|s| s.to_string())).unwrap();
        assert!(rofi.normalize_match);
        let fuzzel = Cli::parse_from(["--normalize-match"].iter().map(|s| s.to_string())).unwrap();
        assert!(fuzzel.normalize_match);
        // Boolean flag: a value is rejected.
        assert!(Cli::parse_from(["--normalize-match=true"].iter().map(|s| s.to_string())).is_err());
        // Documented in HELP.
        assert!(HELP.contains("-normalize-match"));
        assert!(HELP.contains("--normalize-match"));
    }

    #[test]
    fn double_dash_stops_option_parsing() {
        let cli = Cli::parse_from(
            ["images", "--", "--weird-name"]
                .iter()
                .map(|s| s.to_string()),
        )
        .unwrap();
        assert_eq!(
            cli.command,
            Command::Images {
                paths: vec![PathBuf::from("--weird-name")]
            }
        );
    }

    #[test]
    fn parses_parity_flags_in_both_styles() {
        // Defaults: every new flag is off/absent.
        let defaults = Cli::parse_from(Vec::<String>::new()).unwrap();
        assert_eq!(defaults.selected_row, None);
        assert!(!defaults.hover_select);
        assert!(!defaults.auto_select);
        assert_eq!(defaults.mesg, None);
        assert_eq!(defaults.select, None);
        assert_eq!(defaults.filter, None);
        assert_eq!(defaults.placeholder, None);
        assert!(!defaults.counter);

        // Single-dash and double-dash forms produce the same Cli.
        let long = Cli::parse_from(
            [
                "--selected-row=2",
                "--hover-select",
                "--auto-select",
                "--mesg=hi",
                "--select=beta",
                "--filter=al",
                "--placeholder=type",
                "--counter",
            ]
            .map(|s| s.to_string()),
        )
        .unwrap();
        let short = Cli::parse_from(
            [
                "-selected-row=2",
                "-hover-select",
                "-auto-select",
                "-mesg=hi",
                "-select=beta",
                "-filter=al",
                "-placeholder=type",
                "-counter",
            ]
            .map(|s| s.to_string()),
        )
        .unwrap();
        assert_eq!(long, short);
        let spaced = Cli::parse_from(
            [
                "-selected-row",
                "2",
                "-mesg",
                "hi",
                "-select",
                "beta",
                "-filter",
                "al",
                "-placeholder",
                "type",
                "-hover-select",
                "-auto-select",
                "-counter",
            ]
            .map(|s| s.to_string()),
        )
        .unwrap();
        assert_eq!(long, spaced);
        assert_eq!(long.selected_row, Some(2));
        assert!(long.hover_select && long.auto_select && long.counter);
        assert_eq!(long.mesg.as_deref(), Some("hi"));
        assert_eq!(long.select.as_deref(), Some("beta"));
        assert_eq!(long.filter.as_deref(), Some("al"));
        assert_eq!(long.placeholder.as_deref(), Some("type"));

        // Value flags take a following option-shaped value literally.
        let negative = Cli::parse_from(["-mesg", "-x"].map(|s| s.to_string())).unwrap();
        assert_eq!(negative.mesg.as_deref(), Some("-x"));
        let empty = Cli::parse_from(["--filter=", "--mesg="].map(|s| s.to_string())).unwrap();
        assert_eq!(empty.filter.as_deref(), Some(""));
        assert_eq!(empty.mesg.as_deref(), Some(""));
    }

    #[test]
    fn rejects_missing_values_and_bad_numbers() {
        for flag in [
            "--selected-row",
            "-selected-row",
            "--mesg",
            "-mesg",
            "--select",
            "-select",
            "--filter",
            "-filter",
            "--placeholder",
            "-placeholder",
        ] {
            let err = Cli::parse_from([flag].map(|s| s.to_string())).unwrap_err();
            assert_eq!(err, format!("option '{flag}' requires a value"), "{flag}");
        }
        for (flag, value) in [
            ("--selected-row", "abc"),
            ("-selected-row", "-1"),
            ("--selected-row", "1.5"),
            ("-selected-row", ""),
        ] {
            let err = Cli::parse_from([flag, value].map(|s| s.to_string())).unwrap_err();
            assert_eq!(err, format!("invalid value for '{flag}': {value}"));
        }
        for (flag, value) in [
            ("--counter", "true"),
            ("-counter", "1"),
            ("--hover-select", "x"),
            ("-hover-select", "true"),
            ("--auto-select", "x"),
            ("-auto-select", "x"),
        ] {
            let arg = format!("{flag}={value}");
            let err = Cli::parse_from([arg].map(|s| s.to_string())).unwrap_err();
            assert_eq!(err, format!("option '{flag}' does not take a value"));
        }
    }

    #[test]
    fn new_flags_are_documented_in_help() {
        for flag in [
            "selected-row",
            "hover-select",
            "auto-select",
            "mesg",
            "select",
            "filter",
            "placeholder",
            "counter",
        ] {
            assert!(
                HELP.contains(&format!("-{flag}")),
                "HELP is missing -{flag}"
            );
            assert!(
                HELP.contains(&format!("--{flag}")),
                "HELP is missing --{flag}"
            );
        }
    }

    #[test]
    fn docs_compatibility_lists_every_cli_flag() {
        let compat = include_str!("../docs/COMPATIBILITY.md");
        for flag in [
            "selected-row",
            "hover-select",
            "auto-select",
            "mesg",
            "select",
            "filter",
            "placeholder",
            "counter",
        ] {
            assert!(
                compat.contains(&format!("-{flag}")),
                "COMPATIBILITY.md is missing -{flag}"
            );
            assert!(
                compat.contains(&format!("--{flag}")),
                "COMPATIBILITY.md is missing --{flag}"
            );
        }
        for out_of_scope in [
            "-theme-str",
            "-dump-theme",
            "-dump-config",
            "--dmenu0",
            "--with-nth",
            "--no-sort",
        ] {
            assert!(
                compat.contains(out_of_scope),
                "COMPATIBILITY.md is missing out-of-scope flag {out_of_scope}"
            );
        }
    }

    fn wallpaper_temp_root(name: &str) -> PathBuf {
        let root =
            crate::test_root().join(format!("foto-cli-wallpaper-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn parse_wallpaper(args: &[&str]) -> Cli {
        let mut all = vec!["wallpaper"];
        all.extend_from_slice(args);
        Cli::parse_from(all.iter().map(|s| s.to_string())).unwrap()
    }

    #[test]
    fn wallpaper_direct_path_accepts_a_single_file() {
        let root = wallpaper_temp_root("file");
        let image = root.join("picture.png");
        std::fs::write(&image, b"image").unwrap();
        let cli = parse_wallpaper(&[image.to_str().unwrap()]);
        assert_eq!(cli.wallpaper_direct_path(), Some(image.as_path()));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn wallpaper_direct_path_rejects_a_directory() {
        let root = wallpaper_temp_root("dir");
        let cli = parse_wallpaper(&[root.to_str().unwrap()]);
        assert_eq!(cli.wallpaper_direct_path(), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn wallpaper_direct_path_rejects_multiple_or_missing_paths() {
        let root = wallpaper_temp_root("multi");
        let first = root.join("first.png");
        let second = root.join("second.png");
        std::fs::write(&first, b"image").unwrap();
        std::fs::write(&second, b"image").unwrap();
        let multiple = parse_wallpaper(&[first.to_str().unwrap(), second.to_str().unwrap()]);
        assert_eq!(multiple.wallpaper_direct_path(), None);
        let missing = parse_wallpaper(&[]);
        assert_eq!(missing.wallpaper_direct_path(), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn wallpaper_direct_path_rejects_stdin_dash_and_other_commands() {
        let root = wallpaper_temp_root("other");
        let image = root.join("picture.png");
        std::fs::write(&image, b"image").unwrap();
        let via_stdin = parse_wallpaper(&["-"]);
        assert_eq!(via_stdin.wallpaper_direct_path(), None);
        let images =
            Cli::parse_from(["images", image.to_str().unwrap()].map(|s| s.to_string())).unwrap();
        assert_eq!(images.wallpaper_direct_path(), None);
        let launcher = Cli::parse_from(Vec::<String>::new()).unwrap();
        assert_eq!(launcher.wallpaper_direct_path(), None);
        // A conflicting picker mode flag keeps the picker semantics even when
        // a wallpaper subcommand path is also present.
        let dmenu_preview = Cli::parse_from(
            [
                "--dmenu",
                "--image-preview",
                "wallpaper",
                image.to_str().unwrap(),
            ]
            .map(|s| s.to_string()),
        )
        .unwrap();
        assert_eq!(dmenu_preview.wallpaper_direct_path(), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn help_lists_every_mode_and_direct_wallpaper_behavior() {
        for mode in [
            "drun",
            "run",
            "dmenu",
            "images",
            "filebrowser",
            "wallpaper",
            "window",
            "ssh",
            "combi",
            "script",
            "history",
        ] {
            assert!(HELP.contains(mode), "HELP is missing mode '{mode}'");
        }
        assert!(HELP.contains("foto wallpaper PATH"));
        assert!(HELP.contains("applies PATH directly"));
    }

    #[test]
    fn clipboard_owner_is_hidden_and_strict() {
        assert!(!HELP.contains("--clipboard-owner"));
        let cli = Cli::parse_from(["--clipboard-owner"]).unwrap();
        assert!(cli.clipboard_owner);
        assert_eq!(cli.command, Command::Launcher);

        for args in [
            vec!["--clipboard-owner", "--dmenu"],
            vec!["--clipboard-owner", "--show", "history"],
            vec!["--clipboard-owner", "--password"],
            vec!["--clipboard-owner", "images"],
            vec!["--clipboard-owner", "--help"],
            vec!["--clipboard-owner", "extra"],
        ] {
            let err = Cli::parse_from(args.clone()).unwrap_err();
            assert_eq!(
                err, "--clipboard-owner cannot be combined with other arguments",
                "{args:?}"
            );
        }
        let err = Cli::parse_from(["--clipboard-owner=1"]).unwrap_err();
        assert_eq!(err, "option '--clipboard-owner' does not take a value");
        // --show history combined with --dmenu keeps the existing error.
        let err = Cli::parse_from(["--dmenu", "--show", "history"]).unwrap_err();
        assert_eq!(
            err,
            "--dmenu cannot be combined with --show for a different mode"
        );
        let cli = Cli::parse_from(["--show", "history"]).unwrap();
        assert_eq!(cli.mode(), Some("history"));
    }
}

// ---------------------------------------------------------------------------
// `foto favorites` subcommand (v1: list / add / remove)
// ---------------------------------------------------------------------------

/// Parsed `foto favorites` subcommand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FavoritesCommand {
    /// Print effective favorites (config base merged with the overlay).
    List { config: Option<PathBuf> },
    /// Add a path to the overlay (drops a tombstone for it).
    Add { path: PathBuf },
    /// Hide a path with a tombstone (also removes an added path).
    Remove { path: PathBuf },
}

/// Why `foto favorites` did not produce a command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FavoritesCliError {
    /// `--help` / `-h` was requested.
    Help,
    /// Usage error; message goes to stderr (exit code 2).
    Usage(String),
}

pub const FAVORITES_HELP: &str = "\
foto favorites — inspect and edit the favorites overlay

USAGE:
    foto favorites list [--config <path>]
    foto favorites add <path>
    foto favorites remove <path>

    list     Print effective favorites (config [images] favorites merged with the
             overlay at $XDG_STATE_HOME/foto/favorites), one path per line.
    add      Add PATH to the overlay (re-adds a path hidden by a tombstone).
    remove   Hide PATH with a tombstone (also removes an added path).

    --config <path>   Config file used by 'list' only
    -h, --help        Show this help
";

/// Recognize `foto favorites ...` arguments. Returns `None` when the arguments
/// are not a favorites invocation (the caller continues with `Cli::parse_from`).
/// The first argument must be exactly `favorites`; everything else is parsed
/// here so `foto images favorites` keeps treating `favorites` as a path.
pub fn parse_favorites_command<I, S>(args: I) -> Option<Result<FavoritesCommand, FavoritesCliError>>
where
    I: IntoIterator<Item = S>,
    S: Into<OsString>,
{
    let args: Vec<String> = args
        .into_iter()
        .map(|a| a.into().to_string_lossy().into_owned())
        .collect();
    if args.first().map(String::as_str) != Some("favorites") {
        return None;
    }
    let rest = &args[1..];
    if rest.is_empty() {
        return Some(Err(FavoritesCliError::Usage(
            "missing favorites command; expected list, add, or remove".to_string(),
        )));
    }
    if rest.iter().any(|a| a == "--help" || a == "-h") {
        return Some(Err(FavoritesCliError::Help));
    }
    let sub = rest[0].as_str();
    let tail = &rest[1..];
    match sub {
        "list" => {
            let mut config = None;
            let mut i = 0usize;
            while i < tail.len() {
                let arg = &tail[i];
                let (flag, inline) = match arg.split_once('=') {
                    Some((f, v)) => (f.to_string(), Some(v.to_string())),
                    None => (arg.clone(), None),
                };
                match flag.as_str() {
                    "--config" | "-config" => {
                        let value = match inline {
                            Some(v) => v,
                            None => {
                                i += 1;
                                match tail.get(i) {
                                    Some(v) => v.clone(),
                                    None => {
                                        return Some(Err(FavoritesCliError::Usage(
                                            "missing value for '--config'".to_string(),
                                        )));
                                    }
                                }
                            }
                        };
                        config = Some(PathBuf::from(value));
                    }
                    other if other.starts_with('-') && other != "-" => {
                        return Some(Err(FavoritesCliError::Usage(format!(
                            "unknown option '{other}' for 'foto favorites'; try 'foto favorites --help'"
                        ))));
                    }
                    other => {
                        return Some(Err(FavoritesCliError::Usage(format!(
                            "unexpected argument '{other}' for 'foto favorites list'"
                        ))));
                    }
                }
                i += 1;
            }
            Some(Ok(FavoritesCommand::List { config }))
        }
        "add" | "remove" => {
            let label = if sub == "add" { "add" } else { "remove" };
            let mut paths: Vec<&String> = Vec::new();
            let mut started = false;
            for arg in tail {
                if !started && arg == "--" {
                    started = true;
                    continue;
                }
                if !started && arg.starts_with('-') && arg != "-" {
                    return Some(Err(FavoritesCliError::Usage(format!(
                        "unknown option '{arg}' for 'foto favorites'; try 'foto favorites --help'"
                    ))));
                }
                paths.push(arg);
            }
            if paths.is_empty() {
                return Some(Err(FavoritesCliError::Usage(format!(
                    "missing path for 'foto favorites {label}'"
                ))));
            }
            if paths.len() > 1 {
                return Some(Err(FavoritesCliError::Usage(format!(
                    "unexpected argument '{}' for 'foto favorites {label}'",
                    paths[1]
                ))));
            }
            let raw = paths[0];
            match crate::favorites::normalize_cli_path(raw) {
                Ok(path) => Some(Ok(if sub == "add" {
                    FavoritesCommand::Add { path }
                } else {
                    FavoritesCommand::Remove { path }
                })),
                Err(err) => Some(Err(FavoritesCliError::Usage(err))),
            }
        }
        other => Some(Err(FavoritesCliError::Usage(format!(
            "unknown favorites command '{other}'; expected list, add, or remove"
        )))),
    }
}

#[cfg(test)]
mod favorites_cli_tests {
    use super::*;

    fn parse(args: &[&str]) -> Option<Result<FavoritesCommand, FavoritesCliError>> {
        parse_favorites_command(args.iter().map(|s| s.to_string()))
    }

    #[test]
    fn parse_favorites_command_dispatch_gate() {
        // Not a favorites invocation -> generic parser handles it.
        assert!(parse(&[]).is_none());
        assert!(parse(&["images", "favorites"]).is_none());
        assert!(parse(&["--show", "images"]).is_none());
        assert!(parse(&["favorites2"]).is_none());
    }

    #[test]
    fn parse_favorites_command_list() {
        assert_eq!(
            parse(&["favorites", "list"]).unwrap().unwrap(),
            FavoritesCommand::List { config: None }
        );
        assert_eq!(
            parse(&["favorites", "list", "--config", "/tmp/c.toml"])
                .unwrap()
                .unwrap(),
            FavoritesCommand::List {
                config: Some(PathBuf::from("/tmp/c.toml"))
            }
        );
        assert_eq!(
            parse(&["favorites", "list", "--config=/tmp/c.toml"])
                .unwrap()
                .unwrap(),
            FavoritesCommand::List {
                config: Some(PathBuf::from("/tmp/c.toml"))
            }
        );
        assert_eq!(
            parse(&["favorites", "list", "-config", "/tmp/c.toml"])
                .unwrap()
                .unwrap(),
            FavoritesCommand::List {
                config: Some(PathBuf::from("/tmp/c.toml"))
            }
        );
        let err = parse(&["favorites", "list", "--config"])
            .unwrap()
            .unwrap_err();
        assert_eq!(
            err,
            FavoritesCliError::Usage("missing value for '--config'".into())
        );
        let err = parse(&["favorites", "list", "extra"]).unwrap().unwrap_err();
        assert_eq!(
            err,
            FavoritesCliError::Usage(
                "unexpected argument 'extra' for 'foto favorites list'".into()
            )
        );
    }

    #[test]
    fn parse_favorites_command_add_remove() {
        assert_eq!(
            parse(&["favorites", "add", "/tmp/a"]).unwrap().unwrap(),
            FavoritesCommand::Add {
                path: PathBuf::from("/tmp/a")
            }
        );
        assert_eq!(
            parse(&["favorites", "remove", "/tmp/a"]).unwrap().unwrap(),
            FavoritesCommand::Remove {
                path: PathBuf::from("/tmp/a")
            }
        );
        let err = parse(&["favorites", "add"]).unwrap().unwrap_err();
        assert_eq!(
            err,
            FavoritesCliError::Usage("missing path for 'foto favorites add'".into())
        );
        let err = parse(&["favorites", "remove"]).unwrap().unwrap_err();
        assert_eq!(
            err,
            FavoritesCliError::Usage("missing path for 'foto favorites remove'".into())
        );
        let err = parse(&["favorites", "add", "/tmp/a", "/tmp/b"])
            .unwrap()
            .unwrap_err();
        assert_eq!(
            err,
            FavoritesCliError::Usage(
                "unexpected argument '/tmp/b' for 'foto favorites add'".into()
            )
        );
        let err = parse(&["favorites", "add", "--bogus", "x"])
            .unwrap()
            .unwrap_err();
        assert_eq!(
            err,
            FavoritesCliError::Usage(
                "unknown option '--bogus' for 'foto favorites'; try 'foto favorites --help'".into()
            )
        );
    }

    #[test]
    fn parse_favorites_command_help_and_usage_errors() {
        assert_eq!(
            parse(&["favorites"]).unwrap().unwrap_err(),
            FavoritesCliError::Usage(
                "missing favorites command; expected list, add, or remove".into()
            )
        );
        assert_eq!(
            parse(&["favorites", "--help"]).unwrap().unwrap_err(),
            FavoritesCliError::Help
        );
        assert_eq!(
            parse(&["favorites", "-h"]).unwrap().unwrap_err(),
            FavoritesCliError::Help
        );
        assert_eq!(
            parse(&["favorites", "add", "--help"]).unwrap().unwrap_err(),
            FavoritesCliError::Help
        );
        assert_eq!(
            parse(&["favorites", "x"]).unwrap().unwrap_err(),
            FavoritesCliError::Usage(
                "unknown favorites command 'x'; expected list, add, or remove".into()
            )
        );
        assert!(FAVORITES_HELP.contains("foto favorites list [--config <path>]"));
        assert!(FAVORITES_HELP.contains("foto favorites add <path>"));
        assert!(FAVORITES_HELP.contains("foto favorites remove <path>"));
        assert!(HELP.contains("foto favorites list|add|remove"));
    }
}
