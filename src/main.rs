//! `foto` entry point.

use foto::app::{App, DmenuItem, Selection, Settings};
use foto::cli::{self, Cli};
use foto::config::{self, Config, Layout, MouseConfig};
use foto::dmenu::{self, DmenuBatch};
use foto::drun;
use foto::entry::{Entry, ModeId, SortMode};
use foto::exec;
use foto::favorites::{self, FavoritesOverlay};
use foto::frecency::Frecency;
use foto::history::{self, History, HistoryMode};
use foto::matcher::CaseMode;
use foto::media::cache::ThumbCache;
use foto::media::scheduler::{ThumbResult, ThumbScheduler};
use foto::media::sources;
use foto::run as run_mode;
use foto::ssh as ssh_mode;
use foto::ui::ImageLayout;
use foto::wallpaper;
use foto::wayland::{self, MediaSetup, WindowOutcome};
use foto::xdg;
use std::collections::{BTreeMap, HashMap};
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

fn main() -> ExitCode {
    match run() {
        Ok(code) => code,
        Err(err) => {
            eprintln!("foto: {err}");
            ExitCode::from(1)
        }
    }
}

fn run() -> Result<ExitCode, String> {
    // `foto favorites ...` is a standalone, compositor-free subcommand:
    // dispatch it before the generic CLI parser, config loading and mode
    // resolution so it works without a Wayland session.
    if let Some(parsed) = cli::parse_favorites_command(std::env::args_os().skip(1)) {
        return match parsed {
            Ok(cmd) => favorites_cli(cmd),
            Err(cli::FavoritesCliError::Help) => {
                print!("{}", cli::FAVORITES_HELP);
                Ok(ExitCode::SUCCESS)
            }
            Err(cli::FavoritesCliError::Usage(msg)) => {
                eprintln!("foto: {msg}");
                eprintln!("try 'foto favorites --help'");
                Ok(ExitCode::from(2))
            }
        };
    }
    let cli = Cli::parse()?;
    if cli.help {
        print!("{}", cli::HELP);
        return Ok(ExitCode::SUCCESS);
    }
    if cli.version {
        println!("foto {}", env!("CARGO_PKG_VERSION"));
        return Ok(ExitCode::SUCCESS);
    }
    if cli.clipboard_owner {
        return foto::clipboard::run_owner();
    }
    #[cfg(feature = "rasi")]
    let mut config = Config::load(cli.config.as_deref())?;
    #[cfg(not(feature = "rasi"))]
    let config = Config::load(cli.config.as_deref())?;
    let theme_path = cli.theme.clone().or_else(|| config.theme_rasi.clone());
    if let Some(path) = theme_path {
        #[cfg(feature = "rasi")]
        {
            let loaded = foto::rasi::load_theme(&path)
                .map_err(|err| format!("theme {}: {err}", path.display()))?;
            for warning in &loaded.theme.warnings {
                eprintln!("foto: theme: {warning}");
            }
            config.apply_rasi_theme(&loaded.theme)?;
            if std::env::var_os("FOTO_DEBUG_TIMING").is_some() {
                eprintln!(
                    "theme {}: cache_hit={} parsed={} cache={}",
                    path.display(),
                    loaded.cache_hit,
                    loaded.parsed,
                    loaded.cache_path.display()
                );
            }
        }
        #[cfg(not(feature = "rasi"))]
        {
            let _ = &path;
            return Err(
                "Rofi .rasi themes require building foto with the 'rasi' feature".to_string(),
            );
        }
    }
    // `foto wallpaper PATH` with a single concrete file applies it directly
    // without opening the picker; config, theme and [wallpaper] still apply.
    if let Some(path) = cli.wallpaper_direct_path() {
        wallpaper::apply(&config.wallpaper, path, config.wallpaper.output.as_deref())
            .map_err(|err| format!("wallpaper action failed: {err}"))?;
        return Ok(ExitCode::SUCCESS);
    }
    let mode = resolve_mode(cli.mode(), config.default_mode)?;
    ensure_history_enabled(mode, &config)?;
    match mode {
        ModeId::Dmenu => run_dmenu(&cli, config),
        other => run_session(&cli, config, other),
    }
}

/// Run `foto favorites list|add|remove` without a compositor.
fn favorites_cli(cmd: cli::FavoritesCommand) -> Result<ExitCode, String> {
    let overlay_path = favorites::default_path();
    match cmd {
        cli::FavoritesCommand::List { config } => {
            let config = Config::load(config.as_deref())?;
            let overlay = FavoritesOverlay::load_strict(&overlay_path)?;
            let effective = favorites::merge(&config.images.favorites, &overlay);
            let stdout = io::stdout();
            let mut out = io::BufWriter::new(stdout.lock());
            for path in &effective {
                writeln!(out, "{}", path.to_string_lossy())
                    .map_err(|err| format!("cannot write favorites: {err}"))?;
            }
            out.flush()
                .map_err(|err| format!("cannot flush favorites: {err}"))?;
            Ok(ExitCode::SUCCESS)
        }
        cli::FavoritesCommand::Add { path } => {
            let mut overlay = FavoritesOverlay::load_strict(&overlay_path)?;
            if overlay.add(&path) {
                overlay.save(&overlay_path).map_err(|err| {
                    format!(
                        "cannot write favorites overlay {}: {err}",
                        overlay_path.display()
                    )
                })?;
            }
            Ok(ExitCode::SUCCESS)
        }
        cli::FavoritesCommand::Remove { path } => {
            let mut overlay = FavoritesOverlay::load_strict(&overlay_path)?;
            if overlay.remove(&path) {
                overlay.save(&overlay_path).map_err(|err| {
                    format!(
                        "cannot write favorites overlay {}: {err}",
                        overlay_path.display()
                    )
                })?;
            }
            Ok(ExitCode::SUCCESS)
        }
    }
}

/// Persist a pending favorites-overlay change after the window has closed
/// (the tick normally saves first; this covers accept/cancel races).
fn persist_favorites_if_dirty(app: &mut App) {
    if app.take_favorites_dirty() {
        let (_, overlay) = app.favorites_snapshot();
        if let Err(err) = overlay.save(&favorites::default_path()) {
            eprintln!("foto: favorites: {err}");
        }
    }
}

/// Resolve the requested mode: an explicit CLI mode wins over
/// `general.default_mode`. `wallpaper` is accepted as an alias for `images`.
fn resolve_mode(requested: Option<&str>, default_mode: ModeId) -> Result<ModeId, String> {
    match requested {
        Some(name) => ModeId::parse(name).ok_or_else(|| {
            format!(
                "unknown mode '{name}' (available: drun, run, dmenu, images, filebrowser, wallpaper, window, ssh, combi, script, history)"
            )
        }),
        None => Ok(default_mode),
    }
}

/// History is a regular mode, but `[history] enabled = false` hides it with a
/// clear error instead of "unknown mode".
fn ensure_history_enabled(mode: ModeId, config: &Config) -> Result<(), String> {
    if mode == ModeId::History && !config.history.enabled {
        return Err("history mode is disabled ([history] enabled = false)".to_string());
    }
    Ok(())
}

fn prepare_layout(config: &Config, mode: &str, cli: &Cli) -> Result<Layout, String> {
    let mut layout = config.layout_for(mode)?;
    layout.apply_cli(cli)?;
    config::ensure_chrome_direction_supported(&layout, config::locale_from_env().as_deref())?;
    Ok(layout)
}

fn build_settings(config: &Config, cli: &Cli, layout: &Layout, prompt: String) -> Settings {
    let mouse = MouseConfig {
        hover_select: config.mouse.hover_select || cli.hover_select,
        ..config.mouse
    };
    Settings {
        matcher_mode: config.matching_mode,
        case_mode: if cli.ignore_case {
            CaseMode::Insensitive
        } else {
            config.case_mode
        },
        normalize_match: cli.normalize_match,
        keymap: config.keymap.clone(),
        multi_select: cli.multi_select,
        only_match: cli.only_match,
        password: cli.password,
        index_output: cli.index,
        accept_nth: cli.accept_nth,
        viewport_rows: layout.lines.max(1),
        prompt,
        mouse,
        initial_filter: cli.filter.clone().unwrap_or_default(),
        selected_row: cli.selected_row,
        select_text: cli.select.clone(),
        auto_select: cli.auto_select,
        mesg: cli.mesg.clone().filter(|s| !s.is_empty()),
        placeholder: cli.placeholder.clone().filter(|s| !s.is_empty()),
        show_counter: cli.counter,
    }
}

struct ModeInstance {
    app: App,
    layout: Layout,
    current_dir: Option<PathBuf>,
}

/// Truncate one sub-mode's loaded entries to its configured cap (0 = unlimited).
fn apply_combi_cap(entries: &mut Vec<Entry>, caps: &BTreeMap<String, usize>, mode: ModeId) {
    if let Some(&cap) = caps.get(mode.as_str()) {
        if cap > 0 {
            entries.truncate(cap);
        }
    }
}

fn sort_mode(cli: &Cli, config: &Config) -> SortMode {
    cli.sort
        .as_deref()
        .and_then(SortMode::parse)
        .unwrap_or(config.images.sort)
}

fn filebrowser_prompt(layout: &Layout, dir: Option<&std::path::Path>) -> String {
    layout.prompt.clone().unwrap_or_else(|| match dir {
        Some(dir) => format!("Files  {}", display_path(dir)),
        None => ModeId::Filebrowser.default_prompt().to_string(),
    })
}

fn load_mode_entries(
    mode: ModeId,
    cli: &Cli,
    config: &Config,
    seed: u64,
    frecency: &Frecency,
) -> Result<(Vec<Entry>, Option<PathBuf>), String> {
    match mode {
        ModeId::Drun => {
            let loaded = drun::load_default(frecency);
            for warning in &loaded.warnings {
                eprintln!("foto: {warning}");
            }
            Ok((loaded.entries, None))
        }
        ModeId::Run => {
            let loaded = run_mode::load_default();
            for warning in &loaded.warnings {
                eprintln!("foto: {warning}");
            }
            Ok((loaded.entries, None))
        }
        ModeId::Ssh => {
            let loaded = ssh_mode::load_default();
            for warning in &loaded.warnings {
                eprintln!("foto: {warning}");
            }
            Ok((loaded.entries, None))
        }
        mode if mode.is_browser() => initial_media_entries(mode, cli, config, seed),
        ModeId::Window => Ok((Vec::new(), None)),
        ModeId::Script => {
            if config.script.command.is_none() {
                return Err(
                    "script mode requires [script] command = \"...\" in the configuration"
                        .to_string(),
                );
            }
            Ok((Vec::new(), None))
        }
        ModeId::Combi => {
            let mut entries = Vec::new();
            for sub_mode in &config.combi.modes {
                match load_mode_entries(*sub_mode, cli, config, seed, frecency) {
                    Ok((mut sub_entries, _)) => {
                        apply_combi_cap(&mut sub_entries, &config.combi.caps, *sub_mode);
                        entries.append(&mut sub_entries);
                    }
                    Err(err) => {
                        eprintln!("foto: warning: combi mode '{}': {err}", sub_mode.as_str())
                    }
                }
            }
            Ok((entries, None))
        }
        ModeId::History => {
            let history = History::load(xdg::history_path(), config.history.max_entries);
            Ok((history::mode_entries(&history), None))
        }
        other => Err(format!("mode '{}' is not implemented yet", other.as_str())),
    }
}

#[allow(clippy::too_many_arguments)]
fn build_mode_instance(
    mode: ModeId,
    cli: &Cli,
    config: &Config,
    seed: u64,
    frecency: &Frecency,
    history: &History,
    start_dir: Option<PathBuf>,
    overlay: &FavoritesOverlay,
) -> Result<ModeInstance, String> {
    let layout = prepare_layout(config, mode.as_str(), cli)?;
    let (mut entries, current_dir, prompt) = match mode {
        ModeId::Filebrowser => {
            let (entries, dir) = match start_dir {
                Some(dir) => {
                    let entries = sources::list_directory(&dir, seed, true)?;
                    (entries, Some(dir))
                }
                None => initial_media_entries(mode, cli, config, seed)?,
            };
            let prompt = filebrowser_prompt(&layout, dir.as_deref());
            (entries, dir, prompt)
        }
        ModeId::Combi => {
            let (entries, dir) = load_mode_entries(mode, cli, config, seed, frecency)?;
            let prompt = layout
                .prompt
                .clone()
                .unwrap_or_else(|| mode.default_prompt().to_string());
            (entries, dir, prompt)
        }
        _ => {
            let (entries, dir) = load_mode_entries(mode, cli, config, seed, frecency)?;
            let prompt = if mode == ModeId::Script {
                config
                    .script
                    .prompt
                    .clone()
                    .or_else(|| layout.prompt.clone())
                    .unwrap_or_else(|| mode.default_prompt().to_string())
            } else {
                layout
                    .prompt
                    .clone()
                    .unwrap_or_else(|| mode.default_prompt().to_string())
            };
            (entries, dir, prompt)
        }
    };
    if config.history.enabled && config.history.recents {
        history::apply_recents(&mut entries, history, mode);
    }
    let settings = build_settings(config, cli, &layout, prompt);
    let mut app = App::new(mode, entries, settings);
    app.set_chrome_rtl(layout.chrome_direction().is_rtl());
    if mode.is_browser() {
        app.set_sort(Some(sort_mode(cli, config)));
    }
    app.set_current_dir(current_dir.clone());
    // `config.images.favorites` is the effective base (startup overlay merged
    // in run_session); apply the live overlay so cached/new apps keep the
    // tombstone/additions and save the full overlay later.
    app.set_favorites(config.images.favorites.clone());
    app.apply_favorites_overlay(overlay.clone());
    app.set_slideshow_interval(config.images.slideshow_interval);
    if mode == ModeId::Combi {
        app.set_mode_badges(config.combi.badges);
    }
    if mode == ModeId::Script {
        app.set_script_command(config.script.command.clone());
    }
    if mode == ModeId::Window {
        app.set_show_app_id_badges(true);
    }
    Ok(ModeInstance {
        app,
        layout,
        current_dir,
    })
}

/// Everything an accept needs to run and record input history.
struct AcceptContext<'a> {
    cli: &'a Cli,
    config: &'a Config,
    history: &'a mut History,
    app: &'a App,
    accepted_mode: ModeId,
}

fn handle_session_selection(
    selection: Selection,
    exit_code: i32,
    frecency: &mut Frecency,
    ctx: &mut AcceptContext<'_>,
) -> Result<ExitCode, String> {
    match selection {
        Selection::Launch { spec, frecency_key } => {
            if let Some(key) = frecency_key {
                frecency.record_launch(&key);
                if let Err(err) = frecency.save() {
                    eprintln!("foto: warning: cannot save frecency state: {err}");
                }
            }
            exec::launch(&spec, &ctx.config.terminal)
                .map_err(|err| format!("failed to launch '{}': {err}", spec.program))?;
            record_history(ctx.history, ctx.app, ctx.accepted_mode, ctx.cli, ctx.config);
            Ok(ExitCode::SUCCESS)
        }
        Selection::Wallpaper { path, output } => {
            wallpaper::apply(&ctx.config.wallpaper, &path, output.as_deref())
                .map_err(|err| format!("wallpaper action failed: {err}"))?;
            record_history(ctx.history, ctx.app, ctx.accepted_mode, ctx.cli, ctx.config);
            Ok(ExitCode::SUCCESS)
        }
        Selection::Window(_) => {
            record_history(ctx.history, ctx.app, ctx.accepted_mode, ctx.cli, ctx.config);
            Ok(ExitCode::SUCCESS)
        }
        Selection::Dmenu(items) => {
            write_dmenu_output(&items, ctx.cli.index, ctx.cli.accept_nth)?;
            record_history(ctx.history, ctx.app, ctx.accepted_mode, ctx.cli, ctx.config);
            Ok(ExitCode::from((exit_code & 0xff) as u8))
        }
        Selection::Batch(items) => {
            // Q3: attempt every item; a failing launch/apply does not stop the
            // rest of the batch, and the first error is reported at the end.
            let mut first_error: Option<String> = None;
            let mut dmenu_items: Vec<DmenuItem> = Vec::new();
            for item in items {
                match item {
                    Selection::Dmenu(rows) => dmenu_items.extend(rows),
                    Selection::Launch { spec, frecency_key } => {
                        if let Some(key) = frecency_key {
                            frecency.record_launch(&key);
                            if let Err(err) = frecency.save() {
                                eprintln!("foto: warning: cannot save frecency state: {err}");
                            }
                        }
                        if let Err(err) = exec::launch(&spec, &ctx.config.terminal) {
                            first_error.get_or_insert_with(|| {
                                format!("failed to launch '{}': {err}", spec.program)
                            });
                        }
                    }
                    Selection::Wallpaper { path, output } => {
                        if let Err(err) =
                            wallpaper::apply(&ctx.config.wallpaper, &path, output.as_deref())
                        {
                            first_error
                                .get_or_insert_with(|| format!("wallpaper action failed: {err}"));
                        }
                    }
                    // Window activation already ran in `finish`; nothing to do
                    // in the main process. Nested batches are not produced.
                    Selection::Window(_) | Selection::Batch(_) => {}
                }
            }
            record_history(ctx.history, ctx.app, ctx.accepted_mode, ctx.cli, ctx.config);
            if let Some(err) = first_error {
                return Err(err);
            }
            if !dmenu_items.is_empty() {
                write_dmenu_output(&dmenu_items, ctx.cli.index, ctx.cli.accept_nth)?;
            }
            Ok(ExitCode::from((exit_code & 0xff) as u8))
        }
    }
}

/// Record the accepted payload lines in the history file. Skips password runs,
/// disabled history, and modes with no history tag; a save failure is a warning.
fn record_history(
    history: &mut History,
    app: &App,
    accepted_mode: ModeId,
    cli: &Cli,
    config: &Config,
) {
    if cli.password || !config.history.enabled {
        return;
    }
    let Some(tag) = HistoryMode::for_mode(accepted_mode) else {
        return;
    };
    let Some((_, lines)) = foto::clipboard::payload_lines(app, None) else {
        return;
    };
    let mut changed = false;
    for line in lines {
        if !line.is_empty() {
            changed |= history.record(&line, tag);
        }
    }
    if changed {
        if let Err(err) = history.save() {
            eprintln!("foto: warning: cannot save history: {err}");
        }
    }
}

fn run_session(cli: &Cli, mut config: Config, initial_mode: ModeId) -> Result<ExitCode, String> {
    let seed = current_seed();
    // Load the favorites overlay once. The effective favorites become the
    // config base used by initial media entries, favorite-1..9 and the App;
    // the overlay itself is applied to every App so removals survive.
    let (startup_overlay, overlay_warning) = FavoritesOverlay::load(&favorites::default_path());
    if let Some(warning) = overlay_warning {
        eprintln!("foto: {warning}");
    }
    config.images.favorites = favorites::merge(&config.images.favorites, &startup_overlay);
    let mut session_overlay = startup_overlay;
    let mut frecency = Frecency::load(xdg::frecency_path());
    let mut history = if config.history.enabled {
        History::load(xdg::history_path(), config.history.max_entries)
    } else {
        History::empty()
    };
    let switchable = !cli.dmenu
        && !cli.image_preview
        && !matches!(
            cli.command,
            foto::cli::Command::Images { .. } | foto::cli::Command::Wallpaper { .. }
        )
        && initial_mode != ModeId::Dmenu;
    let mut modes: Vec<ModeId> = if switchable {
        let mut list = config.mode_order.clone();
        // Dmenu is a one-shot stdin pipe and stays outside the Tab cycle.
        list.retain(|mode| *mode != ModeId::Dmenu);
        if !config.history.enabled {
            list.retain(|mode| *mode != ModeId::History);
        }
        if !list.contains(&initial_mode) {
            list.insert(0, initial_mode);
        }
        list
    } else {
        vec![initial_mode]
    };
    if modes.is_empty() {
        modes.push(initial_mode);
    }
    let mut index = modes
        .iter()
        .position(|mode| *mode == initial_mode)
        .unwrap_or(0);
    let mut current_mode = initial_mode;
    let mut current = build_mode_instance(
        current_mode,
        cli,
        &config,
        seed,
        &frecency,
        &history,
        None,
        &session_overlay,
    )?;
    let mut cached: HashMap<ModeId, ModeInstance> = HashMap::new();

    loop {
        let cycle = modes.len() > 1;
        current.app.set_cycle_modes(cycle);
        current
            .app
            .set_custom_actions(config.custom_actions.clone());
        current.app.apply_favorites_overlay(session_overlay.clone());
        current.app.set_favorites(config.images.favorites.clone());
        current.app.set_wallpaper_config(config.wallpaper.clone());
        if config.mode_switcher && cycle {
            let tabs = modes
                .iter()
                .map(|mode| mode.as_str().to_string())
                .collect::<Vec<_>>();
            let tab_index = modes
                .iter()
                .position(|mode| *mode == current_mode)
                .unwrap_or(0);
            current.app.set_mode_tabs(tabs, tab_index);
        } else {
            current.app.set_mode_tabs(Vec::new(), 0);
        }
        let layout = current.layout.clone();
        let setup = media_setup(&config);
        let image_layout = media_layout(&config);
        let (outcome, app) = wayland::run_window(
            current.app,
            layout,
            config.colors,
            None,
            image_layout,
            Some(setup),
        )?;
        current.app = app;
        persist_favorites_if_dirty(&mut current.app);
        session_overlay = current.app.favorites_snapshot().1;
        match outcome {
            WindowOutcome::Accept {
                selection,
                exit_code,
            } => {
                let mut ctx = AcceptContext {
                    cli,
                    config: &config,
                    history: &mut history,
                    app: &current.app,
                    accepted_mode: current_mode,
                };
                return handle_session_selection(selection, exit_code, &mut frecency, &mut ctx);
            }
            WindowOutcome::Cancelled => {
                return Ok(if current_mode == ModeId::Dmenu {
                    ExitCode::from(1)
                } else {
                    ExitCode::SUCCESS
                });
            }
            WindowOutcome::Navigate(path) => match current_mode {
                ModeId::Filebrowser => {
                    let entries = sources::list_directory(&path, seed, true)?;
                    let prompt = filebrowser_prompt(&current.layout, Some(&path));
                    current.current_dir = Some(path);
                    current
                        .app
                        .replace_mode(ModeId::Filebrowser, entries, prompt);
                    current.app.set_current_dir(current.current_dir.clone());
                    // Navigating starts a fresh view; drop the old filter.
                    current.app.clear_input();
                }
                ModeId::Combi => {
                    // A directory entry from a combined filebrowser switches
                    // to the filebrowser at that directory. Marks do not
                    // survive a mode switch, so drop them before caching.
                    current.app.clear_marks();
                    cached.insert(current_mode, current);
                    let target = ModeId::Filebrowser;
                    let existing = cached.remove(&target);
                    current_mode = target;
                    current = match existing {
                        Some(mut instance) => {
                            let entries = sources::list_directory(&path, seed, true)?;
                            let prompt = filebrowser_prompt(&instance.layout, Some(&path));
                            instance.current_dir = Some(path);
                            instance
                                .app
                                .replace_mode(ModeId::Filebrowser, entries, prompt);
                            instance.app.set_current_dir(instance.current_dir.clone());
                            instance
                        }
                        None => build_mode_instance(
                            target,
                            cli,
                            &config,
                            seed,
                            &frecency,
                            &history,
                            Some(path),
                            &session_overlay,
                        )?,
                    };
                    // Navigating starts a fresh view; drop the old filter.
                    current.app.clear_input();
                    if !modes.contains(&target) {
                        modes.push(target);
                    }
                    index = modes.iter().position(|mode| *mode == target).unwrap_or(0);
                }
                _ => {
                    let entries = sources::load_images(
                        &[path],
                        config.images.recursive,
                        config.images.max_depth,
                        seed,
                    );
                    let prompt = current
                        .layout
                        .prompt
                        .clone()
                        .unwrap_or_else(|| ModeId::Images.default_prompt().to_string());
                    current.app.replace_mode(ModeId::Images, entries, prompt);
                    current.app.set_sort(Some(sort_mode(cli, &config)));
                    current.app.set_current_dir(None);
                    current.current_dir = None;
                    // Navigating starts a fresh view; drop the old filter.
                    current.app.clear_input();
                }
            },
            WindowOutcome::SwitchMode { forward } => {
                current.app.clear_marks();
                cached.insert(current_mode, current);
                let next = if forward {
                    (index + 1) % modes.len()
                } else {
                    (index + modes.len() - 1) % modes.len()
                };
                index = next;
                current_mode = modes[index];
                current = match cached.remove(&current_mode) {
                    Some(instance) => instance,
                    None => build_mode_instance(
                        current_mode,
                        cli,
                        &config,
                        seed,
                        &frecency,
                        &history,
                        None,
                        &session_overlay,
                    )?,
                };
            }
            WindowOutcome::SwitchModeIndex(target) => {
                // Tab clicks request a specific mode; clamp defensively and
                // treat a click on the active tab as a no-op.
                let target = target.min(modes.len().saturating_sub(1));
                if target != index {
                    current.app.clear_marks();
                    cached.insert(current_mode, current);
                    index = target;
                    current_mode = modes[index];
                    current = match cached.remove(&current_mode) {
                        Some(instance) => instance,
                        None => build_mode_instance(
                            current_mode,
                            cli,
                            &config,
                            seed,
                            &frecency,
                            &history,
                            None,
                            &session_overlay,
                        )?,
                    };
                }
            }
        }
    }
}

fn run_dmenu(cli: &Cli, config: Config) -> Result<ExitCode, String> {
    let layout = prepare_layout(&config, "dmenu", cli)?;
    let prompt = layout
        .prompt
        .clone()
        .unwrap_or_else(|| ModeId::Dmenu.default_prompt().to_string());
    let settings = build_settings(&config, cli, &layout, prompt);
    let mut app = App::new(ModeId::Dmenu, Vec::new(), settings);
    app.set_chrome_rtl(layout.chrome_direction().is_rtl());

    let (sender, channel) = calloop::channel::channel::<DmenuBatch>();
    let _reader = dmenu::spawn_stdin_reader(move |batch| {
        let _ = sender.send(batch);
    });

    let media = media_setup(&config);
    let image_layout = media_layout(&config);
    let (outcome, app) = wayland::run_window(
        app,
        layout,
        config.colors,
        Some(channel),
        image_layout,
        Some(media),
    )?;
    match outcome {
        WindowOutcome::Accept {
            selection,
            exit_code,
        } => {
            match selection {
                Selection::Dmenu(items) => {
                    let mut history = if config.history.enabled {
                        History::load(xdg::history_path(), config.history.max_entries)
                    } else {
                        History::empty()
                    };
                    record_history(&mut history, &app, ModeId::Dmenu, cli, &config);
                    write_dmenu_output(&items, cli.index, cli.accept_nth)?;
                }
                Selection::Batch(items) => {
                    let Some(rows) = batch_dmenu_items(&items) else {
                        return Err("internal error: launcher selection in dmenu mode".to_string());
                    };
                    let mut history = if config.history.enabled {
                        History::load(xdg::history_path(), config.history.max_entries)
                    } else {
                        History::empty()
                    };
                    record_history(&mut history, &app, ModeId::Dmenu, cli, &config);
                    write_dmenu_output(&rows, cli.index, cli.accept_nth)?;
                }
                Selection::Launch { .. } | Selection::Wallpaper { .. } | Selection::Window(_) => {
                    return Err("internal error: launcher selection in dmenu mode".to_string());
                }
            }
            Ok(ExitCode::from((exit_code & 0xff) as u8))
        }
        WindowOutcome::Cancelled => Ok(ExitCode::from(1)),
        WindowOutcome::Navigate(_) => {
            Err("internal error: navigation is unsupported in dmenu mode".to_string())
        }
        WindowOutcome::SwitchMode { .. } => {
            Err("internal error: mode switching is disabled in dmenu mode".to_string())
        }
        WindowOutcome::SwitchModeIndex(_) => {
            Err("internal error: mode switching is disabled in dmenu mode".to_string())
        }
    }
}

fn display_path(path: &std::path::Path) -> String {
    let home = xdg::home();
    if let Ok(stripped) = path.strip_prefix(&home) {
        if stripped.as_os_str().is_empty() {
            return "~".to_string();
        }
        return format!("~/{}", stripped.display());
    }
    path.display().to_string()
}

fn media_layout(config: &Config) -> ImageLayout {
    ImageLayout {
        columns: config.images.columns,
        aspect: config.images.aspect,
        show_captions: config.images.show_captions,
    }
}

fn media_setup(config: &Config) -> MediaSetup {
    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(2)
        .clamp(1, 4);
    let cache = Arc::new(ThumbCache::new(
        xdg::thumbs_dir(),
        config.images.cache_size_bytes,
        config.images.cache_ttl,
    ));
    let (tx, channel) = calloop::channel::channel::<ThumbResult>();
    let emit = Arc::new(move |result: ThumbResult| {
        let _ = tx.send(result);
    });
    let scheduler = ThumbScheduler::new(cache, emit, workers);
    MediaSetup {
        scheduler,
        channel,
        config: config.images.clone(),
    }
}

fn current_seed() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(1)
}

/// Cap for image-path lists read from stdin (`images -`, `--image-preview`).
const MAX_STDIN_IMAGE_LIST_BYTES: u64 = 64 * 1024 * 1024;

fn read_stdin_lines() -> Result<Vec<String>, String> {
    read_stdin_lines_from(io::stdin(), MAX_STDIN_IMAGE_LIST_BYTES)
}

fn read_stdin_lines_from(reader: impl Read, limit: u64) -> Result<Vec<String>, String> {
    let mut input = String::new();
    let mut limited = reader.take(limit.saturating_add(1));
    limited
        .read_to_string(&mut input)
        .map_err(|err| format!("cannot read image paths from stdin: {err}"))?;
    if input.len() as u64 > limit {
        return Err(format!(
            "stdin image path list exceeds the {limit} byte limit"
        ));
    }
    Ok(input.lines().map(str::to_string).collect())
}

fn initial_media_entries(
    mode: ModeId,
    cli: &Cli,
    config: &Config,
    seed: u64,
) -> Result<(Vec<Entry>, Option<PathBuf>), String> {
    if mode == ModeId::Filebrowser {
        let mut dir = config
            .images
            .root
            .clone()
            .or_else(|| config.images.favorites.first().cloned())
            .unwrap_or(
                std::env::current_dir()
                    .map_err(|err| format!("cannot determine current directory: {err}"))?,
            );
        if dir.is_file() {
            if let Some(parent) = dir.parent() {
                dir = parent.to_path_buf();
            }
        }
        let entries = sources::list_directory(&dir, seed, true)?;
        return Ok((entries, Some(dir)));
    }

    let mut paths: Vec<PathBuf> = Vec::new();
    let mut from_stdin = cli.image_preview;
    match &cli.command {
        foto::cli::Command::Images {
            paths: command_paths,
        }
        | foto::cli::Command::Wallpaper {
            paths: command_paths,
        } => {
            for path in command_paths {
                if path.to_string_lossy() == "-" {
                    from_stdin = true;
                } else {
                    paths.push(path.clone());
                }
            }
        }
        foto::cli::Command::Launcher => {}
    }
    let mut entries = Vec::new();
    if from_stdin {
        entries.extend(sources::load_images_from_lines(read_stdin_lines()?, seed));
    }
    if !paths.is_empty() {
        entries.extend(sources::load_images(
            &paths,
            config.images.recursive,
            config.images.max_depth,
            seed,
        ));
    }
    if paths.is_empty() && !from_stdin {
        let source_paths = if !config.images.favorites.is_empty() {
            config.images.favorites.clone()
        } else if let Some(root) = &config.images.root {
            vec![root.clone()]
        } else {
            vec![std::env::current_dir()
                .map_err(|err| format!("cannot determine current directory: {err}"))?]
        };
        entries.extend(sources::load_images(
            &source_paths,
            config.images.recursive,
            config.images.max_depth,
            seed,
        ));
    }
    Ok((entries, None))
}

/// Flatten a multi-select `Selection::Batch` from `run_dmenu` into dmenu rows.
/// Only dmenu items are valid in dmenu mode; any other kind is an internal
/// error (the caller keeps the existing message). Order is preserved.
fn batch_dmenu_items(items: &[Selection]) -> Option<Vec<DmenuItem>> {
    let mut rows = Vec::new();
    for item in items {
        match item {
            Selection::Dmenu(entries) => rows.extend(entries.iter().cloned()),
            Selection::Batch(nested) => rows.extend(batch_dmenu_items(nested)?),
            Selection::Launch { .. } | Selection::Wallpaper { .. } | Selection::Window(_) => {
                return None;
            }
        }
    }
    Some(rows)
}

fn write_dmenu_output(
    items: &[DmenuItem],
    index_output: bool,
    accept_nth: Option<usize>,
) -> Result<(), String> {
    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());
    for item in items {
        let value = foto::clipboard::dmenu_value(item, index_output, accept_nth);
        writeln!(out, "{value}").map_err(|err| format!("cannot write selection: {err}"))?;
    }
    out.flush()
        .map_err(|err| format!("cannot flush selection: {err}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_mode_accepts_wallpaper_alias_and_lists_all_modes_on_error() {
        assert_eq!(
            resolve_mode(Some("wallpaper"), ModeId::Drun),
            Ok(ModeId::Images)
        );
        assert_eq!(
            resolve_mode(Some("script"), ModeId::Drun),
            Ok(ModeId::Script)
        );
        assert_eq!(
            resolve_mode(None, ModeId::Filebrowser),
            Ok(ModeId::Filebrowser)
        );
        let err = resolve_mode(Some("nope"), ModeId::Drun).unwrap_err();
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
            assert!(err.contains(mode), "error is missing mode '{mode}': {err}");
        }
    }

    #[test]
    fn resolve_mode_accepts_history_and_reports_when_disabled() {
        assert_eq!(
            resolve_mode(Some("history"), ModeId::Drun),
            Ok(ModeId::History)
        );
        let enabled = Config::defaults();
        assert!(ensure_history_enabled(ModeId::History, &enabled).is_ok());
        let disabled = Config::from_file_str("[history]\nenabled = false\n").unwrap();
        let err = ensure_history_enabled(ModeId::History, &disabled).unwrap_err();
        assert_eq!(err, "history mode is disabled ([history] enabled = false)");
        assert!(ensure_history_enabled(ModeId::Drun, &disabled).is_ok());
    }

    fn entry(text: &str, origin: ModeId, bias: i32) -> Entry {
        let mut entry = Entry::simple(text, origin);
        entry.bias = bias;
        entry
    }

    #[test]
    fn build_settings_maps_parity_flags_and_hover_or() {
        let config = Config::defaults();
        let layout = config.layout_for("drun").unwrap();

        // Defaults: no parity flags, mouse defaults preserved.
        let cli = Cli::default();
        let settings = build_settings(&config, &cli, &layout, "Prompt".to_string());
        assert_eq!(settings.initial_filter, "");
        assert_eq!(settings.selected_row, None);
        assert_eq!(settings.select_text, None);
        assert!(!settings.auto_select);
        assert_eq!(settings.mesg, None);
        assert_eq!(settings.placeholder, None);
        assert!(!settings.show_counter);
        assert!(!settings.mouse.hover_select);
        assert_eq!(settings.mouse.double_click_ms, config.mouse.double_click_ms);

        // Every parity flag maps through; empty mesg/placeholder become None.
        let cli = Cli::parse_from(
            [
                "-filter",
                "dr foo",
                "-selected-row",
                "2",
                "-select",
                "beta",
                "-auto-select",
                "-mesg",
                "hello",
                "-placeholder",
                "type here",
                "-counter",
                "-hover-select",
            ]
            .iter()
            .map(|s| s.to_string()),
        )
        .unwrap();
        let settings = build_settings(&config, &cli, &layout, "Prompt".to_string());
        assert_eq!(settings.initial_filter, "dr foo");
        assert_eq!(settings.selected_row, Some(2));
        assert_eq!(settings.select_text.as_deref(), Some("beta"));
        assert!(settings.auto_select);
        assert_eq!(settings.mesg.as_deref(), Some("hello"));
        assert_eq!(settings.placeholder.as_deref(), Some("type here"));
        assert!(settings.show_counter);
        assert!(settings.mouse.hover_select);

        let cli = Cli::parse_from(["--mesg=", "--placeholder="].map(|s| s.to_string())).unwrap();
        let settings = build_settings(&config, &cli, &layout, "Prompt".to_string());
        assert_eq!(settings.mesg, None);
        assert_eq!(settings.placeholder, None);

        // -hover-select ORs into config mouse; other mouse fields stay.
        let mut hover_config = Config::defaults();
        hover_config.mouse.hover_select = true;
        hover_config.mouse.double_click_ms = 250;
        let settings = build_settings(&hover_config, &Cli::default(), &layout, String::new());
        assert!(settings.mouse.hover_select);
        assert_eq!(settings.mouse.double_click_ms, 250);
        let cli = Cli::parse_from(["-hover-select"].map(|s| s.to_string())).unwrap();
        let settings = build_settings(&config, &cli, &layout, String::new());
        assert!(settings.mouse.hover_select);
        let settings = build_settings(&hover_config, &cli, &layout, String::new());
        assert!(settings.mouse.hover_select);
        assert_eq!(settings.mouse.double_click_ms, 250);
    }

    #[test]
    fn apply_combi_cap_truncates_loaded_order() {
        let mut caps = BTreeMap::new();
        caps.insert("drun".to_string(), 2usize);
        caps.insert("run".to_string(), 0usize);
        let mut drun = vec![
            entry("a", ModeId::Drun, 0),
            entry("b", ModeId::Drun, 0),
            entry("c", ModeId::Drun, 100),
        ];
        apply_combi_cap(&mut drun, &caps, ModeId::Drun);
        assert_eq!(
            drun.iter().map(|e| e.text.as_str()).collect::<Vec<_>>(),
            vec!["a", "b"]
        );
        // 0 = unlimited, absent key = unlimited.
        let mut run = vec![entry("r1", ModeId::Run, 0), entry("r2", ModeId::Run, 0)];
        apply_combi_cap(&mut run, &caps, ModeId::Run);
        assert_eq!(run.len(), 2);
        let mut images = vec![
            entry("i1", ModeId::Images, 0),
            entry("i2", ModeId::Images, 0),
        ];
        apply_combi_cap(&mut images, &caps, ModeId::Images);
        assert_eq!(images.len(), 2);
        // Cap larger than the list is a no-op.
        let mut many = vec![
            entry("x1", ModeId::Drun, 0),
            entry("x2", ModeId::Drun, 0),
            entry("x3", ModeId::Drun, 0),
        ];
        caps.insert("drun".to_string(), 99);
        apply_combi_cap(&mut many, &caps, ModeId::Drun);
        assert_eq!(many.len(), 3);
    }

    fn dmenu_item(text: &str, index: Option<usize>) -> DmenuItem {
        DmenuItem {
            text: text.to_string(),
            index,
            info: None,
        }
    }

    #[test]
    fn batch_dmenu_items_flattens_in_order_and_rejects_launchers() {
        let selections = vec![
            Selection::Dmenu(vec![dmenu_item("one", Some(0)), dmenu_item("two", Some(1))]),
            Selection::Batch(vec![Selection::Dmenu(vec![dmenu_item("three", Some(2))])]),
        ];
        let rows = batch_dmenu_items(&selections).unwrap();
        assert_eq!(
            rows.iter().map(|row| row.text.as_str()).collect::<Vec<_>>(),
            vec!["one", "two", "three"]
        );
        assert_eq!(rows[2].index, Some(2));

        let mixed = vec![
            Selection::Dmenu(vec![dmenu_item("one", None)]),
            Selection::Window("wlr:1".to_string()),
        ];
        assert!(batch_dmenu_items(&mixed).is_none());
        let nested_mixed = vec![Selection::Batch(vec![Selection::Wallpaper {
            path: PathBuf::from("/tmp/a.png"),
            output: None,
        }])];
        assert!(batch_dmenu_items(&nested_mixed).is_none());
        assert_eq!(batch_dmenu_items(&[]), Some(Vec::new()));
    }

    #[test]
    fn load_mode_entries_combi_with_window_ok() {
        let mut config = Config::defaults();
        config.combi.modes = vec![ModeId::Window];
        let (entries, dir) = load_mode_entries(
            ModeId::Combi,
            &Cli::default(),
            &config,
            1,
            &Frecency::empty(),
        )
        .unwrap();
        assert!(entries.is_empty());
        assert_eq!(dir, None);
    }

    #[test]
    fn stdin_image_list_is_capped() {
        let lines = read_stdin_lines_from(io::Cursor::new(b"a.png\nb.png\n"), 64).unwrap();
        assert_eq!(lines, vec!["a.png".to_string(), "b.png".to_string()]);
        // Exactly at the limit is accepted; one byte over is an error.
        assert!(read_stdin_lines_from(io::Cursor::new(b"abcde"), 5).is_ok());
        let err = read_stdin_lines_from(io::Cursor::new(b"abcdef"), 5).unwrap_err();
        assert!(err.contains("byte limit"), "{err}");
    }
}
