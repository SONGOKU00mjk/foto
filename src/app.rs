//! Mode-agnostic list state, filtering, navigation and acceptance logic.

use crate::config::{CommandTemplate, MouseConfig, WallpaperConfig};
use crate::entry::{format_timestamp_local, Action, CommandSpec, Entry, ModeId, SortMode};
use crate::favorites::{self, FavoritesOverlay};
use crate::hit::{self, Rect};
use crate::keybind::{Action as KeyAction, KeyMap};
use crate::matcher::{CaseMode, MatchMode, QueryMatcher};
use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub matcher_mode: MatchMode,
    pub case_mode: CaseMode,
    /// Fold Unicode variants/diacritics while matching (`-normalize-match`).
    pub normalize_match: bool,
    pub keymap: KeyMap,
    pub multi_select: bool,
    pub only_match: bool,
    pub password: bool,
    pub index_output: bool,
    pub accept_nth: Option<usize>,
    pub viewport_rows: usize,
    pub prompt: String,
    /// Pointer/mouse behaviour (hover select, double-click, wheel speed).
    pub mouse: MouseConfig,
    /// Initial input query (`--filter`). Applied once at `App::new`.
    pub initial_filter: String,
    /// `--selected-row`: pending initial row selection (0-based filtered rows).
    pub selected_row: Option<usize>,
    /// `--select`: pending initial exact-text selection.
    pub select_text: Option<String>,
    /// `--auto-select`: select a sole match while the query is non-empty.
    pub auto_select: bool,
    /// `--mesg`: header message; empty string treated as unset.
    pub mesg: Option<String>,
    /// `--placeholder`: hint in an empty input; empty string treated as unset.
    pub placeholder: Option<String>,
    /// `--counter`: show `matched/total` in the header.
    pub show_counter: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            matcher_mode: MatchMode::Fuzzy,
            case_mode: CaseMode::Smart,
            normalize_match: false,
            keymap: KeyMap::defaults(),
            multi_select: false,
            only_match: false,
            password: false,
            index_output: false,
            accept_nth: None,
            viewport_rows: 8,
            prompt: String::new(),
            mouse: MouseConfig::default(),
            initial_filter: String::new(),
            selected_row: None,
            select_text: None,
            auto_select: false,
            mesg: None,
            placeholder: None,
            show_counter: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub entry: usize,
    pub score: i32,
    /// Highlight positions as indices into the entry text's characters.
    pub positions: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DmenuItem {
    pub text: String,
    pub index: Option<usize>,
    pub info: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selection {
    Dmenu(Vec<DmenuItem>),
    Launch {
        spec: CommandSpec,
        frecency_key: Option<String>,
    },
    Wallpaper {
        path: PathBuf,
        output: Option<String>,
    },
    Window(String),
    /// Several selections accepted together (multi-select Enter). Items are in
    /// current row order and never mix window activation with other kinds.
    Batch(Vec<Selection>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Continue,
    Accept(Selection),
    Navigate(PathBuf),
    Cancel,
    InPlace(InPlaceAction),
}

/// Clipboard writer seam installed by the clipboard integration (P4-A).
pub type ClipboardHook = Box<dyn Fn(&str) -> Result<(), String>>;

/// Transient status toast text (e.g. "Copied path"), rendered in the header
/// and cleared by the next input or action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusMessage {
    pub text: String,
}

/// One entry of the in-surface inspect context menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuItem {
    CopyPath,
    Open,
    ApplyWallpaper,
    ToggleFavorite,
    Custom(u8),
    Close,
}

/// Open inspect context menu state. `selected` indexes `items`; `anchor` is
/// the buffer-pixel right-click position (`None` = keyboard-opened, centred
/// on the inspect canvas by the layout).
#[derive(Debug, Clone, PartialEq)]
pub struct ContextMenu {
    pub items: Vec<MenuItem>,
    pub selected: usize,
    pub anchor: Option<(f32, f32)>,
}

/// Menu actions executed in place by the window layer, keeping the window and
/// inspect view open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InPlaceAction {
    CopyPath(PathBuf),
    Open(PathBuf),
    ApplyWallpaper(PathBuf),
    Custom(u8),
}

/// Inspect zoom/pan state. Effective values fall back to fit (`zoom = 1.0`,
/// `pan = (0, 0)`) whenever the selection changed since the zoom was applied.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct InspectView {
    pub zoom: f32,
    /// Image-centre offset from the canvas centre, in buffer pixels.
    pub pan: (f32, f32),
    /// Row this zoom belongs to; a stale row means the view is at fit.
    zoom_row: Option<usize>,
    /// Last buffer-pixel pointer position while dragging a zoomed image.
    pan_drag: Option<(f32, f32)>,
    /// Last canvas press, used for double-click-to-fit detection.
    last_canvas_click: Option<(Instant, (f32, f32))>,
}

/// Result of a left press on the inspect canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InspectPress {
    DoubleClickReset,
    DragStarted,
}

/// Buffer-pixel distance within which two canvas presses count as a double
/// click for reset-to-fit.
pub const INSPECT_DOUBLE_CLICK_SLOP: f32 = 6.0;

/// Interval used when the images slideshow_interval is not configured.
pub const SLIDESHOW_DEFAULT_INTERVAL: Duration = Duration::from_secs(5);

/// Slideshow state. Active carries the next due instant; Inactive has none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slideshow {
    pub active: bool,
    pub next_due: Option<Instant>,
    pub interval: Duration,
}

impl Default for Slideshow {
    fn default() -> Self {
        Slideshow {
            active: false,
            next_due: None,
            interval: SLIDESHOW_DEFAULT_INTERVAL,
        }
    }
}

/// Cached HUD mtime string for the selected image: rebuilt only when the
/// selected row, its entry index, or its modified_secs changes.
#[derive(Default)]
pub(crate) struct HudMtimeCache {
    key: Option<(Option<usize>, usize, u64)>,
    text: Option<String>,
}

pub struct App {
    pub mode: ModeId,
    pub entries: Vec<Entry>,
    pub rows: Vec<Row>,
    /// Index into `rows`. Always points at a selectable row when present.
    pub selected: Option<usize>,
    pub scroll: usize,
    pub viewport_rows: usize,
    /// Number of columns in the active image grid (0/1 for list views).
    pub grid_columns: usize,
    pub input: String,
    pub prompt: String,
    pub matcher_mode: MatchMode,
    pub case_mode: CaseMode,
    /// Fold Unicode variants/diacritics while matching (`-normalize-match`).
    pub normalize_match: bool,
    pub keymap: KeyMap,
    pub multi_select: bool,
    pub marked: HashSet<usize>,
    /// Row of the last mark toggled; anchor for Shift+click range marking.
    pub mark_anchor: Option<usize>,
    pub only_match: bool,
    pub password: bool,
    pub index_output: bool,
    pub accept_nth: Option<usize>,
    /// Sort order for image/file browsers. `None` keeps score/frecency order.
    pub sort: Option<SortMode>,
    /// Whether the fullscreen inspect view is active (images/filebrowser).
    pub inspect: bool,
    /// Whether the inspect HUD is shown.
    pub hud_visible: bool,
    /// Directory currently shown in the filebrowser (for parent navigation).
    pub current_dir: Option<PathBuf>,
    /// Whether dotfiles are visible in the filebrowser.
    pub show_hidden: bool,
    /// Effective favorites for quick-jump actions, menu labels and badges:
    /// config base merged with the state overlay.
    pub favorites: Vec<PathBuf>,
    /// Configured favorites ([images] favorites) before the overlay.
    favorite_base: Vec<PathBuf>,
    /// Added / removed (tombstone) overlay loaded from the state file.
    favorite_overlay: FavoritesOverlay,
    /// Whether the overlay changed since the last successful save.
    favorites_dirty: bool,
    /// Slideshow state (see Slideshow).
    slideshow: Slideshow,
    /// Cached HUD mtime text (selection-keyed).
    hud_mtime: RefCell<HudMtimeCache>,
    /// Whether Tab/Shift+Tab mode switching is enabled for this window.
    pub cycle_modes: bool,
    /// Optional mode-switcher strip labels and active index.
    pub mode_tabs: Vec<String>,
    pub mode_tab_index: usize,
    /// Custom action slot commands (images/filebrowser).
    pub custom_actions: BTreeMap<u8, CommandTemplate>,
    /// Draw `[origin]` badges before entries in combi mode.
    pub show_mode_badges: bool,
    /// Draw `[app_id]` badges before the title (window mode).
    pub show_app_id_badges: bool,
    /// External script command for `script` (modi) mode.
    pub script_command: Option<CommandTemplate>,
    filtered_query: String,
    /// Cached `Entry::text.to_lowercase()` values used by the row sort
    /// tiebreakers, so comparing rows does not allocate on every comparison.
    lowercase_keys: Vec<String>,
    /// Row index under the pointer, if any (pointer hover highlight).
    pub hovered: Option<usize>,
    /// Resolved pointer/mouse behaviour for this window.
    pub mouse: MouseConfig,
    /// Open inspect context menu, if any.
    pub menu: Option<ContextMenu>,
    /// Inspect zoom/pan state (resets when leaving inspect or changing selection).
    pub inspect_view: InspectView,
    /// Clipboard writer seam; `None` until the clipboard integration installs it.
    clipboard_hook: Option<ClipboardHook>,
    /// Wallpaper config for in-place inspect menu actions.
    wallpaper_config: Option<WallpaperConfig>,
    /// Last inspect canvas rect + fitted image size seen by the renderer, used
    /// by keyboard zoom/pan actions (which carry no geometry).
    last_inspect_canvas: Rect,
    last_inspect_fit: (f32, f32),
    /// Whether the chrome is mirrored right-to-left; drives visual grid
    /// navigation.
    chrome_rtl: bool,
    /// Transient status toast shown in the header until the next input/action.
    pub status: Option<StatusMessage>,
    /// `--mesg`: message shown in the header trailing region.
    pub mesg: Option<String>,
    /// `--placeholder`: hint shown in the empty input.
    pub placeholder: Option<String>,
    /// `--counter`: show `matched/total` in the header.
    pub show_counter: bool,
    /// `--auto-select`: select a sole match while the query is non-empty.
    pub auto_select: bool,
    /// Active combi prefix scope, derived from `input` in combi mode only.
    pub scope: Option<ModeId>,
    /// One-shot initial-selection state, consumed on the first row set.
    pending_selected_row: Option<usize>,
    pending_select_text: Option<String>,
}

fn name_cmp(entries: &[Entry], a: usize, b: usize) -> Ordering {
    cmp_text_case_insensitive(&entries[a].text, &entries[b].text)
        .then_with(|| entries[a].text.cmp(&entries[b].text))
}

fn cmp_text_case_insensitive(a: &str, b: &str) -> Ordering {
    a.chars()
        .flat_map(char::to_lowercase)
        .cmp(b.chars().flat_map(char::to_lowercase))
}

fn entry_is_hidden(entry: &Entry) -> bool {
    if entry.text.starts_with('.') {
        return true;
    }
    entry
        .media
        .as_ref()
        .and_then(|media| media.path.file_name())
        .map(|name| name.to_string_lossy().starts_with('.'))
        .unwrap_or(false)
}

fn compare_by_sort(entries: &[Entry], sort: SortMode, a: usize, b: usize) -> Ordering {
    let make_value = |idx: usize| entries[idx].media.as_ref();
    match sort {
        SortMode::Name => name_cmp(entries, a, b).then_with(|| a.cmp(&b)),
        SortMode::NameDesc => name_cmp(entries, b, a).then_with(|| a.cmp(&b)),
        SortMode::Newest => {
            let ma = make_value(a).and_then(|m| m.modified_secs);
            let mb = make_value(b).and_then(|m| m.modified_secs);
            mb.cmp(&ma)
                .then_with(|| name_cmp(entries, a, b))
                .then_with(|| a.cmp(&b))
        }
        SortMode::Oldest => {
            let ma = make_value(a).and_then(|m| m.modified_secs);
            let mb = make_value(b).and_then(|m| m.modified_secs);
            ma.cmp(&mb)
                .then_with(|| name_cmp(entries, a, b))
                .then_with(|| a.cmp(&b))
        }
        SortMode::Largest => {
            let sa = make_value(a).map(|m| m.file_size).unwrap_or(0);
            let sb = make_value(b).map(|m| m.file_size).unwrap_or(0);
            sb.cmp(&sa)
                .then_with(|| name_cmp(entries, a, b))
                .then_with(|| a.cmp(&b))
        }
        SortMode::Smallest => {
            let sa = make_value(a).map(|m| m.file_size).unwrap_or(0);
            let sb = make_value(b).map(|m| m.file_size).unwrap_or(0);
            sa.cmp(&sb)
                .then_with(|| name_cmp(entries, a, b))
                .then_with(|| a.cmp(&b))
        }
        SortMode::Random => {
            let ra = make_value(a).map(|m| m.random_rank).unwrap_or(0);
            let rb = make_value(b).map(|m| m.random_rank).unwrap_or(0);
            ra.cmp(&rb).then_with(|| a.cmp(&b))
        }
    }
}

fn compare_rows(
    entries: &[Entry],
    lowercase_keys: &[String],
    mode: ModeId,
    query_empty: bool,
    sort: Option<SortMode>,
    a: &Row,
    b: &Row,
) -> Ordering {
    if let Some(sort) = sort {
        return compare_by_sort(entries, sort, a.entry, b.entry);
    }
    if query_empty {
        if mode == ModeId::Dmenu {
            return a.entry.cmp(&b.entry);
        }
        return entries[b.entry]
            .bias
            .cmp(&entries[a.entry].bias)
            .then_with(|| lowercase_keys[a.entry].cmp(&lowercase_keys[b.entry]))
            .then_with(|| a.entry.cmp(&b.entry));
    }
    let score_a = a.score + entries[a.entry].bias;
    let score_b = b.score + entries[b.entry].bias;
    score_b.cmp(&score_a).then_with(|| {
        if mode == ModeId::Dmenu {
            a.entry.cmp(&b.entry)
        } else {
            lowercase_keys[a.entry]
                .cmp(&lowercase_keys[b.entry])
                .then_with(|| a.entry.cmp(&b.entry))
        }
    })
}

impl App {
    pub fn new(mode: ModeId, entries: Vec<Entry>, settings: Settings) -> Self {
        let input = settings.initial_filter;
        let mesg = settings.mesg.filter(|s| !s.is_empty());
        let placeholder = settings.placeholder.filter(|s| !s.is_empty());
        let mut app = App {
            mode,
            entries,
            rows: Vec::new(),
            selected: None,
            scroll: 0,
            viewport_rows: settings.viewport_rows.max(1),
            grid_columns: 0,
            input,
            prompt: settings.prompt,
            matcher_mode: settings.matcher_mode,
            case_mode: settings.case_mode,
            normalize_match: settings.normalize_match,
            keymap: settings.keymap,
            multi_select: settings.multi_select,
            marked: HashSet::new(),
            mark_anchor: None,
            only_match: settings.only_match,
            password: settings.password,
            index_output: settings.index_output,
            accept_nth: settings.accept_nth,
            sort: None,
            inspect: false,
            hud_visible: true,
            current_dir: None,
            show_hidden: false,
            favorites: Vec::new(),
            favorite_base: Vec::new(),
            favorite_overlay: FavoritesOverlay::default(),
            favorites_dirty: false,
            slideshow: Slideshow::default(),
            hud_mtime: RefCell::new(HudMtimeCache::default()),
            cycle_modes: false,
            mode_tabs: Vec::new(),
            mode_tab_index: 0,
            custom_actions: BTreeMap::new(),
            show_mode_badges: false,
            show_app_id_badges: false,
            script_command: None,
            filtered_query: String::new(),
            lowercase_keys: Vec::new(),
            hovered: None,
            mouse: settings.mouse,
            menu: None,
            inspect_view: InspectView::default(),
            clipboard_hook: None,
            wallpaper_config: None,
            last_inspect_canvas: Rect::default(),
            last_inspect_fit: (0.0, 0.0),
            chrome_rtl: false,
            status: None,
            mesg,
            placeholder,
            show_counter: settings.show_counter,
            auto_select: settings.auto_select,
            scope: None,
            pending_selected_row: settings.selected_row,
            pending_select_text: settings.select_text,
        };
        app.lowercase_keys = app.entries.iter().map(|e| e.text.to_lowercase()).collect();
        app.recompute();
        app.apply_initial_selection(app.mode != ModeId::Dmenu);
        app
    }

    fn match_entry(matcher: &QueryMatcher, entry: &Entry) -> Option<(i32, Vec<u32>)> {
        let mut best: Option<(i32, Vec<u32>)> = matcher
            .find(&entry.text)
            .map(|result| (result.score, result.positions));
        if let Some(extra) = &entry.extra {
            if let Some(result) = matcher.find(extra) {
                // Extra metadata matches rank slightly below a text match and
                // do not highlight the visible text.
                let score = result.score - 10;
                if best
                    .as_ref()
                    .is_none_or(|(best_score, _)| score > *best_score)
                {
                    best = Some((score, Vec::new()));
                }
            }
        }
        best
    }

    fn rebuild_rows(&mut self) {
        // Capture the previous view only when a Shift+click anchor is live, so
        // a refilter/refsort can drop a stale anchor (Q10).
        let anchor_check = self.mark_anchor.map(|_| {
            (
                self.filtered_query.clone(),
                self.rows.iter().map(|row| row.entry).collect::<Vec<_>>(),
            )
        });
        let parsed = if self.mode == ModeId::Combi {
            crate::matcher::parse_combi_query(&self.input)
        } else {
            crate::matcher::CombiQuery {
                mode: None,
                query: self.input.clone(),
            }
        };
        self.scope = parsed.mode;
        let scope = parsed.mode;
        let matcher = QueryMatcher::new_normalized(
            self.matcher_mode,
            &parsed.query,
            self.case_mode,
            self.normalize_match,
        );
        let query_empty = parsed.query.is_empty();
        let hide_hidden = self.mode == ModeId::Filebrowser && !self.show_hidden;
        let mut rows: Vec<Row> = Vec::new();
        if query_empty {
            rows.extend(
                (0..self.entries.len())
                    .filter(|&entry| {
                        !(hide_hidden && entry_is_hidden(&self.entries[entry]))
                            && scope.is_none_or(|scope| self.entries[entry].origin == scope)
                    })
                    .map(|entry| Row {
                        entry,
                        score: 0,
                        positions: Vec::new(),
                    }),
            );
        } else {
            for (entry_idx, entry) in self.entries.iter().enumerate() {
                if hide_hidden && entry_is_hidden(entry) {
                    continue;
                }
                if scope.is_some_and(|scope| entry.origin != scope) {
                    continue;
                }
                if let Some((score, positions)) = Self::match_entry(&matcher, entry) {
                    rows.push(Row {
                        entry: entry_idx,
                        score,
                        positions,
                    });
                }
            }
        }
        rows.sort_by(|a, b| {
            compare_rows(
                &self.entries,
                &self.lowercase_keys,
                self.mode,
                query_empty,
                self.sort,
                a,
                b,
            )
        });
        self.rows = rows;
        self.filtered_query = self.input.clone();
        if let Some((old_query, old_entries)) = anchor_check {
            let unchanged = old_query == self.filtered_query
                && old_entries.len() == self.rows.len()
                && old_entries
                    .iter()
                    .zip(self.rows.iter())
                    .all(|(entry, row)| *entry == row.entry);
            if !unchanged {
                self.mark_anchor = None;
            }
        }
        // A rebuild invalidates the row index under the pointer until the next
        // pointer motion refreshes it.
        self.hovered = None;
    }

    fn first_selectable_row(&self, from: usize, forward: bool) -> Option<usize> {
        if self.rows.is_empty() {
            return None;
        }
        if forward {
            (from..self.rows.len()).find(|&pos| self.entries[self.rows[pos].entry].selectable)
        } else {
            (0..=from.min(self.rows.len() - 1))
                .rev()
                .find(|&pos| self.entries[self.rows[pos].entry].selectable)
        }
    }

    fn select_first(&mut self) {
        self.scroll = 0;
        self.selected = self.first_selectable_row(0, true);
    }

    fn ensure_visible(&mut self) {
        let Some(selected) = self.selected else {
            self.scroll = 0;
            return;
        };
        let capacity = self.viewport_rows.max(1);
        if self.grid_columns > 1 {
            // Keep grid scroll aligned to whole rows so up/down always move
            // by exactly one row and left/right stay in the same column.
            let cols = self.grid_columns;
            let visible_rows = (capacity / cols).max(1);
            let total_rows = self.rows.len().div_ceil(cols);
            let max_top_row = total_rows.saturating_sub(visible_rows);
            let mut top_row = self.scroll / cols;
            let selected_row = selected / cols;
            if selected_row < top_row {
                top_row = selected_row;
            } else if selected_row >= top_row + visible_rows {
                top_row = selected_row + 1 - visible_rows;
            }
            top_row = top_row.min(max_top_row);
            self.scroll = top_row * cols;
            return;
        }
        let rows = capacity;
        if selected < self.scroll {
            self.scroll = selected;
        } else if selected >= self.scroll + rows {
            self.scroll = selected + 1 - rows;
        }
        let max_scroll = self.rows.len().saturating_sub(rows);
        self.scroll = self.scroll.min(max_scroll);
    }

    /// Recompute the filtered/sorted list from the current input.
    pub fn recompute(&mut self) {
        self.rebuild_rows();
        self.select_first();
        self.apply_auto_select();
    }

    /// Append streamed entries. The visible list, sort order and current
    /// selection are preserved and updated incrementally.
    pub fn append_entries(&mut self, new_entries: Vec<Entry>) {
        if new_entries.is_empty() {
            return;
        }
        let old_len = self.entries.len();
        self.entries.extend(new_entries);
        self.lowercase_keys.extend(
            self.entries[old_len..]
                .iter()
                .map(|e| e.text.to_lowercase()),
        );
        if self.filtered_query != self.input || self.mode != ModeId::Dmenu {
            self.recompute();
            self.apply_pending_initial();
            return;
        }
        let query_empty = self.input.is_empty();
        if query_empty {
            let start = self.rows.len();
            for entry in old_len..self.entries.len() {
                self.rows.push(Row {
                    entry,
                    score: 0,
                    positions: Vec::new(),
                });
            }
            if self.selected.is_none() {
                self.selected = self.first_selectable_row(start, true);
            }
        } else {
            let matcher = QueryMatcher::new_normalized(
                self.matcher_mode,
                &self.input,
                self.case_mode,
                self.normalize_match,
            );
            let mut new_rows: Vec<Row> = Vec::new();
            for (entry_idx, entry) in self.entries.iter().enumerate().skip(old_len) {
                if let Some((score, positions)) = Self::match_entry(&matcher, entry) {
                    new_rows.push(Row {
                        entry: entry_idx,
                        score,
                        positions,
                    });
                }
            }
            new_rows.sort_by(|a, b| {
                compare_rows(
                    &self.entries,
                    &self.lowercase_keys,
                    self.mode,
                    false,
                    self.sort,
                    a,
                    b,
                )
            });

            // Preserve the selected entry while merging new sorted rows in.
            let selected_entry = self
                .selected
                .and_then(|pos| self.rows.get(pos))
                .map(|row| row.entry);
            let old_rows = std::mem::take(&mut self.rows);
            let mut merged = Vec::with_capacity(old_rows.len() + new_rows.len());
            let mut old_iter = old_rows.into_iter().peekable();
            let mut new_iter = new_rows.into_iter().peekable();
            loop {
                match (old_iter.peek(), new_iter.peek()) {
                    (Some(a), Some(b)) => {
                        if compare_rows(
                            &self.entries,
                            &self.lowercase_keys,
                            self.mode,
                            false,
                            self.sort,
                            a,
                            b,
                        ) == Ordering::Less
                        {
                            merged.push(old_iter.next().unwrap());
                        } else {
                            merged.push(new_iter.next().unwrap());
                        }
                    }
                    (Some(_), None) => merged.push(old_iter.next().unwrap()),
                    (None, Some(_)) => merged.push(new_iter.next().unwrap()),
                    (None, None) => break,
                }
            }
            self.rows = merged;
            if let Some(entry) = selected_entry {
                self.selected = self.rows.iter().position(|row| row.entry == entry);
            } else {
                self.selected = self.first_selectable_row(0, true);
                self.scroll = 0;
            }
        }
        self.ensure_visible();
        self.apply_auto_select();
        self.apply_pending_initial();
    }

    /// Replace the whole mode/entry set (used by mode switching).
    pub fn replace_mode(&mut self, mode: ModeId, entries: Vec<Entry>, prompt: String) {
        self.stop_slideshow();
        self.clear_status();
        self.mode = mode;
        self.prompt = prompt;
        self.entries = entries;
        self.lowercase_keys = self.entries.iter().map(|e| e.text.to_lowercase()).collect();
        self.clear_marks();
        self.recompute();
    }

    pub fn insert_text(&mut self, text: &str) -> bool {
        let mut changed = false;
        for c in text.chars() {
            if c.is_control() {
                continue;
            }
            self.input.push(c);
            changed = true;
        }
        if changed {
            self.stop_slideshow();
            self.clear_status();
            self.recompute();
        }
        changed
    }

    pub fn backspace(&mut self) -> bool {
        if self.input.pop().is_some() {
            self.stop_slideshow();
            self.clear_status();
            self.recompute();
            true
        } else {
            false
        }
    }

    pub fn clear_input(&mut self) -> bool {
        if self.input.is_empty() {
            false
        } else {
            self.input.clear();
            self.clear_status();
            self.recompute();
            true
        }
    }

    /// Select the row at absolute index `row`, ignoring unselectable rows and
    /// out-of-range indices. Returns true when the selection changed.
    pub fn select_row_at(&mut self, row: usize) -> bool {
        self.stop_slideshow();
        let selectable = self
            .rows
            .get(row)
            .is_some_and(|r| self.entries[r.entry].selectable);
        if !selectable || self.selected == Some(row) {
            return false;
        }
        self.clear_status();
        self.selected = Some(row);
        self.ensure_visible();
        true
    }

    /// `matched/total`: visible rows after filtering / total entries loaded.
    pub fn counter_text(&self) -> Option<String> {
        self.show_counter
            .then(|| format!("{}/{}", self.rows.len(), self.entries.len()))
    }

    /// `[drun]` badge for the active combi scope, None outside combi or without prefix.
    pub fn scope_chip_text(&self) -> Option<String> {
        if self.mode != ModeId::Combi {
            return None;
        }
        self.scope.map(|mode| format!("[{}]", mode.as_str()))
    }

    /// Placeholder hint, only while the input is empty (Q13: allowed in password mode).
    pub fn placeholder_text(&self) -> Option<&str> {
        if self.input.is_empty() {
            self.placeholder.as_deref().filter(|s| !s.is_empty())
        } else {
            None
        }
    }

    /// `-selected-row`: clamp N; select N if selectable, else the nearest
    /// selectable row at or after N, else the last selectable row. Returns true
    /// when the selection changed.
    pub fn select_row_clamped(&mut self, row: usize) -> bool {
        if self.rows.is_empty() {
            return false;
        }
        let target = if self
            .rows
            .get(row)
            .is_some_and(|r| self.entries[r.entry].selectable)
        {
            Some(row)
        } else {
            self.first_selectable_row(row, true)
                .or_else(|| self.first_selectable_row(self.rows.len() - 1, false))
        };
        let Some(pos) = target else {
            return false;
        };
        if self.selected == Some(pos) {
            return false;
        }
        self.selected = Some(pos);
        self.ensure_visible();
        true
    }

    /// `-auto-select`: when the raw input is non-empty and exactly one visible
    /// row is selectable, select it. Never accepts; idempotent.
    pub fn apply_auto_select(&mut self) {
        if !self.auto_select || self.input.is_empty() {
            return;
        }
        let mut selectable = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| self.entries[row.entry].selectable);
        if let Some((pos, _)) = selectable.next() {
            if selectable.next().is_none() && self.selected != Some(pos) {
                self.selected = Some(pos);
                self.ensure_visible();
            }
        }
    }

    /// One-shot `--selected-row` / `--select` handling. When `consume_missing`
    /// is true a missing `--select` text is warned about and dropped; otherwise
    /// it stays pending for the first non-empty dmenu batch.
    fn apply_initial_selection(&mut self, consume_missing: bool) {
        if !consume_missing {
            self.apply_auto_select();
            return;
        }
        if let Some(row) = self.pending_selected_row.take() {
            self.select_row_clamped(row);
        }
        if let Some(text) = self.pending_select_text.clone() {
            let found = self.rows.iter().position(|row| {
                let entry = &self.entries[row.entry];
                entry.selectable && entry.text == text
            });
            match found {
                Some(pos) => {
                    self.pending_select_text = None;
                    if self.selected != Some(pos) {
                        self.selected = Some(pos);
                        self.ensure_visible();
                    }
                }
                None => {
                    self.pending_select_text = None;
                    eprintln!("foto: warning: --select '{text}' did not match any row");
                }
            }
        }
        self.apply_auto_select();
    }

    /// Run the deferred initial selection on the first non-empty entry set
    /// (dmenu stream) and consume it; empty streams leave it pending.
    fn apply_pending_initial(&mut self) {
        if (self.pending_selected_row.is_some() || self.pending_select_text.is_some())
            && !self.entries.is_empty()
        {
            self.apply_initial_selection(true);
        }
    }

    /// Record the row under the pointer. Returns true when the value changed.
    pub fn set_hovered(&mut self, row: Option<usize>) -> bool {
        if self.hovered == row {
            return false;
        }
        self.hovered = row;
        true
    }

    /// Number of rows a grid row spans in the current preset (1 in list views).
    fn scroll_row_span(&self) -> usize {
        if self.grid_columns > 1 {
            self.grid_columns
        } else {
            1
        }
    }

    /// Largest valid scroll offset (0 when everything is visible). Grid views
    /// stay aligned to whole grid rows.
    pub fn max_scroll(&self) -> usize {
        if self.grid_columns > 1 {
            let cols = self.grid_columns;
            let capacity = self.viewport_rows.max(1);
            let visible_rows = (capacity / cols).max(1);
            let total_rows = self.rows.len().div_ceil(cols);
            total_rows.saturating_sub(visible_rows) * cols
        } else {
            self.rows.len().saturating_sub(self.viewport_rows.max(1))
        }
    }

    /// Scroll the viewport to `scroll`, clamping to `max_scroll()` and keeping
    /// the selection inside the new viewport.
    pub fn scroll_to(&mut self, scroll: usize) -> bool {
        let span = self.scroll_row_span();
        let mut clamped = scroll.min(self.max_scroll());
        if span > 1 {
            clamped -= clamped % span;
        }
        let clamped = clamped.min(self.max_scroll());
        let changed = self.scroll != clamped;
        self.scroll = clamped;
        let after_keep = self.keep_selection_visible();
        changed || after_keep
    }

    /// Scroll by `delta_rows` wheel/scroll rows: list rows in list views and
    /// whole grid rows (one row = `grid_columns` entries) in grid views.
    pub fn scroll_by(&mut self, delta_rows: i32) -> bool {
        let span = self.scroll_row_span();
        let entries = delta_rows.saturating_mul(span as i32);
        let target = self.scroll as i64 + entries as i64;
        let target = target.clamp(0, self.max_scroll() as i64) as usize;
        let changed = self.scroll_to(target);
        if changed {
            self.clear_status();
        }
        changed
    }

    /// Keep the selection visible after scrolling: when the selected row left
    /// the viewport, move the selection to the nearest visible selectable row.
    /// Returns true when the selection changed.
    pub fn keep_selection_visible(&mut self) -> bool {
        let Some(selected) = self.selected else {
            return false;
        };
        let start = self.scroll.min(self.rows.len());
        if self.rows.is_empty() || start >= self.rows.len() {
            return false;
        }
        let visible_entries = self.viewport_rows.max(1);
        let end = (start + visible_entries).min(self.rows.len());
        if selected >= start && selected < end {
            return false;
        }
        let target = if selected < start {
            match self.first_selectable_row(start, true) {
                Some(pos) if pos < end => pos,
                _ => return false,
            }
        } else {
            match self.first_selectable_row(end - 1, false) {
                Some(pos) if pos >= start => pos,
                _ => return false,
            }
        };
        self.selected = Some(target);
        true
    }

    pub fn set_viewport_rows(&mut self, rows: usize) {
        self.viewport_rows = rows.max(1);
        self.ensure_visible();
    }

    /// Update the active image-grid column count (0 for list views).
    pub fn set_grid_columns(&mut self, columns: usize) {
        if self.grid_columns != columns {
            self.grid_columns = columns;
            self.ensure_visible();
        }
    }

    /// Record the chrome direction resolved at startup. Drives visual
    /// left/right movement in grid presets only; list and inspect navigation
    /// are unaffected.
    pub fn set_chrome_rtl(&mut self, rtl: bool) {
        self.chrome_rtl = rtl;
    }

    /// Whether the chrome is mirrored right-to-left.
    pub fn chrome_rtl(&self) -> bool {
        self.chrome_rtl
    }

    pub fn selected_row(&self) -> Option<&Row> {
        self.rows.get(self.selected?)
    }

    pub fn selected_entry(&self) -> Option<&Entry> {
        let row = self.selected_row()?;
        self.entries.get(row.entry)
    }

    pub fn selected_text(&self) -> Option<&str> {
        self.selected_row()
            .and_then(|row| self.entries.get(row.entry))
            .map(|entry| entry.text.as_str())
    }

    pub fn is_marked(&self, entry_index: usize) -> bool {
        self.marked.contains(&entry_index)
    }

    /// Whether this mode has an inspect view (images mode, added in M2).
    pub fn supports_inspect(&self) -> bool {
        self.mode.is_browser()
    }

    /// Whether the selected entry is an inspectable image (not a directory).
    pub fn selected_is_image(&self) -> bool {
        self.selected_entry().is_some_and(|entry| {
            entry
                .media
                .as_ref()
                .is_some_and(|media| !media.is_dir && media.format.is_some())
        })
    }

    pub fn inspect_active(&self) -> bool {
        self.inspect
    }

    pub fn toggle_inspect(&mut self) {
        if self.supports_inspect() && self.selected_is_image() {
            self.inspect = !self.inspect;
            if !self.inspect {
                self.menu = None;
                self.stop_slideshow();
                self.reset_inspect_view();
            }
        }
    }

    pub fn exit_inspect(&mut self) {
        self.inspect = false;
        self.menu = None;
        self.stop_slideshow();
        self.reset_inspect_view();
    }

    pub fn toggle_hud(&mut self) {
        self.hud_visible = !self.hud_visible;
    }

    /// Install the clipboard writer used by the inspect menu's Copy path
    /// action. Until this is called, copying reports "clipboard is not available".
    pub fn set_clipboard_hook(&mut self, hook: ClipboardHook) {
        self.clipboard_hook = Some(hook);
    }

    /// Copy `text` through the installed clipboard hook.
    pub fn copy_text(&self, text: &str) -> Result<(), String> {
        match &self.clipboard_hook {
            Some(hook) => hook(text),
            None => Err("clipboard is not available".to_string()),
        }
    }

    /// Show a transient status toast in the header.
    pub fn set_status(&mut self, text: impl Into<String>) {
        self.status = Some(StatusMessage { text: text.into() });
    }

    /// Clear any transient status toast.
    pub fn clear_status(&mut self) {
        self.status = None;
    }

    /// Text of the current status toast, if any.
    pub fn status_text(&self) -> Option<&str> {
        self.status.as_ref().map(|message| message.text.as_str())
    }

    /// Provide the wallpaper configuration used by in-place menu actions.
    pub fn set_wallpaper_config(&mut self, config: WallpaperConfig) {
        self.wallpaper_config = Some(config);
    }

    pub fn wallpaper_config(&self) -> Option<&WallpaperConfig> {
        self.wallpaper_config.as_ref()
    }

    /// Whether the inspect context menu is currently open.
    pub fn menu_open(&self) -> bool {
        self.menu.is_some()
    }

    fn selected_media_path(&self) -> Option<PathBuf> {
        self.selected_entry()
            .and_then(|entry| entry.media.as_ref())
            .map(|media| media.path.clone())
    }

    /// Build the context menu items for the current inspect image.
    fn context_menu_items(&self) -> Vec<MenuItem> {
        let mut items = vec![MenuItem::CopyPath, MenuItem::Open, MenuItem::ApplyWallpaper];
        items.push(MenuItem::ToggleFavorite);
        for slot in self.custom_actions.keys() {
            items.push(MenuItem::Custom(*slot));
        }
        items.push(MenuItem::Close);
        items
    }

    fn is_favorite_path(&self, path: &Path) -> bool {
        self.is_favorite(path)
    }

    /// Label of one menu item, reflecting the current favorite state.
    pub fn menu_item_label(&self, item: MenuItem) -> String {
        match item {
            MenuItem::CopyPath => "Copy path".to_string(),
            MenuItem::Open => "Open".to_string(),
            MenuItem::ApplyWallpaper => "Apply wallpaper".to_string(),
            MenuItem::ToggleFavorite => {
                let is_favorite = self
                    .selected_media_path()
                    .is_some_and(|path| self.is_favorite_path(&path));
                if is_favorite {
                    "Remove from favorites".to_string()
                } else {
                    "Add to favorites".to_string()
                }
            }
            MenuItem::Custom(slot) => format!("Custom {slot}"),
            MenuItem::Close => "Close".to_string(),
        }
    }

    /// Labels for the current context menu items, in display order (built
    /// from current state even when the menu is closed).
    pub fn menu_items(&self) -> Vec<String> {
        self.context_menu_items()
            .into_iter()
            .map(|item| self.menu_item_label(item))
            .collect()
    }

    /// Open the inspect context menu at `anchor` (buffer-pixel right-click
    /// position), or centred when `None`. Returns false when inspect is not
    /// active on an image.
    pub fn open_context_menu(&mut self, anchor: Option<(f32, f32)>) -> bool {
        if !self.inspect || !self.selected_is_image() {
            return false;
        }
        self.stop_slideshow();
        let items = self.context_menu_items();
        self.inspect_view.pan_drag = None;
        self.inspect_view.last_canvas_click = None;
        self.menu = Some(ContextMenu {
            items,
            selected: 0,
            anchor,
        });
        true
    }

    pub fn close_context_menu(&mut self) {
        self.menu = None;
    }

    /// Move the menu selection by `delta` with wrap-around.
    pub fn menu_move(&mut self, delta: i32) {
        let Some(menu) = self.menu.as_mut() else {
            return;
        };
        let len = menu.items.len();
        if len == 0 {
            return;
        }
        let current = menu.selected.min(len - 1) as i64;
        let next = (current + i64::from(delta)).rem_euclid(len as i64) as usize;
        menu.selected = next;
    }

    /// Set the menu highlight (pointer hover feedback).
    pub fn menu_set_selected(&mut self, index: usize) -> bool {
        let Some(menu) = self.menu.as_mut() else {
            return false;
        };
        if index >= menu.items.len() || menu.selected == index {
            return false;
        }
        menu.selected = index;
        true
    }

    pub fn menu_dismiss(&mut self) {
        self.close_context_menu();
    }

    /// Activate the menu item at `index` (or the selected item when `None`).
    /// The menu closes first; Close also exits inspect and resets zoom/pan.
    /// Favorite toggles in memory and keeps inspect open.
    pub fn menu_activate(&mut self, index: Option<usize>) -> Outcome {
        let Some(menu) = self.menu.take() else {
            return Outcome::Continue;
        };
        let chosen = index.unwrap_or(menu.selected);
        let Some(item) = menu.items.get(chosen).copied() else {
            return Outcome::Continue;
        };
        match item {
            MenuItem::CopyPath => match self.selected_media_path() {
                Some(path) => Outcome::InPlace(InPlaceAction::CopyPath(path)),
                None => Outcome::Continue,
            },
            MenuItem::Open => match self.selected_media_path() {
                Some(path) => Outcome::InPlace(InPlaceAction::Open(path)),
                None => Outcome::Continue,
            },
            MenuItem::ApplyWallpaper => match self.selected_media_path() {
                Some(path) => Outcome::InPlace(InPlaceAction::ApplyWallpaper(path)),
                None => Outcome::Continue,
            },
            MenuItem::ToggleFavorite => {
                if let Some(path) = self.selected_media_path() {
                    self.favorite_toggle_path(&path);
                }
                Outcome::Continue
            }
            MenuItem::Custom(slot) => match self.selected_media_path() {
                Some(path) => {
                    let _ = path;
                    Outcome::InPlace(InPlaceAction::Custom(slot))
                }
                None => Outcome::Continue,
            },
            MenuItem::Close => {
                self.exit_inspect();
                Outcome::Continue
            }
        }
    }

    // --- Inspect zoom / pan state ------------------------------------------

    fn inspect_view_is_current(&self) -> bool {
        self.inspect_view.zoom_row.is_some() && self.inspect_view.zoom_row == self.selected
    }

    /// Effective zoom factor (1.0 at fit, including after a selection change).
    pub fn inspect_zoom(&self) -> f32 {
        if self.inspect_view_is_current() {
            hit::clamp_inspect_zoom(self.inspect_view.zoom)
        } else {
            hit::INSPECT_ZOOM_MIN
        }
    }

    /// Effective pan offset from the canvas centre, in buffer pixels.
    pub fn inspect_pan(&self) -> (f32, f32) {
        if self.inspect_view_is_current() {
            self.inspect_view.pan
        } else {
            (0.0, 0.0)
        }
    }

    /// Drop any zoom/pan, drag and double-click state so the next inspect view
    /// starts at fit. Called when leaving inspect.
    pub fn reset_inspect_view(&mut self) {
        self.inspect_view = InspectView::default();
    }

    /// Record the inspect canvas rect and fitted image size so keyboard zoom
    /// and pan actions (which carry no geometry) can reuse the current frame's
    /// layout. Called by the renderer/pointer layer.
    pub fn set_inspect_geometry(&mut self, canvas: Rect, fit: (f32, f32)) {
        self.last_inspect_canvas = canvas;
        self.last_inspect_fit = fit;
    }

    fn inspect_canvas_hint(&self) -> Rect {
        self.last_inspect_canvas
    }

    fn inspect_fit_hint(&self) -> (f32, f32) {
        self.last_inspect_fit
    }

    /// Reset the current image's zoom/pan to fit without leaving inspect.
    pub fn reset_inspect_zoom(&mut self) {
        let row = self.selected;
        self.inspect_view = InspectView {
            zoom_row: row,
            ..InspectView::default()
        };
    }

    fn store_inspect_view(&mut self, zoom: f32, pan: (f32, f32)) {
        let row = self.selected;
        self.inspect_view.zoom = zoom;
        self.inspect_view.pan = pan;
        self.inspect_view.zoom_row = row;
    }

    /// Zoom by `notches` (positive = zoom in) anchored at `pointer` (buffer px);
    /// `canvas` and `fit` are the inspect canvas rect and fitted image size.
    pub fn inspect_wheel(
        &mut self,
        notches: f32,
        pointer: (f32, f32),
        canvas: Rect,
        fit: (f32, f32),
    ) {
        if !self.inspect || !notches.is_finite() || notches == 0.0 {
            return;
        }
        let zoom = self.inspect_zoom();
        let pan = self.inspect_pan();
        let new_zoom = hit::clamp_inspect_zoom(zoom * hit::INSPECT_ZOOM_STEP.powf(notches));
        let anchor = (
            pointer.0 - canvas.x - canvas.w / 2.0,
            pointer.1 - canvas.y - canvas.h / 2.0,
        );
        let (zoom, pan) =
            hit::zoom_inspect_at(zoom, pan, new_zoom, anchor, fit, (canvas.w, canvas.h));
        self.store_inspect_view(zoom, pan);
    }

    /// Zoom anchored at the canvas centre (keyboard fallback).
    pub fn inspect_zoom_by(&mut self, notches: f32, canvas: Rect, fit: (f32, f32)) {
        let centre = (canvas.x + canvas.w / 2.0, canvas.y + canvas.h / 2.0);
        self.inspect_wheel(notches, centre, canvas, fit);
    }

    /// Pan the zoomed image by `(dx, dy)` buffer pixels (keyboard pan).
    pub fn inspect_pan_by(&mut self, dx: f32, dy: f32, fit: (f32, f32), canvas: Rect) {
        if !self.inspect || self.inspect_zoom() <= hit::INSPECT_ZOOM_MIN {
            return;
        }
        let zoom = self.inspect_zoom();
        let pan = self.inspect_pan();
        let pan = hit::clamp_inspect_pan((pan.0 + dx, pan.1 + dy), zoom, fit, (canvas.w, canvas.h));
        self.store_inspect_view(zoom, pan);
    }

    /// Handle a left press on the inspect canvas: a second press within
    /// `double_click_ms` near the previous press resets to fit; otherwise it
    /// starts a pan drag. `slop` is the max buffer-pixel distance for a double
    /// click.
    pub fn inspect_pointer_press(
        &mut self,
        pos: (f32, f32),
        now: Instant,
        canvas: Rect,
        fit: (f32, f32),
        double_click_ms: u64,
        slop: f32,
    ) -> InspectPress {
        let double = self
            .inspect_view
            .last_canvas_click
            .is_some_and(|(last, last_pos)| {
                now.saturating_duration_since(last)
                    <= std::time::Duration::from_millis(double_click_ms)
                    && (pos.0 - last_pos.0).abs() <= slop
                    && (pos.1 - last_pos.1).abs() <= slop
            });
        if double {
            self.inspect_view.last_canvas_click = None;
            self.inspect_view.pan_drag = None;
            self.reset_inspect_zoom();
            return InspectPress::DoubleClickReset;
        }
        self.inspect_view.last_canvas_click = Some((now, pos));
        self.inspect_view.pan_drag = Some(pos);
        let _ = (canvas, fit);
        InspectPress::DragStarted
    }

    /// Update an in-progress pan drag. Returns true when the pan changed.
    pub fn inspect_pointer_motion(
        &mut self,
        pos: (f32, f32),
        canvas: Rect,
        fit: (f32, f32),
    ) -> bool {
        let Some(last) = self.inspect_view.pan_drag else {
            return false;
        };
        if !self.inspect || self.inspect_zoom() <= hit::INSPECT_ZOOM_MIN {
            self.inspect_view.pan_drag = Some(pos);
            return false;
        }
        let zoom = self.inspect_zoom();
        let pan = self.inspect_pan();
        let wanted = (pan.0 + pos.0 - last.0, pan.1 + pos.1 - last.1);
        let clamped = hit::clamp_inspect_pan(wanted, zoom, fit, (canvas.w, canvas.h));
        self.inspect_view.pan_drag = Some(pos);
        if clamped != pan {
            self.store_inspect_view(zoom, clamped);
            true
        } else {
            false
        }
    }

    pub fn inspect_pointer_release(&mut self) {
        self.inspect_view.pan_drag = None;
    }

    /// Whether a pan drag is currently in progress (Grabbing cursor).
    pub fn inspect_pan_active(&self) -> bool {
        self.inspect_view.pan_drag.is_some()
    }

    /// Show or hide dotfiles in the filebrowser without reloading the window.
    pub fn toggle_hidden(&mut self) {
        if self.mode != ModeId::Filebrowser {
            return;
        }
        self.show_hidden = !self.show_hidden;
        self.recompute();
    }

    pub fn set_current_dir(&mut self, dir: Option<PathBuf>) {
        self.current_dir = dir;
    }

    /// Set the configured favorites base; the effective list is rebuilt by
    /// merging the currently applied overlay.
    pub fn set_favorites(&mut self, favorites: Vec<PathBuf>) {
        self.favorite_base = favorites;
        self.favorites = favorites::merge(&self.favorite_base, &self.favorite_overlay);
    }

    /// Apply the state overlay (added paths and tombstones) on top of the
    /// configured base. Does not alter the dirty flag.
    pub fn apply_favorites_overlay(&mut self, overlay: FavoritesOverlay) {
        self.favorite_overlay = overlay;
        self.favorites = favorites::merge(&self.favorite_base, &self.favorite_overlay);
    }

    /// Whether path is in the effective favorites list.
    pub fn is_favorite(&self, path: &Path) -> bool {
        self.favorites.iter().any(|fav| fav == path)
    }

    /// Add the selected image/directory to favorites. No-op outside browser
    /// modes or when already effective. Returns true when the overlay changed.
    pub fn favorite_add_selected(&mut self) -> bool {
        if !self.mode.is_browser() {
            return false;
        }
        let Some(path) = self.selected_media_path() else {
            return false;
        };
        self.favorite_add_path(&path)
    }

    /// Remove the selected image/directory from favorites. No-op outside
    /// browser modes or when not effective. Returns true when the overlay changed.
    pub fn favorite_remove_selected(&mut self) -> bool {
        if !self.mode.is_browser() {
            return false;
        }
        let Some(path) = self.selected_media_path() else {
            return false;
        };
        self.favorite_remove_path(&path)
    }

    /// Toggle favorite membership for path (inspect menu action). Returns the
    /// new membership; the overlay is marked dirty when it changed.
    pub fn favorite_toggle_path(&mut self, path: &Path) -> bool {
        if self.is_favorite(path) {
            self.favorite_remove_path(path);
            false
        } else {
            self.favorite_add_path(path);
            true
        }
    }

    pub fn favorites_dirty(&self) -> bool {
        self.favorites_dirty
    }

    /// Take and clear the pending-save flag.
    pub fn take_favorites_dirty(&mut self) -> bool {
        std::mem::take(&mut self.favorites_dirty)
    }

    /// Current base list and overlay, for persistence.
    pub fn favorites_snapshot(&self) -> (Vec<PathBuf>, FavoritesOverlay) {
        (self.favorite_base.clone(), self.favorite_overlay.clone())
    }

    fn favorite_add_path(&mut self, path: &Path) -> bool {
        if self.is_favorite(path) {
            return false;
        }
        if !self.favorite_overlay.add(path) {
            return false;
        }
        self.favorites_dirty = true;
        self.refresh_favorites_rows();
        true
    }

    fn favorite_remove_path(&mut self, path: &Path) -> bool {
        if !self.is_favorite(path) {
            return false;
        }
        if !self.favorite_overlay.remove(path) {
            return false;
        }
        self.favorites_dirty = true;
        self.refresh_favorites_rows();
        true
    }

    /// Rebuild the effective list and rows after an overlay mutation while
    /// keeping the current selection when that row is still selectable.
    fn refresh_favorites_rows(&mut self) {
        self.favorites = favorites::merge(&self.favorite_base, &self.favorite_overlay);
        let selected = self.selected;
        self.rebuild_rows();
        if let Some(row) = selected.filter(|&row| {
            self.rows
                .get(row)
                .is_some_and(|r| self.entries[r.entry].selectable)
        }) {
            self.selected = Some(row);
            self.ensure_visible();
        } else {
            self.select_first();
        }
    }

    /// Cached local mtime ("YYYY-MM-DD HH:MM") of the selected entry; rebuilds
    /// the formatted string only when (row, entry, modified_secs) changes.
    pub fn hud_mtime_text(&self) -> Option<String> {
        let selected = self.selected?;
        let row = self.rows.get(selected)?;
        let entry = self.entries.get(row.entry)?;
        let modified = entry.media.as_ref().and_then(|media| media.modified_secs);
        let key = (Some(selected), row.entry, modified.unwrap_or(u64::MAX));
        {
            let cache = self.hud_mtime.borrow();
            if cache.key == Some(key) {
                return cache.text.clone();
            }
        }
        let text = modified.map(|secs| {
            let secs = i64::try_from(secs).unwrap_or(i64::MAX);
            format_timestamp_local(secs)
        });
        let mut cache = self.hud_mtime.borrow_mut();
        cache.key = Some(key);
        cache.text = text.clone();
        text
    }

    // --- Slideshow state ------------------------------------------------

    /// Set the advance interval (clamped to the config range). An active run
    /// keeps running and is rescheduled from now with the new interval.
    pub fn set_slideshow_interval(&mut self, interval: Duration) {
        let interval = crate::config::clamp_slideshow_interval(interval);
        self.slideshow.interval = interval;
        if self.slideshow.active {
            self.slideshow.next_due = Some(Instant::now() + interval);
        }
    }

    pub fn slideshow_active(&self) -> bool {
        self.slideshow.active
    }

    /// Next instant at which the slideshow should advance while active.
    pub fn slideshow_deadline(&self) -> Option<Instant> {
        if self.slideshow.active {
            self.slideshow.next_due
        } else {
            None
        }
    }

    pub fn slideshow_due(&self, now: Instant) -> bool {
        self.slideshow.active
            && self
                .slideshow
                .next_due
                .is_some_and(|deadline| now >= deadline)
    }

    /// Start a slideshow in a browser mode when a selectable row exists; stop
    /// it when already active. Returns whether it is active afterwards.
    pub fn toggle_slideshow(&mut self, now: Instant) -> bool {
        if self.slideshow.active {
            self.stop_slideshow();
            return false;
        }
        if !self.mode.is_browser() || self.first_selectable_row(0, true).is_none() {
            return false;
        }
        if self.inspect && !self.selected_is_image() {
            return false;
        }
        self.slideshow.active = true;
        self.slideshow.next_due = Some(now + self.slideshow.interval);
        true
    }

    /// Stop the slideshow and clear its deadline. Returns true when it was active.
    pub fn stop_slideshow(&mut self) -> bool {
        let was_active = self.slideshow.active;
        self.slideshow.active = false;
        self.slideshow.next_due = None;
        was_active
    }

    /// Advance the slideshow when due. One advance per call; wraps from the
    /// last selectable row to the first. Returns the new selected image path
    /// when the new row is an inspectable image, else None.
    pub fn slideshow_poll(&mut self, now: Instant) -> Option<PathBuf> {
        if !self.slideshow.active {
            return None;
        }
        let due = self.slideshow.next_due?;
        if now < due {
            return None;
        }
        // Fixed delay: the next advance is measured from this tick.
        self.slideshow.next_due = Some(now + self.slideshow.interval);
        let target = self.slideshow_target_row()?;
        self.selected = Some(target);
        self.ensure_visible();
        let entry = self
            .rows
            .get(target)
            .and_then(|row| self.entries.get(row.entry))?;
        entry.media.as_ref().and_then(|media| {
            if !media.is_dir && media.format.is_some() {
                Some(media.path.clone())
            } else {
                None
            }
        })
    }

    /// Next selectable row after the current selection, wrapping around. In
    /// inspect only inspectable images qualify.
    fn slideshow_target_row(&self) -> Option<usize> {
        let len = self.rows.len();
        if len == 0 {
            return None;
        }
        let start = match self.selected {
            Some(row) if row < len => row,
            _ => len - 1,
        };
        (1..=len).find_map(|step| {
            let row = (start + step) % len;
            let entry = self.rows.get(row).and_then(|r| self.entries.get(r.entry))?;
            if !entry.selectable {
                return None;
            }
            if self.inspect {
                let inspectable = entry
                    .media
                    .as_ref()
                    .is_some_and(|media| !media.is_dir && media.format.is_some());
                if !inspectable {
                    return None;
                }
            }
            Some(row)
        })
    }

    pub fn set_cycle_modes(&mut self, enabled: bool) {
        self.cycle_modes = enabled;
    }

    pub fn set_custom_actions(&mut self, actions: BTreeMap<u8, CommandTemplate>) {
        self.custom_actions = actions;
    }

    pub fn custom_action(&self, slot: u8) -> Option<&CommandTemplate> {
        self.custom_actions.get(&slot)
    }

    pub fn set_mode_tabs(&mut self, tabs: Vec<String>, index: usize) {
        self.mode_tabs = tabs;
        self.mode_tab_index = index;
    }

    pub fn set_mode_badges(&mut self, enabled: bool) {
        self.show_mode_badges = enabled;
    }

    pub fn set_show_app_id_badges(&mut self, enabled: bool) {
        self.show_app_id_badges = enabled;
    }

    pub fn set_script_command(&mut self, command: Option<CommandTemplate>) {
        self.script_command = command;
    }

    /// Select the row whose entry matches `text` and `info`, if present.
    pub fn select_matching(&mut self, text: &str, info: Option<&str>) -> bool {
        if let Some(position) = self.rows.iter().position(|row| {
            let entry = &self.entries[row.entry];
            entry.text == text && entry.info.as_deref() == info
        }) {
            self.selected = Some(position);
            self.ensure_visible();
            true
        } else {
            false
        }
    }

    /// Accept the selected entry, forcing a terminal launch when possible.
    pub fn accept_terminal(&self) -> Outcome {
        if let Some(entry) = self.selected_entry() {
            if entry.selectable {
                if let Action::Launch(mut spec) = entry.action.clone() {
                    spec.terminal = true;
                    return Outcome::Accept(Selection::Launch {
                        spec,
                        frecency_key: entry.frecency_key.clone(),
                    });
                }
            }
        }
        Outcome::Continue
    }

    /// Parent of the directory currently shown in the filebrowser.
    pub fn parent_directory(&self) -> Option<PathBuf> {
        if self.mode != ModeId::Filebrowser {
            return None;
        }
        self.current_dir
            .as_ref()
            .and_then(|dir| dir.parent().map(|parent| parent.to_path_buf()))
    }

    /// Set the sort order and rebuild the visible list.
    pub fn set_sort(&mut self, sort: Option<SortMode>) {
        self.sort = sort;
        self.recompute();
    }

    /// Advance to the next sort mode (used by the sort-next keybinding).
    pub fn cycle_sort(&mut self) {
        if self.sort.is_none() && !self.mode.is_browser() {
            return;
        }
        let next = self.sort.unwrap_or(SortMode::Name).next();
        self.sort = Some(next);
        self.recompute();
    }

    /// Rows currently visible in the viewport: (start, end) indexes into `rows`.
    pub fn window(&self) -> (usize, usize) {
        let start = self.scroll.min(self.rows.len());
        let end = (start + self.viewport_rows).min(self.rows.len());
        (start, end)
    }

    pub fn move_down(&mut self) {
        let Some(current) = self.selected else {
            self.select_first();
            return;
        };
        // In an image grid Down moves one full row (by the column count);
        // in list views it moves one item.
        let step = if self.grid_columns > 1 {
            self.grid_columns
        } else {
            1
        };
        let target = current.saturating_add(step);
        if target < self.rows.len() {
            // If no selectable row exists below, keep the current selection.
            if let Some(pos) = self.first_selectable_row(target, true) {
                self.selected = Some(pos);
                self.ensure_visible();
            }
        }
    }

    pub fn move_up(&mut self) {
        let Some(current) = self.selected else {
            self.select_first();
            return;
        };
        let step = if self.grid_columns > 1 {
            self.grid_columns
        } else {
            1
        };
        if current >= step {
            if let Some(pos) = self.first_selectable_row(current - step, false) {
                self.selected = Some(pos);
                self.ensure_visible();
            }
        }
    }

    /// Move one cell left in a grid; in list/inspect views this behaves like
    /// the previous item.
    pub fn move_left(&mut self) {
        if self.grid_columns <= 1 {
            self.move_up();
            return;
        }
        // In an RTL grid the next logical item is visually to the left.
        if self.chrome_rtl {
            self.move_grid_forward();
        } else {
            self.move_grid_backward();
        }
    }

    /// Move one cell right in a grid; in list/inspect views this behaves like
    /// the next item.
    pub fn move_right(&mut self) {
        if self.grid_columns <= 1 {
            self.move_down();
            return;
        }
        // In an RTL grid the previous logical item is visually to the right.
        if self.chrome_rtl {
            self.move_grid_backward();
        } else {
            self.move_grid_forward();
        }
    }

    /// Visual forward step in a grid: next selectable row in reading order,
    /// skipping unselectable rows.
    fn move_grid_forward(&mut self) {
        let Some(current) = self.selected else {
            self.select_first();
            return;
        };
        if current + 1 < self.rows.len() {
            if let Some(pos) = self.first_selectable_row(current + 1, true) {
                self.selected = Some(pos);
                self.ensure_visible();
            }
        }
    }

    /// Visual backward step in a grid: previous selectable row in reading
    /// order, skipping unselectable rows.
    fn move_grid_backward(&mut self) {
        let Some(current) = self.selected else {
            self.select_first();
            return;
        };
        if current > 0 {
            if let Some(pos) = self.first_selectable_row(current - 1, false) {
                self.selected = Some(pos);
                self.ensure_visible();
            }
        }
    }

    pub fn page_down(&mut self) {
        let Some(current) = self.selected else {
            self.select_first();
            return;
        };
        let target = (current + self.viewport_rows.max(1)).min(self.rows.len().saturating_sub(1));
        if let Some(pos) = self.first_selectable_row(target, true) {
            self.selected = Some(pos);
            self.ensure_visible();
        }
    }

    pub fn page_up(&mut self) {
        let Some(current) = self.selected else {
            self.select_first();
            return;
        };
        let target = current.saturating_sub(self.viewport_rows.max(1));
        if let Some(pos) = self.first_selectable_row(target, false) {
            self.selected = Some(pos);
            self.ensure_visible();
        }
    }

    pub fn select_first_row(&mut self) {
        if let Some(pos) = self.first_selectable_row(0, true) {
            self.selected = Some(pos);
            self.scroll = 0;
            self.ensure_visible();
        }
    }

    pub fn select_last_row(&mut self) {
        if let Some(pos) = self.first_selectable_row(self.rows.len().saturating_sub(1), false) {
            self.selected = Some(pos);
            self.ensure_visible();
        }
    }

    pub fn toggle_mark_current(&mut self) {
        self.mark_anchor = self.selected;
        if let Some(entry_idx) = self.selected_row().map(|row| row.entry) {
            if self.entries[entry_idx].selectable && !self.marked.insert(entry_idx) {
                self.marked.remove(&entry_idx);
            }
        }
        self.move_down();
    }

    /// Remove every mark and reset the Shift+click range anchor.
    pub fn clear_marks(&mut self) {
        self.marked.clear();
        self.mark_anchor = None;
    }

    /// Mark or unmark one entry index (used by window rebuilds to restore
    /// marks by window key).
    pub fn set_marked(&mut self, entry_index: usize, marked: bool) {
        if marked {
            self.marked.insert(entry_index);
        } else {
            self.marked.remove(&entry_index);
        }
    }

    /// Marked selectable entry indexes in current row order. Hidden marked
    /// rows are not returned.
    pub fn marked_entries_in_row_order(&self) -> Vec<usize> {
        self.rows
            .iter()
            .map(|row| row.entry)
            .filter(|&entry| self.marked.contains(&entry) && self.entries[entry].selectable)
            .collect()
    }

    /// Ctrl+click: toggle the mark on `row` without moving the selection.
    /// Returns true when a selectable row was toggled.
    pub fn toggle_mark_row(&mut self, row: usize) -> bool {
        let Some(entry_idx) = self.rows.get(row).map(|r| r.entry) else {
            return false;
        };
        if !self.entries[entry_idx].selectable {
            return false;
        }
        if !self.marked.insert(entry_idx) {
            self.marked.remove(&entry_idx);
        }
        self.mark_anchor = Some(row);
        true
    }

    /// Shift+click: mark every selectable row between the anchor and `row`
    /// (insert only, never unmark). Returns true when a mark was added.
    pub fn mark_range_to(&mut self, row: usize) -> bool {
        if row >= self.rows.len() {
            return false;
        }
        let anchor = self
            .mark_anchor
            .or(self.selected)
            .unwrap_or(row)
            .min(self.rows.len() - 1);
        let (start, end) = if anchor <= row {
            (anchor, row)
        } else {
            (row, anchor)
        };
        let mut changed = false;
        for r in start..=end {
            let entry_idx = self.rows[r].entry;
            if self.entries[entry_idx].selectable {
                changed |= self.marked.insert(entry_idx);
            }
        }
        self.mark_anchor = Some(row);
        changed
    }

    /// Turn the marked rows into one acceptance outcome (Enter). Marked
    /// entries are mapped by action in row order: dmenu rows are merged into
    /// one `Selection::Dmenu`; directories are skipped unless the only mapped
    /// item is a single directory; mixed kinds are not batched (Q4: the first
    /// mapped item's kind wins and the rest are dropped).
    fn marked_selection(&self) -> Option<Outcome> {
        enum Mapped {
            Dmenu(DmenuItem),
            Item(Selection),
            Dir(PathBuf),
        }
        fn kind(selection: &Selection) -> u8 {
            match selection {
                Selection::Dmenu(_) => 0,
                Selection::Launch { .. } => 1,
                Selection::Wallpaper { .. } => 2,
                Selection::Window(_) => 3,
                Selection::Batch(_) => 4,
            }
        }
        let mut mapped: Vec<Mapped> = Vec::new();
        for entry_idx in self.marked_entries_in_row_order() {
            let entry = &self.entries[entry_idx];
            match &entry.action {
                Action::Dmenu => mapped.push(Mapped::Dmenu(DmenuItem {
                    text: entry.text.clone(),
                    index: Some(entry.source_index),
                    info: entry.info.clone(),
                })),
                Action::Launch(spec) => mapped.push(Mapped::Item(Selection::Launch {
                    spec: spec.clone(),
                    frecency_key: entry.frecency_key.clone(),
                })),
                Action::Wallpaper(path) => mapped.push(Mapped::Item(Selection::Wallpaper {
                    path: path.clone(),
                    output: None,
                })),
                Action::Window(key) => mapped.push(Mapped::Item(Selection::Window(key.clone()))),
                Action::OpenDirectory(path) => mapped.push(Mapped::Dir(path.clone())),
                Action::None => {}
            }
        }
        if mapped.is_empty() {
            return None;
        }
        // A marked directory only navigates when it is the sole mapped item.
        if mapped.iter().all(|m| matches!(m, Mapped::Dir(_))) {
            return match mapped.as_slice() {
                [Mapped::Dir(path)] => Some(Outcome::Navigate(path.clone())),
                _ => None,
            };
        }
        mapped.retain(|m| !matches!(m, Mapped::Dir(_)));
        // Dmenu rows (dmenu/script modes) always merge into one Dmenu payload.
        if mapped.iter().all(|m| matches!(m, Mapped::Dmenu(_))) {
            let items = mapped
                .into_iter()
                .filter_map(|m| match m {
                    Mapped::Dmenu(item) => Some(item),
                    _ => None,
                })
                .collect();
            return Some(Outcome::Accept(Selection::Dmenu(items)));
        }
        // Q4: no mixed-mode batch; accept only items of the first mapped kind.
        let first_kind = match &mapped[0] {
            Mapped::Dmenu(_) => {
                let items: Vec<DmenuItem> = mapped
                    .into_iter()
                    .filter_map(|m| match m {
                        Mapped::Dmenu(item) => Some(item),
                        _ => None,
                    })
                    .collect();
                return (!items.is_empty()).then_some(Outcome::Accept(Selection::Dmenu(items)));
            }
            Mapped::Item(selection) => kind(selection),
            Mapped::Dir(_) => 0,
        };
        let mut items: Vec<Selection> = mapped
            .into_iter()
            .filter_map(|m| match m {
                Mapped::Item(selection) if kind(&selection) == first_kind => Some(selection),
                _ => None,
            })
            .collect();
        match items.len() {
            0 => None,
            1 => items.pop().map(Outcome::Accept),
            _ => Some(Outcome::Accept(Selection::Batch(items))),
        }
    }

    fn accept_dmenu(&self) -> Outcome {
        if self.multi_select && !self.marked.is_empty() {
            if let Some(outcome) = self.marked_selection() {
                return outcome;
            }
        }

        if let Some(entry) = self.selected_entry() {
            if entry.selectable {
                return match &entry.action {
                    Action::Dmenu => Outcome::Accept(Selection::Dmenu(vec![DmenuItem {
                        text: entry.text.clone(),
                        index: Some(entry.source_index),
                        info: entry.info.clone(),
                    }])),
                    Action::Launch(spec) => Outcome::Accept(Selection::Launch {
                        spec: spec.clone(),
                        frecency_key: entry.frecency_key.clone(),
                    }),
                    Action::OpenDirectory(path) => Outcome::Navigate(path.clone()),
                    Action::Wallpaper(path) => Outcome::Accept(Selection::Wallpaper {
                        path: path.clone(),
                        output: None,
                    }),
                    Action::Window(key) => Outcome::Accept(Selection::Window(key.clone())),
                    Action::None => Outcome::Continue,
                };
            }
        }

        // Custom input is accepted in dmenu mode unless --only-match is set.
        if self.mode == ModeId::Dmenu && !self.only_match && !self.input.is_empty() {
            return Outcome::Accept(Selection::Dmenu(vec![DmenuItem {
                text: self.input.clone(),
                index: None,
                info: None,
            }]));
        }
        Outcome::Continue
    }

    /// Navigation actions shared by the inspect view and the regular list/grid
    /// view. Returns `None` for actions that are not navigation.
    fn navigation_action(&mut self, action: KeyAction) -> Option<Outcome> {
        let stop = matches!(
            action,
            KeyAction::Up
                | KeyAction::Down
                | KeyAction::Left
                | KeyAction::Right
                | KeyAction::PageUp
                | KeyAction::PageDown
                | KeyAction::Home
                | KeyAction::End
                | KeyAction::Accept
        );
        if stop {
            self.stop_slideshow();
        }
        Some(match action {
            KeyAction::Up => {
                self.move_up();
                Outcome::Continue
            }
            KeyAction::Down => {
                self.move_down();
                Outcome::Continue
            }
            KeyAction::Left => {
                self.move_left();
                Outcome::Continue
            }
            KeyAction::Right => {
                self.move_right();
                Outcome::Continue
            }
            KeyAction::PageUp => {
                self.page_up();
                Outcome::Continue
            }
            KeyAction::PageDown => {
                self.page_down();
                Outcome::Continue
            }
            KeyAction::Home => {
                self.select_first_row();
                Outcome::Continue
            }
            KeyAction::End => {
                self.select_last_row();
                Outcome::Continue
            }
            KeyAction::Accept => self.accept_dmenu(),
            _ => return None,
        })
    }

    /// Accept the current entry in a terminal: toggles a mark in multi-select,
    /// runs run/combi-run entries in a terminal, and otherwise acts like Accept.
    fn accept_terminal_action(&mut self) -> Outcome {
        if self.multi_select {
            self.toggle_mark_current();
            return Outcome::Continue;
        }
        let run_entry = self.mode == ModeId::Run
            || (self.mode == ModeId::Combi
                && self
                    .selected_entry()
                    .is_some_and(|entry| entry.origin == ModeId::Run));
        if run_entry {
            let outcome = self.accept_terminal();
            if outcome != Outcome::Continue {
                return outcome;
            }
        }
        self.accept_dmenu()
    }

    /// Navigate to the configured favorite `n`. Only the media browsers have a
    /// directory list; a non-directory favorite (file or missing path) in the
    /// filebrowser resolves to its parent directory. Other modes ignore favorite
    /// actions.
    fn favorite_outcome(&self, n: u8) -> Outcome {
        if !self.mode.is_browser() {
            return Outcome::Continue;
        }
        let Some(path) = self.favorites.get(n.saturating_sub(1) as usize) else {
            return Outcome::Continue;
        };
        if self.mode == ModeId::Filebrowser && !path.is_dir() {
            if let Some(parent) = path
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
            {
                return Outcome::Navigate(parent.to_path_buf());
            }
            return Outcome::Continue;
        }
        Outcome::Navigate(path.clone())
    }

    pub fn handle_action(&mut self, action: KeyAction) -> Outcome {
        if matches!(action, KeyAction::Accept | KeyAction::Cancel) {
            self.stop_slideshow();
        }
        self.clear_status();
        if self.inspect {
            if self.menu.is_some() {
                return match action {
                    KeyAction::Up => {
                        self.menu_move(-1);
                        Outcome::Continue
                    }
                    KeyAction::Down => {
                        self.menu_move(1);
                        Outcome::Continue
                    }
                    KeyAction::Accept => self.menu_activate(None),
                    KeyAction::Cancel | KeyAction::ContextMenu => {
                        self.menu_dismiss();
                        Outcome::Continue
                    }
                    _ => Outcome::Continue,
                };
            }
            if let Some(outcome) = self.navigation_action(action) {
                return outcome;
            }
            return match action {
                KeyAction::InspectUp => {
                    self.move_up();
                    Outcome::Continue
                }
                KeyAction::InspectDown => {
                    self.move_down();
                    Outcome::Continue
                }
                KeyAction::InspectHud => {
                    self.toggle_hud();
                    Outcome::Continue
                }
                KeyAction::AcceptTerminal => self.accept_terminal_action(),
                KeyAction::Slideshow => {
                    self.toggle_slideshow(Instant::now());
                    Outcome::Continue
                }
                KeyAction::FavoriteAdd => {
                    self.favorite_add_selected();
                    Outcome::Continue
                }
                KeyAction::FavoriteRemove => {
                    self.favorite_remove_selected();
                    Outcome::Continue
                }
                KeyAction::ContextMenu => {
                    self.open_context_menu(None);
                    Outcome::Continue
                }
                KeyAction::InspectZoomIn => {
                    self.inspect_zoom_by(1.0, self.inspect_canvas_hint(), self.inspect_fit_hint());
                    Outcome::Continue
                }
                KeyAction::InspectZoomOut => {
                    self.inspect_zoom_by(-1.0, self.inspect_canvas_hint(), self.inspect_fit_hint());
                    Outcome::Continue
                }
                KeyAction::InspectZoomReset => {
                    self.reset_inspect_zoom();
                    Outcome::Continue
                }
                KeyAction::InspectPanLeft => {
                    let (canvas, fit) = (self.inspect_canvas_hint(), self.inspect_fit_hint());
                    self.inspect_pan_by(-canvas.w * 0.05, 0.0, fit, canvas);
                    Outcome::Continue
                }
                KeyAction::InspectPanRight => {
                    let (canvas, fit) = (self.inspect_canvas_hint(), self.inspect_fit_hint());
                    self.inspect_pan_by(canvas.w * 0.05, 0.0, fit, canvas);
                    Outcome::Continue
                }
                KeyAction::InspectPanUp => {
                    let (canvas, fit) = (self.inspect_canvas_hint(), self.inspect_fit_hint());
                    self.inspect_pan_by(0.0, -canvas.h * 0.05, fit, canvas);
                    Outcome::Continue
                }
                KeyAction::InspectPanDown => {
                    let (canvas, fit) = (self.inspect_canvas_hint(), self.inspect_fit_hint());
                    self.inspect_pan_by(0.0, canvas.h * 0.05, fit, canvas);
                    Outcome::Continue
                }
                KeyAction::Cancel | KeyAction::Inspect => {
                    self.exit_inspect();
                    Outcome::Continue
                }
                _ => Outcome::Continue,
            };
        }
        // Filebrowser Left at an empty query walks up to the parent directory;
        // handled here (not in wayland) so remapping Left keeps working.
        if action == KeyAction::Left && self.mode == ModeId::Filebrowser && self.input.is_empty() {
            if let Some(parent) = self.parent_directory() {
                return Outcome::Navigate(parent);
            }
        }
        if let Some(outcome) = self.navigation_action(action) {
            return outcome;
        }
        match action {
            KeyAction::Cancel => Outcome::Cancel,
            KeyAction::Inspect => {
                self.toggle_inspect();
                Outcome::Continue
            }
            KeyAction::SortNext => {
                self.cycle_sort();
                Outcome::Continue
            }
            KeyAction::ToggleHidden => {
                self.toggle_hidden();
                Outcome::Continue
            }
            KeyAction::ToggleMark => {
                if self.multi_select {
                    self.toggle_mark_current();
                }
                Outcome::Continue
            }
            // Window close/minimize are intercepted in the window layer; these
            // arms keep the actions harmless in other modes and the inspect view.
            KeyAction::WindowClose | KeyAction::WindowMinimize => Outcome::Continue,
            KeyAction::Favorite(n) => self.favorite_outcome(n),
            KeyAction::Slideshow => {
                self.toggle_slideshow(Instant::now());
                Outcome::Continue
            }
            KeyAction::FavoriteAdd => {
                self.favorite_add_selected();
                Outcome::Continue
            }
            KeyAction::FavoriteRemove => {
                self.favorite_remove_selected();
                Outcome::Continue
            }
            KeyAction::AcceptTerminal => self.accept_terminal_action(),
            KeyAction::InspectUp | KeyAction::InspectDown | KeyAction::InspectHud => {
                Outcome::Continue
            }
            KeyAction::ModeNext | KeyAction::ModePrev | KeyAction::Custom(_) => Outcome::Continue,
            // Right-click / Menu key opens the inspect context menu only when
            // inspect is active on an image (handled in the inspect branch).
            KeyAction::ContextMenu => Outcome::Continue,
            // Navigation actions were already handled by `navigation_action`.
            _ => Outcome::Continue,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::{CommandSpec, Entry, ModeId};
    use crate::keybind::Action as KeyAction;

    fn dmenu_entries(names: &[&str]) -> Vec<Entry> {
        names
            .iter()
            .enumerate()
            .map(|(i, name)| Entry {
                text: name.to_string(),
                extra: None,
                info: Some(format!("info-{i}")),
                icon: None,
                selectable: true,
                source_index: i,
                action: Action::Dmenu,
                bias: 0,
                frecency_key: None,
                origin: ModeId::Dmenu,
                media: None,
            })
            .collect()
    }

    fn dmenu_app(names: &[&str]) -> App {
        App::new(ModeId::Dmenu, dmenu_entries(names), Settings::default())
    }

    fn visible_texts(app: &App) -> Vec<String> {
        app.rows
            .iter()
            .map(|row| app.entries[row.entry].text.clone())
            .collect()
    }

    #[test]
    fn navigation_moves_and_stops_at_ends() {
        let mut app = dmenu_app(&["a", "b", "c"]);
        assert_eq!(app.selected, Some(0));
        app.handle_action(KeyAction::Down);
        assert_eq!(app.selected, Some(1));
        app.handle_action(KeyAction::Down);
        app.handle_action(KeyAction::Down);
        assert_eq!(app.selected, Some(2));
        app.handle_action(KeyAction::Up);
        assert_eq!(app.selected, Some(1));
        app.handle_action(KeyAction::Home);
        assert_eq!(app.selected, Some(0));
        app.handle_action(KeyAction::End);
        assert_eq!(app.selected, Some(2));
    }

    #[test]
    fn filtering_keeps_input_order_for_dmenu_ties() {
        let mut app = dmenu_app(&["Firefox", "Files", "Terminal"]);
        app.insert_text("fi");
        assert_eq!(visible_texts(&app), vec!["Firefox", "Files"]);
        assert_eq!(app.selected_entry().unwrap().text, "Firefox");
        app.insert_text("les");
        assert_eq!(visible_texts(&app), vec!["Files"]);
        assert_eq!(app.selected, Some(0));
        app.backspace();
        app.backspace();
        app.backspace();
        app.backspace();
        app.backspace();
        assert_eq!(visible_texts(&app), vec!["Firefox", "Files", "Terminal"]);
    }

    #[test]
    fn highlights_text_matches() {
        let mut app = dmenu_app(&["Firefox"]);
        app.insert_text("ff");
        assert_eq!(app.rows[0].positions, vec![0, 4]);
    }

    #[test]
    fn searches_meta_and_keywords_without_highlight() {
        let mut entries = dmenu_entries(&["Browser"]);
        entries[0].extra = Some("internet web".to_string());
        let mut app = App::new(ModeId::Dmenu, entries, Settings::default());
        app.insert_text("web");
        assert_eq!(visible_texts(&app), vec!["Browser"]);
        assert!(app.rows[0].positions.is_empty());
    }

    #[test]
    fn accepting_selected_or_custom_input() {
        let mut app = dmenu_app(&["alpha", "beta"]);
        assert_eq!(
            app.handle_action(KeyAction::Accept),
            Outcome::Accept(Selection::Dmenu(vec![DmenuItem {
                text: "alpha".to_string(),
                index: Some(0),
                info: Some("info-0".to_string()),
            }]))
        );

        let mut app = dmenu_app(&["alpha", "beta"]);
        app.insert_text("custom");
        assert_eq!(
            app.handle_action(KeyAction::Accept),
            Outcome::Accept(Selection::Dmenu(vec![DmenuItem {
                text: "custom".to_string(),
                index: None,
                info: None,
            }]))
        );

        let mut app = dmenu_app(&["alpha"]);
        app.only_match = true;
        app.insert_text("custom");
        assert_eq!(app.handle_action(KeyAction::Accept), Outcome::Continue);
    }

    #[test]
    fn multi_select_outputs_marked_entries_in_source_order() {
        let mut app = dmenu_app(&["one", "two", "three"]);
        app.multi_select = true;
        app.toggle_mark_current(); // mark one
        app.handle_action(KeyAction::Down); // move to three
        app.toggle_mark_current(); // mark three
        let outcome = app.handle_action(KeyAction::Accept);
        match outcome {
            Outcome::Accept(Selection::Dmenu(items)) => {
                let texts: Vec<&str> = items.iter().map(|i| i.text.as_str()).collect();
                assert_eq!(texts, vec!["one", "three"]);
                assert_eq!(items[0].index, Some(0));
                assert_eq!(items[1].index, Some(2));
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
    }

    #[test]
    fn nonselectable_rows_are_skipped() {
        let mut entries = dmenu_entries(&["a", "b", "c"]);
        entries[1].selectable = false;
        let mut app = App::new(ModeId::Dmenu, entries, Settings::default());
        assert_eq!(app.selected_entry().unwrap().text, "a");
        app.handle_action(KeyAction::Down);
        assert_eq!(app.selected_entry().unwrap().text, "c");
        app.handle_action(KeyAction::Up);
        assert_eq!(app.selected_entry().unwrap().text, "a");
        // Filtering to only the nonselectable entry yields no selection and
        // therefore falls back to custom input acceptance.
        app.insert_text("b");
        assert_eq!(app.selected, None);
        assert_eq!(
            app.handle_action(KeyAction::Accept),
            Outcome::Accept(Selection::Dmenu(vec![DmenuItem {
                text: "b".to_string(),
                index: None,
                info: None,
            }]))
        );
    }

    #[test]
    fn scrolling_follows_selection() {
        let names: Vec<String> = (0..10).map(|i| format!("item{i}")).collect();
        let refs: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
        let mut app = dmenu_app(&refs);
        app.set_viewport_rows(3);
        assert_eq!(app.window(), (0, 3));
        app.handle_action(KeyAction::End);
        assert_eq!(app.selected, Some(9));
        assert_eq!(app.window(), (7, 10));
        app.page_up();
        assert_eq!(app.selected, Some(6));
        assert_eq!(app.window(), (6, 9));
    }

    #[test]
    fn append_entries_preserves_query_and_selection() {
        let mut app = dmenu_app(&["alpha", "gamma"]);
        app.insert_text("a");
        assert_eq!(visible_texts(&app), vec!["alpha", "gamma"]);
        assert_eq!(app.selected, Some(0));
        app.append_entries(
            dmenu_entries(&["beta"])
                .into_iter()
                .enumerate()
                .map(|(i, mut e)| {
                    e.source_index = i + 2;
                    e
                })
                .collect(),
        );
        // With a single-character query, beta and gamma tie on score; dmenu
        // keeps ties in source order, and the streamed entry is newest.
        assert_eq!(visible_texts(&app), vec!["alpha", "gamma", "beta"]);
        assert_eq!(app.selected_entry().unwrap().text, "alpha");
        app.clear_input();
        app.insert_text("bet");
        assert_eq!(visible_texts(&app), vec!["beta"]);
    }

    #[test]
    fn drun_entries_launch_and_rank_by_frecency() {
        let spec = CommandSpec {
            program: "firefox".to_string(),
            args: vec![],
            cwd: None,
            terminal: false,
        };
        let make = |name: &str, bias: i32| Entry {
            text: name.to_string(),
            extra: None,
            info: None,
            icon: None,
            selectable: true,
            source_index: 0,
            action: Action::Launch(spec.clone()),
            bias,
            frecency_key: Some(name.to_string()),
            origin: ModeId::Drun,
            media: None,
        };
        let app = App::new(
            ModeId::Drun,
            vec![make("Zed", 0), make("Aaa", 10)],
            Settings::default(),
        );
        assert_eq!(app.rows[0].entry, 1);
        let mut app = app;
        assert_eq!(
            app.handle_action(KeyAction::Accept),
            Outcome::Accept(Selection::Launch {
                spec: spec.clone(),
                frecency_key: Some("Aaa".to_string()),
            })
        );
    }

    #[test]
    fn invalid_regex_matches_nothing_but_custom_input_still_works() {
        let settings = Settings {
            matcher_mode: MatchMode::Regex,
            ..Settings::default()
        };
        let mut app = App::new(ModeId::Dmenu, dmenu_entries(&["alpha"]), settings);
        app.insert_text("[");
        assert!(app.rows.is_empty());
        assert!(matches!(
            app.handle_action(KeyAction::Accept),
            Outcome::Accept(Selection::Dmenu(_))
        ));
    }

    #[test]
    fn normalize_match_setting_folds_accents_and_diacritics() {
        // Off by default: "cafe" does not match "café".
        let mut plain = dmenu_app(&["café"]);
        plain.insert_text("cafe");
        assert!(plain.rows.is_empty());

        let settings = Settings {
            normalize_match: true,
            ..Settings::default()
        };
        let mut app = App::new(
            ModeId::Dmenu,
            dmenu_entries(&["café", "مُحَمَّد", "Cafe"]),
            settings,
        );
        app.insert_text("cafe");
        assert_eq!(visible_texts(&app), vec!["café", "Cafe"]);
        // Highlight positions index the original accented text.
        let accented = app
            .rows
            .iter()
            .find(|row| app.entries[row.entry].text == "café")
            .unwrap();
        assert_eq!(accented.positions, vec![0, 1, 2, 3]);
        // Arabic query without diacritics matches the vocalized entry.
        let mut app = App::new(
            ModeId::Dmenu,
            dmenu_entries(&["مُحَمَّد"]),
            Settings {
                normalize_match: true,
                ..Settings::default()
            },
        );
        app.insert_text("محمد");
        assert_eq!(visible_texts(&app), vec!["مُحَمَّد"]);
        assert_eq!(app.rows[0].positions, vec![0, 2, 4, 7]);
    }

    #[test]
    fn set_viewport_rows_clamps_scroll() {
        let mut app = dmenu_app(&["a", "b", "c", "d"]);
        app.set_viewport_rows(2);
        app.handle_action(KeyAction::End);
        assert_eq!(app.window(), (2, 4));
        app.set_viewport_rows(4);
        assert_eq!(app.window(), (0, 4));
    }

    fn media_entry(text: &str, size: u64, modified: Option<u64>, is_dir: bool) -> Entry {
        Entry {
            text: text.to_string(),
            extra: None,
            info: None,
            icon: None,
            selectable: true,
            source_index: 0,
            action: if is_dir {
                Action::OpenDirectory(std::path::PathBuf::from(text))
            } else {
                Action::None
            },
            bias: 0,
            frecency_key: None,
            origin: ModeId::Images,
            media: Some(crate::entry::MediaInfo {
                path: std::path::PathBuf::from(text),
                is_dir,
                file_size: size,
                modified_secs: modified,
                format: if is_dir {
                    None
                } else {
                    Some("PNG".to_string())
                },
                width: None,
                height: None,
                random_rank: 0,
            }),
        }
    }

    fn images_app(entries: Vec<Entry>) -> App {
        let mut app = App::new(ModeId::Images, entries, Settings::default());
        app.set_sort(Some(SortMode::Name));
        app
    }

    fn row_texts(app: &App) -> Vec<&str> {
        app.rows
            .iter()
            .map(|row| app.entries[row.entry].text.as_str())
            .collect()
    }

    #[test]
    fn image_sort_modes_reorder_filtered_and_unfiltered_views() {
        let entries = vec![
            media_entry("b.png", 10, Some(100), false),
            media_entry("a.jpg", 30, Some(300), false),
            media_entry("c.gif", 20, Some(200), false),
        ];
        let mut app = images_app(entries);
        assert_eq!(row_texts(&app), vec!["a.jpg", "b.png", "c.gif"]);
        app.set_sort(Some(SortMode::NameDesc));
        assert_eq!(row_texts(&app), vec!["c.gif", "b.png", "a.jpg"]);
        app.set_sort(Some(SortMode::Newest));
        assert_eq!(row_texts(&app), vec!["a.jpg", "c.gif", "b.png"]);
        app.set_sort(Some(SortMode::Oldest));
        assert_eq!(row_texts(&app), vec!["b.png", "c.gif", "a.jpg"]);
        app.set_sort(Some(SortMode::Largest));
        assert_eq!(row_texts(&app), vec!["a.jpg", "c.gif", "b.png"]);
        app.set_sort(Some(SortMode::Smallest));
        assert_eq!(row_texts(&app), vec!["b.png", "c.gif", "a.jpg"]);
        app.insert_text("png");
        assert_eq!(row_texts(&app), vec!["b.png"]);
    }

    #[test]
    fn cycle_sort_moves_through_modes_in_images_mode() {
        let mut app = images_app(vec![media_entry("b.png", 10, Some(1), false)]);
        app.set_sort(Some(SortMode::Name));
        app.cycle_sort();
        assert_eq!(app.sort, Some(SortMode::NameDesc));
        app.cycle_sort();
        assert_eq!(app.sort, Some(SortMode::Newest));
        // Dmenu/drun modes have no sort and cycle_sort is a no-op.
        let mut dmenu = dmenu_app(&["a", "b"]);
        dmenu.cycle_sort();
        assert_eq!(dmenu.sort, None);
    }

    #[test]
    fn lowercase_sort_order_matches_direct_comparison() {
        // Ties on bias fall back to case-insensitive (lowercased) text order;
        // the cached keys must produce exactly the same order as lowercasing
        // the entry text on each comparison.
        let texts = [
            "Zebra",
            "alpha",
            "Äpfel",
            "äpfel",
            "Éclair",
            "éclair",
            "Beta",
            "beta",
            "İstanbul",
            "istanbul",
            "Straße",
            "STRASSE",
            "Firefox",
            "firefox",
        ];
        let mut entries: Vec<Entry> = texts
            .iter()
            .enumerate()
            .map(|(i, text)| Entry {
                text: (*text).to_string(),
                extra: None,
                info: None,
                icon: None,
                selectable: true,
                source_index: i,
                action: Action::None,
                bias: 0,
                frecency_key: None,
                origin: ModeId::Dmenu,
                media: None,
            })
            .collect();
        let app = App::new(ModeId::Dmenu, entries.clone(), Settings::default());
        entries.sort_by(|a, b| {
            a.text
                .to_lowercase()
                .cmp(&b.text.to_lowercase())
                .then_with(|| a.source_index.cmp(&b.source_index))
        });
        let expected: Vec<&str> = entries.iter().map(|e| e.text.as_str()).collect();
        // Dmenu's empty-query order keeps input order; force the non-dmenu
        // lowercase tiebreaker by filtering a query that matches everything.
        let mut sorted = app;
        sorted.mode = ModeId::Run;
        sorted.recompute();
        assert_eq!(row_texts(&sorted), expected);
        // keys stay in sync after append_entries and replace_mode.
        let extra = Entry {
            text: "aardvark".to_string(),
            extra: None,
            info: None,
            icon: None,
            selectable: true,
            source_index: 99,
            action: Action::None,
            bias: 0,
            frecency_key: None,
            origin: ModeId::Run,
            media: None,
        };
        sorted.append_entries(vec![extra.clone()]);
        assert_eq!(sorted.lowercase_keys.len(), sorted.entries.len());
        assert_eq!(row_texts(&sorted)[0], "aardvark");
        sorted.replace_mode(ModeId::Run, vec![extra], String::new());
        assert_eq!(sorted.lowercase_keys, vec!["aardvark".to_string()]);
    }

    #[test]
    fn inspect_toggle_requires_an_image_and_escape_exits_inspect() {
        let mut app = images_app(vec![
            media_entry("dir/", 0, None, true),
            media_entry("img.png", 1, None, false),
        ]);
        // Directories cannot be inspected; selection starts on the dir.
        app.toggle_inspect();
        assert!(!app.inspect_active());
        app.handle_action(KeyAction::Down);
        assert_eq!(app.selected_entry().unwrap().text, "img.png");
        app.toggle_inspect();
        assert!(app.inspect_active());
        // Escape leaves inspect without closing the window.
        assert_eq!(app.handle_action(KeyAction::Cancel), Outcome::Continue);
        assert!(!app.inspect_active());
        // Space toggles inspect back on and off.
        app.handle_action(KeyAction::Inspect);
        assert!(app.inspect_active());
        app.handle_action(KeyAction::Inspect);
        assert!(!app.inspect_active());
        // Navigation in inspect still uses the regular list actions.
        app.handle_action(KeyAction::Inspect);
        app.handle_action(KeyAction::Down);
        assert_eq!(app.selected_entry().unwrap().text, "img.png");
        // HUD toggle.
        assert!(app.hud_visible);
        app.toggle_hud();
        assert!(!app.hud_visible);
    }

    #[test]
    fn accepting_directory_returns_navigate_outcome() {
        let mut app = images_app(vec![media_entry("dir/", 0, None, true)]);
        assert_eq!(
            app.handle_action(KeyAction::Accept),
            Outcome::Navigate(std::path::PathBuf::from("dir/"))
        );
    }

    #[test]
    fn filebrowser_parent_directory() {
        let mut app = App::new(
            ModeId::Filebrowser,
            vec![media_entry("x", 1, None, false)],
            Settings::default(),
        );
        app.set_sort(Some(SortMode::Name));
        app.set_current_dir(Some(std::path::PathBuf::from("/tmp/gallery/sub")));
        assert_eq!(
            app.parent_directory(),
            Some(std::path::PathBuf::from("/tmp/gallery"))
        );
        app.set_current_dir(None);
        assert_eq!(app.parent_directory(), None);
        // Images mode does not use parent navigation this way.
        let images = images_app(vec![]);
        assert_eq!(images.parent_directory(), None);
    }

    #[test]
    fn inspect_navigation_keys_move_through_the_filtered_list() {
        let entries: Vec<Entry> = (0..25)
            .map(|i| {
                let mut entry = media_entry(&format!("img_{i:02}.png"), 1, Some(i), false);
                entry.action = Action::Launch(
                    crate::entry::CommandSpec::new(
                        &["xdg-open".to_string(), entry.text.clone()],
                        None,
                        false,
                    )
                    .unwrap(),
                );
                entry
            })
            .collect();
        let mut app = images_app(entries);
        app.set_viewport_rows(5);
        app.handle_action(KeyAction::Inspect);
        assert!(app.inspect_active());
        app.handle_action(KeyAction::PageDown);
        assert_eq!(app.selected, Some(5));
        app.handle_action(KeyAction::PageDown);
        assert_eq!(app.selected, Some(10));
        app.handle_action(KeyAction::PageUp);
        assert_eq!(app.selected, Some(5));
        app.handle_action(KeyAction::End);
        assert_eq!(app.selected, Some(24));
        app.handle_action(KeyAction::Home);
        assert_eq!(app.selected, Some(0));
        app.handle_action(KeyAction::Down);
        assert_eq!(app.selected, Some(1));
        // Enter in inspect still accepts the active item.
        assert!(matches!(
            app.handle_action(KeyAction::Accept),
            Outcome::Accept(Selection::Launch { .. })
        ));
        // Inspect remains active until Space/Escape exits it.
        assert!(app.inspect_active());
        app.handle_action(KeyAction::Cancel);
        assert!(!app.inspect_active());
    }

    #[test]
    fn wallpaper_action_accepts_with_path_and_no_output_yet() {
        let mut entry = media_entry("pic.png", 1, None, false);
        entry.action = Action::Wallpaper(PathBuf::from("/tmp/pic.png"));
        let mut app = images_app(vec![entry]);
        match app.handle_action(KeyAction::Accept) {
            Outcome::Accept(Selection::Wallpaper { path, output }) => {
                assert_eq!(path, PathBuf::from("/tmp/pic.png"));
                assert_eq!(output, None);
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
    }

    #[test]
    fn favorite_actions_navigate_to_configured_paths() {
        let mut app = images_app(vec![media_entry("a.png", 1, None, false)]);
        assert_eq!(app.handle_action(KeyAction::Favorite(1)), Outcome::Continue);
        app.set_favorites(vec![
            std::path::PathBuf::from("/tmp/fav-a"),
            std::path::PathBuf::from("/tmp/fav-b"),
        ]);
        assert_eq!(
            app.handle_action(KeyAction::Favorite(2)),
            Outcome::Navigate(std::path::PathBuf::from("/tmp/fav-b"))
        );
        assert_eq!(app.handle_action(KeyAction::Favorite(3)), Outcome::Continue);
    }

    #[test]
    fn filebrowser_hidden_toggle_filters_dotfiles() {
        let mut app = App::new(
            ModeId::Filebrowser,
            vec![
                media_entry(".secret", 1, None, false),
                media_entry("visible.txt", 1, None, false),
            ],
            Settings::default(),
        );
        app.set_sort(Some(SortMode::Name));
        assert_eq!(row_texts(&app), vec!["visible.txt"]);
        app.toggle_hidden();
        assert_eq!(row_texts(&app), vec![".secret", "visible.txt"]);
        app.insert_text("sec");
        assert_eq!(row_texts(&app), vec![".secret"]);
        app.toggle_hidden();
        assert!(app.rows.is_empty());
        app.toggle_hidden();
        assert_eq!(row_texts(&app), vec![".secret"]);
        // The toggle is a no-op outside the filebrowser.
        let mut images = images_app(vec![media_entry(".a.png", 1, None, false)]);
        images.toggle_hidden();
        assert!(!images.show_hidden);
    }

    #[test]
    fn random_sort_uses_stable_rank() {
        let mut entries = vec![
            media_entry("a.png", 1, None, false),
            media_entry("b.png", 1, None, false),
            media_entry("c.png", 1, None, false),
        ];
        entries[0].media.as_mut().unwrap().random_rank = 30;
        entries[1].media.as_mut().unwrap().random_rank = 10;
        entries[2].media.as_mut().unwrap().random_rank = 20;
        let mut app = images_app(entries);
        app.set_sort(Some(SortMode::Random));
        assert_eq!(row_texts(&app), vec!["b.png", "c.png", "a.png"]);
    }

    #[test]
    fn accept_terminal_forces_terminal_launch_for_run_entries() {
        let mut entry = media_entry("tool", 1, None, false);
        entry.text = "tool".to_string();
        entry.action = Action::Launch(
            crate::entry::CommandSpec::new(&["/usr/bin/tool".to_string()], None, false).unwrap(),
        );
        let app = App::new(ModeId::Run, vec![entry], Settings::default());
        match app.accept_terminal() {
            Outcome::Accept(Selection::Launch { spec, .. }) => {
                assert_eq!(spec.program, "/usr/bin/tool");
                assert!(spec.terminal);
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
        // Non-launch entries are ignored.
        let dmenu = dmenu_app(&["one"]);
        assert_eq!(dmenu.accept_terminal(), Outcome::Continue);
    }

    #[test]
    fn grid_navigation_moves_by_cell_and_row_and_scrolls_whole_rows() {
        let entries: Vec<Entry> = (0..11)
            .map(|i| media_entry(&format!("img{i:02}"), 1, None, false))
            .collect();
        let mut app = App::new(ModeId::Images, entries, Settings::default());
        app.set_sort(Some(SortMode::Name));
        // 3 columns x 2 visible rows = 6 visible cells.
        app.set_grid_columns(3);
        app.set_viewport_rows(6);
        assert_eq!(app.selected, Some(0));

        app.handle_action(KeyAction::Right);
        assert_eq!(app.selected, Some(1));
        app.handle_action(KeyAction::Right);
        assert_eq!(app.selected, Some(2));
        app.handle_action(KeyAction::Right);
        assert_eq!(app.selected, Some(3), "Right continues to the next row");
        app.handle_action(KeyAction::Left);
        assert_eq!(app.selected, Some(2));

        // Down moves by one row (3 cells), not one cell.
        app.handle_action(KeyAction::Down);
        assert_eq!(app.selected, Some(5));
        app.handle_action(KeyAction::Left);
        assert_eq!(app.selected, Some(4));
        app.handle_action(KeyAction::Up);
        assert_eq!(app.selected, Some(1));

        // Moving into the next page scrolls by whole rows, keeping column
        // alignment intact.
        app.handle_action(KeyAction::Down);
        app.handle_action(KeyAction::Down);
        assert_eq!(app.selected, Some(7));
        assert_eq!(app.scroll % 3, 0);
        assert_eq!(app.scroll, 3);
        assert_eq!(app.window(), (3, 9));
        app.handle_action(KeyAction::Down);
        assert_eq!(app.selected, Some(10));
        assert_eq!(app.scroll % 3, 0);
        assert_eq!(app.scroll, 6);

        // In list views Left/Right keep behaving as previous/next.
        app.set_grid_columns(0);
        let mut list = dmenu_app(&["a", "b", "c"]);
        list.handle_action(KeyAction::Right);
        assert_eq!(list.selected, Some(1));
        list.handle_action(KeyAction::Left);
        assert_eq!(list.selected, Some(0));
    }

    #[test]
    fn favorite_actions_are_ignored_outside_browser_modes() {
        let mut drun = App::new(
            ModeId::Drun,
            vec![media_entry("app", 1, None, false)],
            Settings::default(),
        );
        drun.set_favorites(vec![PathBuf::from("/tmp/fav")]);
        assert_eq!(
            drun.handle_action(KeyAction::Favorite(1)),
            Outcome::Continue
        );
        let mut run = App::new(
            ModeId::Run,
            vec![media_entry("tool", 1, None, false)],
            Settings::default(),
        );
        run.set_favorites(vec![PathBuf::from("/tmp/fav")]);
        assert_eq!(run.handle_action(KeyAction::Favorite(1)), Outcome::Continue);
    }

    #[test]
    fn filebrowser_file_favorite_navigates_to_its_parent_directory() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let file = root.join("Cargo.toml");
        let mut app = App::new(
            ModeId::Filebrowser,
            vec![media_entry("x", 1, None, false)],
            Settings::default(),
        );
        app.set_favorites(vec![file]);
        assert_eq!(
            app.handle_action(KeyAction::Favorite(1)),
            Outcome::Navigate(root.clone())
        );
        // Directory favorites are used as-is.
        app.set_favorites(vec![root.clone()]);
        assert_eq!(
            app.handle_action(KeyAction::Favorite(1)),
            Outcome::Navigate(root)
        );
        // A missing favorite resolves to its parent instead of making the
        // directory loader fail; a parentless relative path is ignored.
        app.set_favorites(vec![PathBuf::from("/tmp/foto-missing-favorite-xyz")]);
        assert_eq!(
            app.handle_action(KeyAction::Favorite(1)),
            Outcome::Navigate(PathBuf::from("/tmp"))
        );
        app.set_favorites(vec![PathBuf::from("parentless-favorite")]);
        assert_eq!(app.handle_action(KeyAction::Favorite(1)), Outcome::Continue);
    }

    #[test]
    fn inspect_only_actions_move_selection_and_toggle_hud() {
        let entries: Vec<Entry> = (0..3)
            .map(|i| media_entry(&format!("img{i}.png"), 1, None, false))
            .collect();
        let mut app = images_app(entries);
        app.handle_action(KeyAction::Inspect);
        assert!(app.inspect_active());
        app.handle_action(KeyAction::InspectDown);
        assert_eq!(app.selected, Some(1));
        app.handle_action(KeyAction::InspectDown);
        assert_eq!(app.selected, Some(2));
        app.handle_action(KeyAction::InspectUp);
        assert_eq!(app.selected, Some(1));
        assert!(app.hud_visible);
        app.handle_action(KeyAction::InspectHud);
        assert!(!app.hud_visible);
        // Outside inspect these actions do nothing.
        let mut normal = images_app(vec![media_entry("only.png", 1, None, false)]);
        assert_eq!(
            normal.handle_action(KeyAction::InspectDown),
            Outcome::Continue
        );
        assert_eq!(normal.selected, Some(0));
        assert!(normal.hud_visible);
    }

    #[test]
    fn accept_terminal_toggles_marks_in_multi_select() {
        let mut app = dmenu_app(&["one", "two"]);
        app.multi_select = true;
        assert_eq!(
            app.handle_action(KeyAction::AcceptTerminal),
            Outcome::Continue
        );
        assert!(app.is_marked(0));
        assert_eq!(app.selected, Some(1));
        assert_eq!(
            app.handle_action(KeyAction::AcceptTerminal),
            Outcome::Continue
        );
        assert!(app.is_marked(1));
        match app.handle_action(KeyAction::Accept) {
            Outcome::Accept(Selection::Dmenu(items)) => {
                assert_eq!(items.len(), 2);
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
    }

    #[test]
    fn accept_terminal_launches_run_and_combi_run_entries_in_terminal() {
        let make = |text: &str, origin: ModeId| {
            let mut entry = media_entry(text, 1, None, false);
            entry.origin = origin;
            entry.action = Action::Launch(
                CommandSpec::new(&["/usr/bin/tool".to_string()], None, false).unwrap(),
            );
            entry
        };
        let mut run = App::new(
            ModeId::Run,
            vec![make("tool", ModeId::Run)],
            Settings::default(),
        );
        match run.handle_action(KeyAction::AcceptTerminal) {
            Outcome::Accept(Selection::Launch { spec, .. }) => {
                assert_eq!(spec.program, "/usr/bin/tool");
                assert!(spec.terminal);
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
        let mut combi_run = App::new(
            ModeId::Combi,
            vec![make("tool", ModeId::Run)],
            Settings::default(),
        );
        match combi_run.handle_action(KeyAction::AcceptTerminal) {
            Outcome::Accept(Selection::Launch { spec, .. }) => assert!(spec.terminal),
            other => panic!("unexpected outcome: {other:?}"),
        }
        // A non-run entry in combi falls back to a normal launch.
        let mut combi_other = App::new(
            ModeId::Combi,
            vec![make("tool", ModeId::Images)],
            Settings::default(),
        );
        match combi_other.handle_action(KeyAction::AcceptTerminal) {
            Outcome::Accept(Selection::Launch { spec, .. }) => assert!(!spec.terminal),
            other => panic!("unexpected outcome: {other:?}"),
        }
        // Outside run/combi-run, AcceptTerminal acts like Accept.
        let mut images = images_app(vec![make("pic.png", ModeId::Images)]);
        match images.handle_action(KeyAction::AcceptTerminal) {
            Outcome::Accept(Selection::Launch { spec, .. }) => assert!(!spec.terminal),
            other => panic!("unexpected outcome: {other:?}"),
        }
    }

    #[test]
    fn filebrowser_left_with_empty_query_navigates_to_parent() {
        let mut app = App::new(
            ModeId::Filebrowser,
            vec![
                media_entry("a", 1, None, false),
                media_entry("b", 1, None, false),
            ],
            Settings::default(),
        );
        app.set_sort(Some(SortMode::Name));
        app.set_current_dir(Some(PathBuf::from("/tmp/gallery/sub")));
        app.handle_action(KeyAction::Down);
        assert_eq!(app.selected, Some(1));
        assert_eq!(
            app.handle_action(KeyAction::Left),
            Outcome::Navigate(PathBuf::from("/tmp/gallery"))
        );
        // With a query, Left moves the selection instead of navigating.
        app.insert_text("b");
        app.set_current_dir(Some(PathBuf::from("/tmp/gallery/sub")));
        assert_eq!(app.handle_action(KeyAction::Left), Outcome::Continue);
        assert_eq!(app.selected, Some(0));
        // In inspect, Left never navigates to the parent.
        let mut inspect = App::new(
            ModeId::Filebrowser,
            vec![media_entry("img.png", 1, None, false)],
            Settings::default(),
        );
        inspect.set_current_dir(Some(PathBuf::from("/tmp/gallery/sub")));
        inspect.handle_action(KeyAction::Inspect);
        assert!(inspect.inspect_active());
        assert_eq!(inspect.handle_action(KeyAction::Left), Outcome::Continue);
        assert!(inspect.inspect_active());
    }

    #[test]
    fn replace_mode_keeps_filter_until_the_caller_clears_it() {
        let mut app = images_app(vec![media_entry("a.png", 1, None, false)]);
        app.insert_text("a");
        app.replace_mode(
            ModeId::Images,
            vec![media_entry("b.png", 1, None, false)],
            "Images".to_string(),
        );
        assert_eq!(app.input, "a");
        assert!(app.rows.is_empty());
        assert!(app.clear_input());
        assert_eq!(row_texts(&app), vec!["b.png"]);
    }

    // --- P2-C inspect context menu / zoom / pan tests -------------------

    fn menu_app() -> App {
        let mut app = images_app(vec![
            media_entry("a.png", 10, Some(100), false),
            media_entry("b.png", 20, Some(200), false),
        ]);
        app.set_favorites(vec![PathBuf::from("a.png")]);
        let mut actions = BTreeMap::new();
        actions.insert(1, CommandTemplate::Shell("echo one {path}".to_string()));
        actions.insert(3, CommandTemplate::Shell("echo three {path}".to_string()));
        app.set_custom_actions(actions);
        app
    }

    fn labels(app: &App) -> Vec<String> {
        app.menu_items()
    }

    #[test]
    fn context_menu_requires_inspect_and_image() {
        let mut app = menu_app();
        // Not inspecting yet.
        assert!(!app.open_context_menu(None));
        assert!(!app.menu_open());
        app.handle_action(KeyAction::Inspect);
        assert!(app.inspect_active());
        assert!(app.open_context_menu(Some((120.0, 80.0))));
        let menu = app.menu.as_ref().expect("menu open");
        assert_eq!(menu.selected, 0);
        assert_eq!(menu.anchor, Some((120.0, 80.0)));
        assert_eq!(
            menu.items,
            vec![
                MenuItem::CopyPath,
                MenuItem::Open,
                MenuItem::ApplyWallpaper,
                MenuItem::ToggleFavorite,
                MenuItem::Custom(1),
                MenuItem::Custom(3),
                MenuItem::Close,
            ]
        );
        // The HUD toggle and inspect state stay put while the menu opens.
        assert!(app.inspect_active());
        assert!(app.hud_visible);
    }

    #[test]
    fn context_menu_items_follow_favorites_and_custom_slots() {
        let mut app = menu_app();
        app.handle_action(KeyAction::Inspect);
        // Selected entry is a.png, which is already a favorite.
        assert_eq!(
            labels(&app),
            vec![
                "Copy path",
                "Open",
                "Apply wallpaper",
                "Remove from favorites",
                "Custom 1",
                "Custom 3",
                "Close",
            ]
        );
        app.handle_action(KeyAction::Down);
        assert_eq!(
            labels(&app),
            vec![
                "Copy path",
                "Open",
                "Apply wallpaper",
                "Add to favorites",
                "Custom 1",
                "Custom 3",
                "Close",
            ]
        );
        app.set_custom_actions(BTreeMap::new());
        assert_eq!(
            labels(&app),
            vec![
                "Copy path",
                "Open",
                "Apply wallpaper",
                "Add to favorites",
                "Close",
            ]
        );
    }

    #[test]
    fn context_menu_move_wraps_and_ignores_other_actions() {
        let mut app = menu_app();
        app.handle_action(KeyAction::Inspect);
        assert!(app.open_context_menu(None));
        let len = app.menu.as_ref().unwrap().items.len();
        assert_eq!(app.menu.as_ref().unwrap().selected, 0);
        app.menu_move(-1);
        assert_eq!(app.menu.as_ref().unwrap().selected, len - 1);
        app.menu_move(1);
        assert_eq!(app.menu.as_ref().unwrap().selected, 0);
        app.menu_move(1);
        assert_eq!(app.menu.as_ref().unwrap().selected, 1);

        // Up/Down/Home/End act on the menu, not on the file selection.
        let selected_before = app.selected;
        assert_eq!(app.handle_action(KeyAction::Up), Outcome::Continue);
        assert_eq!(app.menu.as_ref().unwrap().selected, 0);
        assert_eq!(app.handle_action(KeyAction::Down), Outcome::Continue);
        assert_eq!(app.menu.as_ref().unwrap().selected, 1);
        assert_eq!(app.handle_action(KeyAction::PageDown), Outcome::Continue);
        assert_eq!(app.handle_action(KeyAction::InspectHud), Outcome::Continue);
        assert_eq!(app.handle_action(KeyAction::Inspect), Outcome::Continue);
        assert_eq!(app.handle_action(KeyAction::Cancel), Outcome::Continue);
        // Cancel dismissed the menu but kept inspect and the selection.
        assert!(!app.menu_open());
        assert!(app.inspect_active());
        assert_eq!(app.selected, selected_before);
        assert!(app.hud_visible);
    }

    #[test]
    fn context_menu_context_menu_action_toggles_closed_and_open() {
        let mut app = menu_app();
        app.handle_action(KeyAction::Inspect);
        assert_eq!(app.handle_action(KeyAction::ContextMenu), Outcome::Continue);
        assert!(app.menu_open());
        assert_eq!(app.menu.as_ref().unwrap().anchor, None);
        assert_eq!(app.handle_action(KeyAction::ContextMenu), Outcome::Continue);
        assert!(!app.menu_open());
        assert!(app.inspect_active());
        // The same key stays a no-op outside inspect.
        app.handle_action(KeyAction::Cancel);
        assert!(!app.inspect_active());
        assert_eq!(app.handle_action(KeyAction::ContextMenu), Outcome::Continue);
        assert!(!app.menu_open());
    }

    #[test]
    fn context_menu_activate_returns_in_place_actions() {
        let mut app = menu_app();
        app.handle_action(KeyAction::Inspect);
        assert!(app.open_context_menu(None));
        // Selected item is Copy path.
        assert_eq!(
            app.menu_activate(None),
            Outcome::InPlace(InPlaceAction::CopyPath(PathBuf::from("a.png")))
        );
        assert!(!app.menu_open());
        assert!(app.inspect_active());

        assert!(app.open_context_menu(None));
        // Index 1 = Open.
        assert_eq!(
            app.menu_activate(Some(1)),
            Outcome::InPlace(InPlaceAction::Open(PathBuf::from("a.png")))
        );
        assert!(!app.menu_open());
        assert!(app.inspect_active());

        assert!(app.open_context_menu(None));
        // Index 2 = Apply wallpaper.
        assert_eq!(
            app.menu_activate(Some(2)),
            Outcome::InPlace(InPlaceAction::ApplyWallpaper(PathBuf::from("a.png")))
        );
        assert!(!app.menu_open());
        assert!(app.inspect_active());

        assert!(app.open_context_menu(None));
        // Index 3 is the favorite toggle; Custom slots follow: index 4 is
        // Custom 1, index 5 is Custom 3.
        assert_eq!(app.menu_activate(Some(3)), Outcome::Continue);
        assert!(app.open_context_menu(None));
        assert_eq!(
            app.menu_activate(Some(4)),
            Outcome::InPlace(InPlaceAction::Custom(1))
        );
        assert!(app.open_context_menu(None));
        assert_eq!(
            app.menu_activate(Some(5)),
            Outcome::InPlace(InPlaceAction::Custom(3))
        );
        // Out-of-range activation closes the menu and continues.
        assert!(app.open_context_menu(None));
        assert_eq!(app.menu_activate(Some(99)), Outcome::Continue);
        assert!(!app.menu_open());
        assert!(app.inspect_active());
    }

    #[test]
    fn context_menu_toggle_favorite_adds_then_removes() {
        let mut app = menu_app();
        app.handle_action(KeyAction::Inspect);
        app.handle_action(KeyAction::Down); // b.png, not a favorite
        assert_eq!(labels(&app)[3], "Add to favorites");
        assert!(app.open_context_menu(None));
        assert_eq!(app.menu_activate(Some(3)), Outcome::Continue);
        assert!(!app.menu_open());
        assert!(app.inspect_active());
        assert!(app.favorites.contains(&PathBuf::from("b.png")));
        // Only one copy is added, and the label flips to Remove.
        assert!(app.open_context_menu(None));
        assert_eq!(labels(&app)[3], "Remove from favorites");
        assert_eq!(app.menu_activate(Some(3)), Outcome::Continue);
        assert!(!app.favorites.contains(&PathBuf::from("b.png")));
        assert_eq!(labels(&app)[3], "Add to favorites");
        assert!(app.inspect_active());
    }

    #[test]
    fn context_menu_close_exits_inspect_and_resets_zoom() {
        let mut app = menu_app();
        app.handle_action(KeyAction::Inspect);
        let canvas = Rect::from_xywh(10.0, 10.0, 780.0, 553.4);
        let fit = (400.0, 300.0);
        app.inspect_wheel(1.0, (400.0, 300.0), canvas, fit);
        assert!(app.inspect_zoom() > 1.0);
        assert!(app.open_context_menu(None));
        let close = app.menu.as_ref().unwrap().items.len() - 1;
        assert_eq!(app.menu_activate(Some(close)), Outcome::Continue);
        assert!(!app.inspect_active());
        assert!(!app.menu_open());
        assert_eq!(app.inspect_zoom(), 1.0);
        assert_eq!(app.inspect_pan(), (0.0, 0.0));
        // Re-entering starts at fit.
        app.handle_action(KeyAction::Inspect);
        assert!(app.inspect_active());
        assert_eq!(app.inspect_zoom(), 1.0);
        assert_eq!(app.inspect_pan(), (0.0, 0.0));
    }

    #[test]
    fn leaving_inspect_clears_menu_and_zoom() {
        let mut app = menu_app();
        app.handle_action(KeyAction::Inspect);
        let canvas = Rect::from_xywh(0.0, 0.0, 800.0, 600.0);
        let fit = (400.0, 300.0);
        app.inspect_wheel(2.0, (400.0, 300.0), canvas, fit);
        assert!(app.open_context_menu(None));
        // Esc with the menu open dismisses only the menu.
        app.handle_action(KeyAction::Cancel);
        assert!(!app.menu_open());
        assert!(app.inspect_active());
        // A second Esc leaves inspect and resets zoom/pan.
        app.handle_action(KeyAction::Cancel);
        assert!(!app.inspect_active());
        assert!(!app.menu_open());
        assert_eq!(app.inspect_zoom(), 1.0);
        // Esc exits inspect first when the menu is closed.
        app.handle_action(KeyAction::Inspect);
        app.handle_action(KeyAction::Cancel);
        assert!(!app.inspect_active());
    }

    #[test]
    fn inspect_wheel_clamps_and_anchors_at_pointer() {
        let mut app = menu_app();
        app.handle_action(KeyAction::Inspect);
        let canvas = Rect::from_xywh(0.0, 0.0, 800.0, 600.0);
        // Fill the canvas at fit so zooming past 1.0 immediately overshoots it
        // and pan clamps actually engage.
        let fit = (800.0, 600.0);
        assert_eq!(app.inspect_zoom(), 1.0);
        assert_eq!(app.inspect_pan(), (0.0, 0.0));
        // Wheel up (positive notches) zooms in by 1.25x, centre anchored.
        app.inspect_wheel(1.0, (400.0, 300.0), canvas, fit);
        assert!((app.inspect_zoom() - 1.25).abs() < 1e-4);
        assert_eq!(app.inspect_pan(), (0.0, 0.0));
        // Zooming at an off-centre cursor keeps the image point under it fixed.
        let before = app.inspect_pan();
        let pointer = (500.0, 350.0);
        app.inspect_wheel(1.0, pointer, canvas, fit);
        let anchor = (pointer.0 - canvas.w / 2.0, pointer.1 - canvas.h / 2.0);
        let after = app.inspect_pan();
        let ratio = app.inspect_zoom() / 1.25;
        assert!((anchor.0 - after.0 - (anchor.0 - before.0) * ratio).abs() < 1e-3);
        assert!((anchor.1 - after.1 - (anchor.1 - before.1) * ratio).abs() < 1e-3);
        // Clamp at the 8x cap.
        app.inspect_wheel(100.0, (400.0, 300.0), canvas, fit);
        assert_eq!(app.inspect_zoom(), hit::INSPECT_ZOOM_MAX);
        // Wheel down clamps at fit and clears pan.
        app.inspect_wheel(-100.0, (100.0, 100.0), canvas, fit);
        assert_eq!(app.inspect_zoom(), 1.0);
        assert_eq!(app.inspect_pan(), (0.0, 0.0));
        // Zero or non-finite notches are ignored.
        app.inspect_wheel(0.0, (400.0, 300.0), canvas, fit);
        app.inspect_wheel(f32::NAN, (400.0, 300.0), canvas, fit);
        assert_eq!(app.inspect_zoom(), 1.0);
    }

    #[test]
    fn inspect_zoom_by_keyboard_uses_canvas_centre() {
        let mut app = menu_app();
        app.handle_action(KeyAction::Inspect);
        app.set_inspect_geometry(Rect::from_xywh(0.0, 0.0, 800.0, 600.0), (400.0, 300.0));
        app.handle_action(KeyAction::InspectZoomIn);
        assert!((app.inspect_zoom() - 1.25).abs() < 1e-4);
        assert_eq!(app.inspect_pan(), (0.0, 0.0));
        app.handle_action(KeyAction::InspectZoomIn);
        assert!((app.inspect_zoom() - 1.5625).abs() < 1e-4);
        app.handle_action(KeyAction::InspectZoomOut);
        assert!((app.inspect_zoom() - 1.25).abs() < 1e-4);
        app.handle_action(KeyAction::InspectZoomReset);
        assert_eq!(app.inspect_zoom(), 1.0);
        assert_eq!(app.inspect_pan(), (0.0, 0.0));
    }

    #[test]
    fn inspect_keyboard_pan_clamps_and_requires_zoom() {
        let mut app = menu_app();
        app.handle_action(KeyAction::Inspect);
        let canvas = Rect::from_xywh(0.0, 0.0, 800.0, 600.0);
        let fit = (400.0, 300.0);
        app.set_inspect_geometry(canvas, fit);
        // Panning at fit is a no-op.
        app.inspect_pan_by(50.0, 0.0, fit, canvas);
        assert_eq!(app.inspect_pan(), (0.0, 0.0));
        // Zoom to 2x: image is 800x600, exactly the canvas, so pan stays 0.
        app.inspect_wheel(4.0, (400.0, 300.0), canvas, fit);
        assert!(app.inspect_zoom() > 2.0);
        // Pan via bounds: at 2.5x fit 400x300 -> 1000x750, slack 100/75.
        app.inspect_wheel(-4.0, (400.0, 300.0), canvas, fit);
        app.inspect_wheel(4.0, (400.0, 300.0), canvas, fit);
        let zoom = app.inspect_zoom();
        let max_x = ((fit.0 * zoom - canvas.w) / 2.0).max(0.0);
        let max_y = ((fit.1 * zoom - canvas.h) / 2.0).max(0.0);
        // Huge pan clamps to the slack on both axes.
        app.inspect_pan_by(10_000.0, -10_000.0, fit, canvas);
        assert_eq!(app.inspect_pan(), (max_x, -max_y));
        app.inspect_pan_by(-20_000.0, 20_000.0, fit, canvas);
        assert_eq!(app.inspect_pan(), (-max_x, max_y));
        // 5% of canvas per keyboard pan press (zoom enough that both axes
        // have slack to pan into).
        app.handle_action(KeyAction::InspectZoomReset);
        app.inspect_wheel(4.0, (400.0, 300.0), canvas, fit);
        let before = app.inspect_pan();
        app.handle_action(KeyAction::InspectPanRight);
        let after = app.inspect_pan();
        let max_x = ((fit.0 * app.inspect_zoom() - canvas.w) / 2.0).max(0.0);
        assert!((after.0 - (before.0 + canvas.w * 0.05).min(max_x)).abs() < 1e-3);
        app.handle_action(KeyAction::InspectPanDown);
        let max_y = ((fit.1 * app.inspect_zoom() - canvas.h) / 2.0).max(0.0);
        assert!((app.inspect_pan().1 - (canvas.h * 0.05).min(max_y)).abs() < 1e-3);
    }

    #[test]
    fn inspect_pointer_press_double_click_resets_to_fit() {
        let mut app = menu_app();
        app.handle_action(KeyAction::Inspect);
        let canvas = Rect::from_xywh(0.0, 0.0, 800.0, 600.0);
        let fit = (400.0, 300.0);
        let now = Instant::now();
        app.inspect_wheel(2.0, (400.0, 300.0), canvas, fit);
        assert!(app.inspect_zoom() > 1.0);
        let press = app.inspect_pointer_press((300.0, 200.0), now, canvas, fit, 400, 8.0);
        assert_eq!(press, InspectPress::DragStarted);
        assert!(app.inspect_pan_active());
        // A second press within the interval and slop resets to fit.
        let press = app.inspect_pointer_press((302.0, 203.0), now, canvas, fit, 400, 8.0);
        assert_eq!(press, InspectPress::DoubleClickReset);
        assert_eq!(app.inspect_zoom(), 1.0);
        assert_eq!(app.inspect_pan(), (0.0, 0.0));
        assert!(!app.inspect_pan_active());
        // Far apart presses do not count as a double click.
        let press = app.inspect_pointer_press((300.0, 200.0), now, canvas, fit, 400, 8.0);
        assert_eq!(press, InspectPress::DragStarted);
        let press = app.inspect_pointer_press((400.0, 200.0), now, canvas, fit, 400, 8.0);
        assert_eq!(press, InspectPress::DragStarted);
        // Too late: a press after the interval drags instead of resetting.
        let later = now + std::time::Duration::from_millis(500);
        app.inspect_pointer_release();
        let press = app.inspect_pointer_press((300.0, 200.0), later, canvas, fit, 400, 8.0);
        assert_eq!(press, InspectPress::DragStarted);
    }

    #[test]
    fn inspect_pointer_motion_pans_and_clamps() {
        let mut app = menu_app();
        app.handle_action(KeyAction::Inspect);
        let canvas = Rect::from_xywh(0.0, 0.0, 800.0, 600.0);
        let fit = (400.0, 300.0);
        let now = Instant::now();
        let later = now + std::time::Duration::from_millis(500);
        // Panning at fit does nothing.
        app.inspect_pointer_press((300.0, 200.0), now, canvas, fit, 400, 8.0);
        assert!(!app.inspect_pointer_motion((350.0, 250.0), canvas, fit));
        app.inspect_pointer_release();
        // Zoom in, then drag right/down.
        app.inspect_wheel(4.0, (400.0, 300.0), canvas, fit);
        let zoom = app.inspect_zoom();
        app.inspect_pointer_press((300.0, 200.0), later, canvas, fit, 400, 8.0);
        assert!(app.inspect_pointer_motion((350.0, 250.0), canvas, fit));
        let max_x = ((fit.0 * zoom - canvas.w) / 2.0).max(0.0);
        let max_y = ((fit.1 * zoom - canvas.h) / 2.0).max(0.0);
        assert_eq!(app.inspect_pan(), (50.0f32.min(max_x), 50.0f32.min(max_y)));
        // Motion continues from the last pointer position.
        let before = app.inspect_pan();
        assert!(app.inspect_pointer_motion((360.0, 260.0), canvas, fit));
        assert_eq!(
            app.inspect_pan(),
            ((before.0 + 10.0).min(max_x), (before.1 + 10.0).min(max_y))
        );
        // Extreme motion clamps to the slack.
        app.inspect_pointer_motion((10_000.0, 10_000.0), canvas, fit);
        assert_eq!(app.inspect_pan(), (max_x, max_y));
        // Release ends motion; further motion is ignored.
        app.inspect_pointer_release();
        assert!(!app.inspect_pan_active());
        assert!(!app.inspect_pointer_motion((100.0, 100.0), canvas, fit));
        assert_eq!(app.inspect_pan(), (max_x, max_y));
    }

    #[test]
    fn inspect_zoom_resets_when_selection_changes() {
        let mut app = menu_app();
        app.handle_action(KeyAction::Inspect);
        let canvas = Rect::from_xywh(0.0, 0.0, 800.0, 600.0);
        let fit = (400.0, 300.0);
        app.inspect_wheel(2.0, (400.0, 300.0), canvas, fit);
        assert!(app.inspect_zoom() > 1.0);
        // Moving to another image invalidates the stored zoom.
        app.handle_action(KeyAction::Down);
        assert_eq!(app.inspect_zoom(), 1.0);
        assert_eq!(app.inspect_pan(), (0.0, 0.0));
        // Zooming the new image starts fresh at 1.25x.
        app.inspect_wheel(1.0, (400.0, 300.0), canvas, fit);
        assert!((app.inspect_zoom() - 1.25).abs() < 1e-4);
        app.handle_action(KeyAction::Up);
        assert_eq!(app.inspect_zoom(), 1.0);
    }

    #[test]
    fn copy_text_uses_the_clipboard_hook_when_installed() {
        use std::cell::RefCell;
        use std::rc::Rc;
        let mut app = menu_app();
        // No hook yet: a clear error, not a panic.
        assert_eq!(
            app.copy_text("a.png"),
            Err("clipboard is not available".into())
        );
        let seen = Rc::new(RefCell::new(Vec::<String>::new()));
        let recorder = Rc::clone(&seen);
        app.set_clipboard_hook(Box::new(move |text: &str| {
            recorder.borrow_mut().push(text.to_string());
            Ok(())
        }));
        app.handle_action(KeyAction::Inspect);
        assert!(app.open_context_menu(None));
        assert_eq!(
            app.menu_activate(Some(0)),
            Outcome::InPlace(InPlaceAction::CopyPath(PathBuf::from("a.png")))
        );
        // The action carries the path; the hook receives the payload.
        assert_eq!(app.copy_text("a.png"), Ok(()));
        assert_eq!(*seen.borrow(), vec!["a.png".to_string()]);
        // A hook error is reported verbatim.
        app.set_clipboard_hook(Box::new(|_| Err("no display".into())));
        assert_eq!(app.copy_text("a.png"), Err("no display".into()));
    }

    #[test]
    fn menu_actions_pause_selection_changes_but_not_inspect_navigation() {
        let mut app = menu_app();
        app.handle_action(KeyAction::Inspect);
        app.handle_action(KeyAction::Down);
        assert_eq!(app.selected_entry().unwrap().text, "b.png");
        assert!(app.open_context_menu(None));
        // InspectUp/InspectDown do not move the file selection while open.
        assert_eq!(app.handle_action(KeyAction::InspectUp), Outcome::Continue);
        assert_eq!(app.handle_action(KeyAction::InspectDown), Outcome::Continue);
        assert_eq!(app.selected_entry().unwrap().text, "b.png");
        // Dismissing restores normal inspect navigation.
        app.menu_dismiss();
        app.handle_action(KeyAction::InspectUp);
        assert_eq!(app.selected_entry().unwrap().text, "a.png");
    }

    #[test]
    fn rtl_grid_visual_movement_flips_horizontal_axis_and_skips_unselectable() {
        let mut entries: Vec<Entry> = (0..8)
            .map(|i| media_entry(&format!("img{i:02}"), 1, None, false))
            .collect();
        entries[2].selectable = false;
        let mut app = App::new(ModeId::Images, entries, Settings::default());
        app.set_sort(Some(SortMode::Name));
        app.set_grid_columns(3);
        app.set_viewport_rows(6);
        app.set_chrome_rtl(true);
        assert_eq!(app.selected, Some(0));

        // Visual left is the NEXT logical item in an RTL grid; row 2 is
        // unselectable so the first move skips over it.
        app.handle_action(KeyAction::Left);
        assert_eq!(app.selected, Some(1));
        app.handle_action(KeyAction::Left);
        assert_eq!(
            app.selected,
            Some(3),
            "visual left skips unselectable row 2"
        );
        app.handle_action(KeyAction::Left);
        assert_eq!(app.selected, Some(4));
        // Visual right is the PREVIOUS logical item (skipping row 2 again).
        app.handle_action(KeyAction::Right);
        assert_eq!(app.selected, Some(3));
        app.handle_action(KeyAction::Right);
        assert_eq!(
            app.selected,
            Some(1),
            "visual right skips unselectable row 2"
        );
        // Vertical movement is unchanged (Down is next grid row).
        app.handle_action(KeyAction::Down);
        assert_eq!(app.selected, Some(4));
        app.handle_action(KeyAction::Up);
        assert_eq!(app.selected, Some(1));

        // Home/End remain logical first/last row.
        app.handle_action(KeyAction::Home);
        assert_eq!(app.selected, Some(0));
        app.handle_action(KeyAction::End);
        assert_eq!(app.selected, Some(7));
        app.handle_action(KeyAction::Home);
        assert_eq!(app.selected, Some(0));
    }

    #[test]
    fn rtl_chrome_leaves_list_and_inspect_pan_navigation_unchanged() {
        // List presets: Left/Up previous, Right/Down next regardless of RTL.
        let mut list = dmenu_app(&["a", "b", "c"]);
        list.set_chrome_rtl(true);
        assert_eq!(list.selected, Some(0));
        list.handle_action(KeyAction::Right);
        assert_eq!(list.selected, Some(1));
        list.handle_action(KeyAction::Down);
        assert_eq!(list.selected, Some(2));
        list.handle_action(KeyAction::Left);
        assert_eq!(list.selected, Some(1));
        list.handle_action(KeyAction::Up);
        assert_eq!(list.selected, Some(0));

        // Inspect pan keys keep their screen-visual meaning under RTL chrome:
        // InspectPanRight moves the image right (positive pan x) as in LTR.
        let entries = vec![
            media_entry("a.png", 10, Some(1), false),
            media_entry("b.png", 20, Some(2), false),
        ];
        let mut app = menu_app_from(entries);
        app.set_chrome_rtl(true);
        app.handle_action(KeyAction::Inspect);
        let canvas = Rect::from_xywh(0.0, 0.0, 800.0, 600.0);
        let fit = (400.0, 300.0);
        app.set_inspect_geometry(canvas, fit);
        app.inspect_wheel(4.0, (400.0, 300.0), canvas, fit);
        let before = app.inspect_pan();
        app.handle_action(KeyAction::InspectPanRight);
        let after = app.inspect_pan();
        assert!(
            after.0 > before.0,
            "pan-right must move the image right in RTL chrome too"
        );
        let before_y = app.inspect_pan().1;
        app.handle_action(KeyAction::InspectPanDown);
        assert!(app.inspect_pan().1 > before_y);
    }

    fn menu_app_from(entries: Vec<Entry>) -> App {
        let mut app = App::new(ModeId::Images, entries, Settings::default());
        app.set_sort(Some(SortMode::Name));
        app
    }

    #[test]
    fn status_toast_is_set_and_cleared_by_next_action_or_input() {
        let mut app = dmenu_app(&["a", "b"]);
        assert_eq!(app.status_text(), None);
        app.set_status("Copied path");
        assert_eq!(app.status_text(), Some("Copied path"));
        // Typing any accepted text clears the toast.
        assert!(app.insert_text("a"));
        assert_eq!(app.status_text(), None);
        // An unhandled control char is not input and leaves the toast alone.
        app.set_status("Copied path");
        assert!(!app.insert_text("\u{7}"));
        assert_eq!(app.status_text(), Some("Copied path"));
        // Backspace with a non-empty input clears it; on empty it does not.
        assert!(app.backspace());
        assert_eq!(app.status_text(), None);
        app.set_status("Copied path");
        assert!(!app.backspace());
        assert_eq!(app.status_text(), Some("Copied path"));
        // Selection change clears it.
        app.handle_action(KeyAction::Down);
        assert_eq!(app.status_text(), None);
        app.set_status("Copied path");
        // A no-op action (already at end) still counts as the next action.
        app.handle_action(KeyAction::End);
        assert_eq!(app.status_text(), None);
        // clear_input and replace_mode also clear it.
        app.insert_text("b");
        app.set_status("Copied path");
        assert!(app.clear_input());
        assert_eq!(app.status_text(), None);
        app.set_status("Copied path");
        app.replace_mode(ModeId::Dmenu, dmenu_entries(&["c"]), String::new());
        assert_eq!(app.status_text(), None);
        // Scroll clears only when the scroll offset actually moves.
        let many: Vec<String> = (0..40).map(|i| format!("item-{i}")).collect();
        let refs: Vec<&str> = many.iter().map(String::as_str).collect();
        let mut long = App::new(ModeId::Dmenu, dmenu_entries(&refs), Settings::default());
        long.set_status("Copied path");
        assert!(!long.scroll_by(0));
        assert_eq!(long.status_text(), Some("Copied path"));
        assert!(long.scroll_by(1));
        assert_eq!(long.status_text(), None);
    }

    fn parity_entries(names: &[(&str, ModeId, bool)]) -> Vec<Entry> {
        names
            .iter()
            .enumerate()
            .map(|(i, (name, origin, selectable))| {
                let mut entry = Entry::simple(*name, *origin);
                entry.selectable = *selectable;
                entry.source_index = i;
                entry
            })
            .collect()
    }

    fn parity_settings() -> Settings {
        Settings::default()
    }

    fn selected_text(app: &App) -> Option<&str> {
        app.selected_entry().map(|entry| entry.text.as_str())
    }

    #[test]
    fn selected_row_clamps_and_skips_nonselectable() {
        let entries = parity_entries(&[
            ("a", ModeId::Drun, true),
            ("b", ModeId::Drun, false),
            ("c", ModeId::Drun, true),
            ("d", ModeId::Drun, true),
        ]);
        for (row, expected) in [
            (Some(0usize), Some("a")),
            (Some(1), Some("c")),
            (Some(2), Some("c")),
            (Some(3), Some("d")),
            (Some(99), Some("d")),
        ] {
            let settings = Settings {
                selected_row: row,
                ..parity_settings()
            };
            let app = App::new(ModeId::Drun, entries.clone(), settings);
            assert_eq!(selected_text(&app), expected, "row {row:?}");
        }
        // All rows unselectable: nothing gets selected.
        let entries = parity_entries(&[("a", ModeId::Drun, false), ("b", ModeId::Drun, false)]);
        let settings = Settings {
            selected_row: Some(1),
            ..parity_settings()
        };
        let app = App::new(ModeId::Drun, entries, settings);
        assert_eq!(app.selected, None);
        // Empty rows: no panic.
        let settings = Settings {
            selected_row: Some(5),
            ..parity_settings()
        };
        let app = App::new(ModeId::Drun, Vec::new(), settings);
        assert_eq!(app.selected, None);
        // Scroll follows the clamped selection with a small viewport.
        let entries: Vec<Entry> = (0..20)
            .map(|i| Entry::simple(format!("item-{i}"), ModeId::Drun))
            .collect();
        let settings = Settings {
            selected_row: Some(15),
            viewport_rows: 4,
            ..parity_settings()
        };
        let app = App::new(ModeId::Drun, entries, settings);
        assert_eq!(app.selected, Some(15));
        assert_eq!(selected_text(&app), Some(visible_texts(&app)[15].as_str()));
        assert!(app.scroll > 0);
        assert!(app.selected.unwrap() >= app.scroll);
    }

    #[test]
    fn select_flag_exact_text_only_in_filtered_rows() {
        let entries = parity_entries(&[
            ("alpha", ModeId::Drun, true),
            ("alphabet", ModeId::Drun, true),
            ("beta", ModeId::Drun, true),
            ("gamma", ModeId::Drun, false),
        ]);
        // Exact text match within filtered rows.
        let settings = Settings {
            initial_filter: "al".to_string(),
            select_text: Some("alphabet".to_string()),
            ..parity_settings()
        };
        let app = App::new(ModeId::Drun, entries.clone(), settings);
        assert_eq!(visible_texts(&app), vec!["alpha", "alphabet"]);
        assert_eq!(selected_text(&app), Some("alphabet"));
        // Absent from filtered rows: warning path leaves normal selection.
        let settings = Settings {
            initial_filter: "al".to_string(),
            select_text: Some("beta".to_string()),
            ..parity_settings()
        };
        let app = App::new(ModeId::Drun, entries.clone(), settings);
        assert_eq!(selected_text(&app), Some("alpha"));
        // Non-selectable exact match is treated as absent.
        let settings = Settings {
            select_text: Some("gamma".to_string()),
            ..parity_settings()
        };
        let app = App::new(ModeId::Drun, entries.clone(), settings);
        assert_eq!(selected_text(&app), Some("alpha"));
        // No filter: exact match selects the row.
        let settings = Settings {
            select_text: Some("beta".to_string()),
            ..parity_settings()
        };
        let app = App::new(ModeId::Drun, entries.clone(), settings);
        assert_eq!(selected_text(&app), Some("beta"));
        // Substring is not an exact match.
        let settings = Settings {
            select_text: Some("alph".to_string()),
            ..parity_settings()
        };
        let app = App::new(ModeId::Drun, entries, settings);
        assert_eq!(selected_text(&app), Some("alpha"));
    }

    #[test]
    fn filter_sets_initial_query_and_filters_including_dmenu() {
        let entries = parity_entries(&[
            ("alpha", ModeId::Drun, true),
            ("beta", ModeId::Drun, true),
            ("best", ModeId::Drun, true),
        ]);
        let settings = Settings {
            initial_filter: "be".to_string(),
            ..parity_settings()
        };
        let mut app = App::new(ModeId::Drun, entries, settings);
        assert_eq!(app.input, "be");
        assert_eq!(visible_texts(&app), vec!["best", "beta"]);
        assert_eq!(selected_text(&app), Some("best"));
        assert!(app.clear_input());
        assert_eq!(visible_texts(&app).len(), 3);

        // Dmenu: filter active before rows stream in.
        let settings = Settings {
            initial_filter: "be".to_string(),
            ..parity_settings()
        };
        let mut app = App::new(ModeId::Dmenu, Vec::new(), settings);
        assert_eq!(app.input, "be");
        assert!(app.rows.is_empty());
        app.append_entries(dmenu_entries(&["beta", "alpha"]));
        assert_eq!(visible_texts(&app), vec!["beta"]);
        assert_eq!(selected_text(&app), Some("beta"));
        app.append_entries(dmenu_entries(&["best"]));
        assert_eq!(visible_texts(&app), vec!["beta", "best"]);
    }

    #[test]
    fn auto_select_picks_sole_selectable_row() {
        // Two visible rows, one selectable.
        let entries = parity_entries(&[
            ("alpha", ModeId::Drun, true),
            ("alpine", ModeId::Drun, false),
        ]);
        let settings = Settings {
            auto_select: true,
            ..parity_settings()
        };
        let mut app = App::new(ModeId::Drun, entries.clone(), settings);
        app.insert_text("al");
        assert_eq!(visible_texts(&app).len(), 2);
        assert_eq!(selected_text(&app), Some("alpha"));
        // Does not accept: input and rows are unchanged.
        assert_eq!(app.input, "al");
        // Sole selectable selected even after the selection was cleared.
        app.selected = None;
        app.apply_auto_select();
        assert_eq!(selected_text(&app), Some("alpha"));
        // Two selectable rows: auto-select leaves an existing selection alone.
        let entries = parity_entries(&[
            ("alpha", ModeId::Drun, true),
            ("alpine", ModeId::Drun, true),
        ]);
        let settings = Settings {
            auto_select: true,
            ..parity_settings()
        };
        let mut app = App::new(ModeId::Drun, entries, settings);
        app.insert_text("al");
        app.selected = Some(1);
        app.apply_auto_select();
        assert_eq!(selected_text(&app), Some("alpine"));
        // Empty input: auto-select is inert.
        app.clear_input();
        app.selected = None;
        app.apply_auto_select();
        assert_eq!(app.selected, None);
        // Without auto_select, a cleared selection stays cleared.
        let entries = parity_entries(&[
            ("alpha", ModeId::Drun, true),
            ("alpine", ModeId::Drun, false),
        ]);
        let mut app = App::new(ModeId::Drun, entries, parity_settings());
        app.insert_text("al");
        app.selected = None;
        app.apply_auto_select();
        assert_eq!(app.selected, None);
    }

    #[test]
    fn combi_scope_filters_origin_and_strips_prefix() {
        let entries = parity_entries(&[
            ("alpha", ModeId::Drun, true),
            ("alpine", ModeId::Run, true),
            (">foo", ModeId::Drun, true),
            ("wall-a", ModeId::Images, true),
            ("file-a", ModeId::Filebrowser, true),
            ("win-a", ModeId::Window, true),
            ("ssh-a", ModeId::Ssh, true),
        ]);
        let app_for = |input: &str| {
            let mut app = App::new(ModeId::Combi, entries.clone(), parity_settings());
            app.insert_text(input);
            app
        };
        let app = app_for("dr al");
        assert_eq!(app.scope, Some(ModeId::Drun));
        assert_eq!(app.scope_chip_text().as_deref(), Some("[drun]"));
        assert_eq!(visible_texts(&app), vec!["alpha"]);

        // Case-insensitive prefix, extra spaces; prefix only lists all origin rows.
        let app = app_for("  DR   ");
        assert_eq!(app.scope, Some(ModeId::Drun));
        assert_eq!(visible_texts(&app), vec![">foo", "alpha"]);

        for (input, mode, expected) in [
            ("run al", ModeId::Run, vec!["alpine"]),
            ("img wall", ModeId::Images, vec!["wall-a"]),
            ("images wall", ModeId::Images, vec!["wall-a"]),
            ("wallpaper wall", ModeId::Images, vec!["wall-a"]),
            ("fb file", ModeId::Filebrowser, vec!["file-a"]),
            ("files file", ModeId::Filebrowser, vec!["file-a"]),
            ("filebrowser file", ModeId::Filebrowser, vec!["file-a"]),
            ("win win", ModeId::Window, vec!["win-a"]),
            ("window win", ModeId::Window, vec!["win-a"]),
            ("ssh ssh", ModeId::Ssh, vec!["ssh-a"]),
        ] {
            let app = app_for(input);
            assert_eq!(app.scope, Some(mode), "{input}");
            assert_eq!(visible_texts(&app), expected, "{input}");
            assert_eq!(
                app.scope_chip_text().as_deref(),
                Some(format!("[{}]", mode.as_str()).as_str()),
                "{input}"
            );
        }
        // Prefix-only token with no trailing space matches the origin too.
        let app = app_for("img");
        assert_eq!(app.scope, Some(ModeId::Images));
        assert_eq!(visible_texts(&app), vec!["wall-a"]);

        // Literal forms: no scope, no origin filtering.
        let app = app_for("dr>foo");
        assert_eq!(app.scope, None);
        assert_eq!(app.scope_chip_text(), None);
        let app = app_for("dr\\>foo");
        assert_eq!(app.scope, None);
        let app = app_for("zz foo");
        assert_eq!(app.scope, None);
        // Escaped '>' in the remainder still scopes.
        let app = app_for("dr \\>foo");
        assert_eq!(app.scope, Some(ModeId::Drun));
        assert_eq!(visible_texts(&app), vec![">foo"]);
        // Outside combi the same text is a literal query.
        let mut plain = App::new(
            ModeId::Drun,
            parity_entries(&[("dr foo", ModeId::Drun, true)]),
            parity_settings(),
        );
        plain.insert_text("dr foo");
        assert_eq!(plain.scope, None);
        assert_eq!(visible_texts(&plain), vec!["dr foo"]);
    }

    #[test]
    fn combi_scope_clears_on_mode_switch_and_clear_input() {
        let entries = parity_entries(&[
            ("alpha", ModeId::Drun, true),
            ("file-a", ModeId::Filebrowser, true),
        ]);
        let mut app = App::new(ModeId::Combi, entries.clone(), parity_settings());
        app.insert_text("dr al");
        assert_eq!(app.scope, Some(ModeId::Drun));
        assert_eq!(app.scope_chip_text().as_deref(), Some("[drun]"));
        // Clearing the input removes the prefix and scope.
        assert!(app.clear_input());
        assert_eq!(app.scope, None);
        assert_eq!(app.scope_chip_text(), None);
        // Removing the prefix char by char clears the scope.
        app.insert_text("dr al");
        for _ in 0..4 {
            app.backspace();
        }
        assert_eq!(app.scope, None);
        // Switching to a non-combi mode clears it.
        app.clear_input();
        app.insert_text("dr");
        assert_eq!(app.scope, Some(ModeId::Drun));
        app.replace_mode(ModeId::Filebrowser, entries, String::new());
        assert_eq!(app.scope, None);
        assert_eq!(app.scope_chip_text(), None);
        // Non-combi instances never report a chip, even with a prefix query.
        app.insert_text("dr ");
        assert_eq!(app.scope, None);
        assert_eq!(app.scope_chip_text(), None);
    }

    #[test]
    fn counter_counts_visible_rows_and_total_entries() {
        let entries = parity_entries(&[
            ("alpha", ModeId::Drun, true),
            ("alpine", ModeId::Drun, false),
            ("beta", ModeId::Drun, true),
            ("gamma", ModeId::Drun, true),
            ("delta", ModeId::Drun, true),
        ]);
        let settings = Settings {
            show_counter: true,
            ..parity_settings()
        };
        let mut app = App::new(ModeId::Drun, entries.clone(), settings.clone());
        assert_eq!(app.counter_text().as_deref(), Some("5/5"));
        app.insert_text("al");
        // Non-selectable visible rows count in matched.
        assert_eq!(visible_texts(&app), vec!["alpha", "alpine"]);
        assert_eq!(app.counter_text().as_deref(), Some("2/5"));
        app.clear_input();
        app.insert_text("zzz");
        assert_eq!(app.counter_text().as_deref(), Some("0/5"));
        // Off by default.
        let app = App::new(ModeId::Drun, entries.clone(), parity_settings());
        assert_eq!(app.counter_text(), None);
        // Filebrowser: hidden dotfiles count in total but not in matched rows.
        let browser = parity_entries(&[
            (".hidden", ModeId::Filebrowser, true),
            ("visible1", ModeId::Filebrowser, true),
            ("visible2", ModeId::Filebrowser, true),
        ]);
        let settings = Settings {
            show_counter: true,
            ..parity_settings()
        };
        let app = App::new(ModeId::Filebrowser, browser, settings);
        assert_eq!(visible_texts(&app), vec!["visible1", "visible2"]);
        assert_eq!(app.counter_text().as_deref(), Some("2/3"));
        // Dmenu: starts 0/0 and follows streamed batches.
        let settings = Settings {
            show_counter: true,
            ..parity_settings()
        };
        let mut app = App::new(ModeId::Dmenu, Vec::new(), settings);
        assert_eq!(app.counter_text().as_deref(), Some("0/0"));
        app.append_entries(dmenu_entries(&["a", "b"]));
        assert_eq!(app.counter_text().as_deref(), Some("2/2"));
        // Combi: total is the merged (post-cap) entry count.
        let combi = parity_entries(&[("alpha", ModeId::Drun, true), ("run-a", ModeId::Run, true)]);
        let settings = Settings {
            show_counter: true,
            ..parity_settings()
        };
        let mut app = App::new(ModeId::Combi, combi, settings);
        app.insert_text("dr ");
        assert_eq!(app.counter_text().as_deref(), Some("1/2"));
    }

    #[test]
    fn hover_select_does_not_fight_auto_select() {
        let entries = parity_entries(&[
            ("alpha", ModeId::Drun, true),
            ("alpine", ModeId::Drun, true),
            ("beta", ModeId::Drun, true),
        ]);
        let settings = Settings {
            auto_select: true,
            mouse: MouseConfig {
                hover_select: true,
                ..MouseConfig::default()
            },
            ..parity_settings()
        };
        let mut app = App::new(ModeId::Drun, entries, settings);
        assert!(app.mouse.hover_select);
        // Pointer selection sticks until the next filter update.
        app.set_hovered(Some(2));
        assert!(app.select_row_at(2));
        assert_eq!(selected_text(&app), Some("beta"));
        // Typing leaves a single selectable match: auto-select keeps it selected.
        app.insert_text("alp");
        assert_eq!(visible_texts(&app), vec!["alpha", "alpine"]);
        assert_eq!(selected_text(&app), Some("alpha"));
        // A filter update that still leaves two selectable rows keeps the first.
        app.selected = Some(1);
        app.recompute();
        assert_eq!(selected_text(&app), Some("alpha"));
    }

    #[test]
    fn mesg_placeholder_fields_from_settings() {
        let settings = Settings {
            mesg: Some(String::new()),
            placeholder: Some(String::new()),
            ..parity_settings()
        };
        let app = App::new(ModeId::Drun, Vec::new(), settings);
        assert_eq!(app.mesg, None);
        assert_eq!(app.placeholder, None);
        assert_eq!(app.placeholder_text(), None);

        let settings = Settings {
            mesg: Some("hello".to_string()),
            placeholder: Some("type here".to_string()),
            show_counter: true,
            auto_select: true,
            ..parity_settings()
        };
        let mut app = App::new(ModeId::Drun, Vec::new(), settings);
        assert_eq!(app.mesg.as_deref(), Some("hello"));
        assert_eq!(app.placeholder.as_deref(), Some("type here"));
        assert_eq!(app.placeholder_text(), Some("type here"));
        // Placeholder hides as soon as input is non-empty.
        app.insert_text("a");
        assert_eq!(app.placeholder_text(), None);
        assert_eq!(app.mesg.as_deref(), Some("hello"));
        assert!(app.show_counter);
        assert!(app.auto_select);

        // Defaults leave everything off/absent.
        let app = App::new(ModeId::Drun, Vec::new(), Settings::default());
        assert_eq!(app.mesg, None);
        assert_eq!(app.placeholder, None);
        assert_eq!(app.placeholder_text(), None);
        assert!(!app.show_counter);
        assert!(!app.auto_select);
        assert_eq!(app.scope, None);
    }

    #[test]
    fn placeholder_shows_when_input_empty_even_in_password_mode() {
        let settings = Settings {
            password: true,
            placeholder: Some("type…".to_string()),
            ..parity_settings()
        };
        let mut app = App::new(ModeId::Drun, Vec::new(), settings);
        assert!(app.password);
        assert_eq!(app.placeholder_text(), Some("type…"));
        app.insert_text("a");
        assert_eq!(app.placeholder_text(), None);
        app.backspace();
        assert_eq!(app.placeholder_text(), Some("type…"));
    }

    #[test]
    fn selected_row_and_select_defer_in_dmenu_until_first_batch() {
        let settings = Settings {
            selected_row: Some(1),
            ..parity_settings()
        };
        let mut app = App::new(ModeId::Dmenu, Vec::new(), settings);
        assert_eq!(app.pending_selected_row, Some(1));
        assert_eq!(app.selected, None);
        app.append_entries(dmenu_entries(&["a", "b", "c"]));
        assert_eq!(app.pending_selected_row, None);
        assert_eq!(selected_text(&app), Some("b"));
        // --select deferred the same way and consumed on the first batch.
        let settings = Settings {
            select_text: Some("c".to_string()),
            ..parity_settings()
        };
        let mut app = App::new(ModeId::Dmenu, Vec::new(), settings);
        app.append_entries(dmenu_entries(&["a", "b", "c"]));
        assert_eq!(app.pending_select_text, None);
        assert_eq!(selected_text(&app), Some("c"));
        // Filter + select + selected-row: filter first, then row selection.
        let settings = Settings {
            initial_filter: "al".to_string(),
            selected_row: Some(1),
            ..parity_settings()
        };
        let mut app = App::new(ModeId::Dmenu, Vec::new(), settings);
        app.append_entries(dmenu_entries(&["alpha", "alpine", "beta"]));
        assert_eq!(visible_texts(&app), vec!["alpha", "alpine"]);
        assert_eq!(selected_text(&app), Some("alpine"));
    }

    // --- Favorites overlay, slideshow, HUD mtime (P4-C) -------------------

    fn favorite_paths(app: &App) -> Vec<String> {
        app.favorites
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn app_favorite_add_remove_selected() {
        let mut app = images_app(vec![
            media_entry("a.png", 10, Some(100), false),
            media_entry("b.png", 20, Some(200), false),
        ]);
        app.set_favorites(vec![PathBuf::from("a.png")]);
        assert_eq!(favorite_paths(&app), vec!["a.png"]);
        assert!(app.is_favorite(Path::new("a.png")));
        assert!(!app.is_favorite(Path::new("b.png")));
        assert!(!app.favorites_dirty());

        // Adding the already-effective selection is a no-op.
        assert!(!app.favorite_add_selected());
        assert!(!app.favorites_dirty());

        assert!(app.select_matching("b.png", None));
        assert!(app.favorite_add_selected());
        assert_eq!(favorite_paths(&app), vec!["a.png", "b.png"]);
        assert!(app.is_favorite(Path::new("b.png")));
        assert!(app.favorites_dirty());
        // Second add does not duplicate and does not report a change.
        assert!(!app.favorite_add_selected());
        assert_eq!(favorite_paths(&app), vec!["a.png", "b.png"]);

        // Removing reverses the overlay and keeps the row selected.
        assert!(app.favorite_remove_selected());
        assert_eq!(favorite_paths(&app), vec!["a.png"]);
        assert!(!app.is_favorite(Path::new("b.png")));
        assert_eq!(app.selected_entry().unwrap().text, "b.png");
        assert!(!app.favorite_remove_selected());

        // toggle_path works both directions and reports the new membership.
        app.set_favorites(vec![PathBuf::from("a.png")]);
        assert!(app.favorite_toggle_path(Path::new("c.png")));
        assert!(!app.favorite_toggle_path(Path::new("a.png")));
        assert_eq!(favorite_paths(&app), vec!["c.png"]);

        // Non-browser modes ignore favorites edits.
        let mut drun = App::new(
            ModeId::Drun,
            vec![media_entry("tool", 1, None, false)],
            Settings::default(),
        );
        assert!(!drun.favorite_add_selected());
        assert!(!drun.favorites_dirty());
    }

    #[test]
    fn app_favorites_overlay_merges_and_persists_flag() {
        let mut app = images_app(vec![
            media_entry("a.png", 10, None, false),
            media_entry("b.png", 20, None, false),
        ]);
        app.set_favorites(vec![PathBuf::from("a.png"), PathBuf::from("b.png")]);
        let mut overlay = FavoritesOverlay::default();
        overlay.add(Path::new("c.png"));
        overlay.remove(Path::new("a.png"));
        app.apply_favorites_overlay(overlay.clone());
        assert_eq!(favorite_paths(&app), vec!["b.png", "c.png"]);
        assert!(!app.favorites_dirty());

        // set_favorites replaces the base but keeps the applied overlay.
        app.set_favorites(vec![PathBuf::from("a.png"), PathBuf::from("d.png")]);
        assert_eq!(favorite_paths(&app), vec!["d.png", "c.png"]);
        let (base, snapshot) = app.favorites_snapshot();
        assert_eq!(base, vec![PathBuf::from("a.png"), PathBuf::from("d.png")]);
        assert_eq!(snapshot, overlay);

        // The dirty flag is taken once and cleared. "b.png" is a row that is
        // not yet effective (only a.png/d.png are configured; overlay removes
        // a.png and adds c.png/d.png), so add then remove it.
        assert!(app.select_matching("b.png", None));
        assert!(!app.is_favorite(Path::new("b.png")));
        assert!(app.favorite_add_selected());
        assert!(app.is_favorite(Path::new("b.png")));
        assert!(app.favorites_dirty());
        assert!(app.take_favorites_dirty());
        assert!(!app.favorites_dirty());
        assert!(!app.take_favorites_dirty());
        assert!(app.favorite_remove_selected());
        assert!(app.favorites_dirty());
        assert!(app.take_favorites_dirty());
        let (_, snapshot) = app.favorites_snapshot();
        assert!(snapshot.is_removed(Path::new("b.png")));
        assert!(!snapshot.is_added(Path::new("b.png")));
    }

    #[test]
    fn slideshow_toggle_and_interval() {
        let mut app = images_app(vec![
            media_entry("a.png", 10, None, false),
            media_entry("b.png", 20, None, false),
        ]);
        let now = Instant::now();
        assert!(!app.slideshow_active());
        assert_eq!(app.slideshow_deadline(), None);
        // Default interval is 5 s from the toggle instant.
        assert!(app.toggle_slideshow(now));
        assert!(app.slideshow_active());
        assert_eq!(app.slideshow_deadline(), Some(now + Duration::from_secs(5)));
        assert!(!app.slideshow_due(now));
        assert!(app.slideshow_due(now + Duration::from_secs(5)));
        // Toggling again stops it.
        assert!(!app.toggle_slideshow(now));
        assert!(!app.slideshow_active());
        assert_eq!(app.slideshow_deadline(), None);

        // Interval changes clamp and reschedule an active run from now.
        app.set_slideshow_interval(Duration::from_millis(10));
        let t0 = Instant::now();
        assert!(app.toggle_slideshow(t0));
        assert_eq!(
            app.slideshow_deadline(),
            Some(t0 + Duration::from_millis(500))
        );
        let before = Instant::now();
        app.set_slideshow_interval(Duration::from_secs(2));
        let after = Instant::now();
        let deadline = app.slideshow_deadline().unwrap();
        assert!(deadline >= before + Duration::from_secs(2));
        assert!(deadline <= after + Duration::from_secs(2));
        app.set_slideshow_interval(Duration::from_secs(9999));
        assert!(app.slideshow_deadline().unwrap() <= Instant::now() + Duration::from_secs(3600));
        assert!(app.slideshow_deadline().unwrap() > Instant::now() + Duration::from_secs(3599));

        // Non-browser and empty apps never start a slideshow.
        let mut dmenu = dmenu_app(&["a", "b"]);
        assert!(!dmenu.toggle_slideshow(Instant::now()));
        assert!(!dmenu.slideshow_active());
        let mut empty = images_app(Vec::new());
        assert!(!empty.toggle_slideshow(Instant::now()));
        assert!(!empty.slideshow_active());
    }

    #[test]
    fn slideshow_poll_advances_and_wraps() {
        let mut app = images_app(vec![
            media_entry("a.png", 10, None, false),
            media_entry("b.png", 20, None, false),
            media_entry("c.png", 30, None, false),
        ]);
        let t0 = Instant::now();
        assert!(app.toggle_slideshow(t0));
        assert_eq!(app.selected_entry().unwrap().text, "a.png");
        // Not due: no selection change.
        assert_eq!(app.slideshow_poll(t0 + Duration::from_millis(4999)), None);
        assert_eq!(app.selected_entry().unwrap().text, "a.png");

        // At due: advances exactly one row and re-arms from the tick.
        let t1 = t0 + Duration::from_secs(5);
        assert_eq!(app.slideshow_poll(t1), Some(PathBuf::from("b.png")));
        assert_eq!(app.selected_entry().unwrap().text, "b.png");
        assert_eq!(app.slideshow_deadline(), Some(t1 + Duration::from_secs(5)));
        assert!(app.slideshow_active());
        // A second poll at the same instant does not advance twice.
        assert_eq!(app.slideshow_poll(t1), None);
        assert_eq!(app.selected_entry().unwrap().text, "b.png");

        // Late tick: one advance, next due measured from the late tick.
        let late = t1 + Duration::from_secs(12);
        assert_eq!(app.slideshow_poll(late), Some(PathBuf::from("c.png")));
        assert_eq!(
            app.slideshow_deadline(),
            Some(late + Duration::from_secs(5))
        );

        // Last row wraps around to the first selectable row.
        let t2 = late + Duration::from_secs(5);
        assert_eq!(app.slideshow_poll(t2), Some(PathBuf::from("a.png")));
        assert_eq!(app.selected_entry().unwrap().text, "a.png");

        // Inactive slideshow never advances.
        app.stop_slideshow();
        assert_eq!(app.slideshow_poll(t2 + Duration::from_secs(60)), None);
        assert_eq!(app.selected_entry().unwrap().text, "a.png");
        assert!(app.slideshow_poll(t2).is_none());
    }

    #[test]
    fn slideshow_poll_returns_image_path_only() {
        // A directory row in the filebrowser advances selection without
        // requesting a wallpaper apply.
        let mut note = media_entry("note.txt", 1, None, false);
        note.media.as_mut().unwrap().format = None;
        let mut app = App::new(
            ModeId::Filebrowser,
            vec![media_entry("dir", 0, None, true), note],
            Settings::default(),
        );
        app.set_sort(Some(SortMode::Name));
        let t0 = Instant::now();
        assert!(app.toggle_slideshow(t0));
        assert_eq!(app.selected_entry().unwrap().text, "dir");
        let t1 = t0 + Duration::from_secs(5);
        assert_eq!(app.slideshow_poll(t1), None);
        assert_eq!(app.selected_entry().unwrap().text, "note.txt");
        // The run keeps going even when the advanced row is not an image.
        assert!(app.slideshow_active());
        assert_eq!(app.slideshow_deadline(), Some(t1 + Duration::from_secs(5)));

        // In inspect mode only inspectable images are advance targets.
        let mut inspect = images_app(vec![
            media_entry("a.png", 10, None, false),
            media_entry("sub", 0, None, true),
            media_entry("b.png", 20, None, false),
        ]);
        inspect.handle_action(KeyAction::Inspect);
        assert!(inspect.inspect_active());
        let t0 = Instant::now();
        assert!(inspect.toggle_slideshow(t0));
        assert_eq!(
            inspect.slideshow_poll(t0 + Duration::from_secs(5)),
            Some(PathBuf::from("b.png"))
        );
        assert_eq!(inspect.selected_entry().unwrap().text, "b.png");
    }

    #[test]
    fn slideshow_stops_on_manual_events() {
        let entries = || {
            vec![
                media_entry("a.png", 10, None, false),
                media_entry("b.png", 20, None, false),
            ]
        };
        let start = |app: &mut App, t0: Instant| {
            assert!(app.toggle_slideshow(t0));
            assert!(app.slideshow_active());
        };
        let t0 = Instant::now();
        // Manual navigation, accept, cancel.
        for action in [
            KeyAction::Down,
            KeyAction::Up,
            KeyAction::PageDown,
            KeyAction::End,
            KeyAction::Accept,
            KeyAction::Cancel,
        ] {
            let mut app = images_app(entries());
            start(&mut app, t0);
            let _ = app.handle_action(action);
            assert!(!app.slideshow_active(), "{action:?} stopped slideshow");
            assert_eq!(app.slideshow_deadline(), None);
        }
        // Pointer selection.
        let mut app = images_app(entries());
        start(&mut app, t0);
        assert!(app.select_row_at(1));
        assert!(!app.slideshow_active());
        // Clicking the already-selected row still stops it.
        let mut app = images_app(entries());
        start(&mut app, t0);
        assert!(!app.select_row_at(0));
        assert!(!app.slideshow_active());
        // Mode replacement.
        let mut app = images_app(entries());
        start(&mut app, t0);
        app.replace_mode(ModeId::Images, entries(), String::new());
        assert!(!app.slideshow_active());
        // Text editing.
        let mut app = images_app(entries());
        start(&mut app, t0);
        assert!(app.insert_text("x"));
        assert!(!app.slideshow_active());
        let mut app = images_app(entries());
        start(&mut app, t0);
        app.insert_text("x");
        assert!(app.backspace());
        assert!(!app.slideshow_active());
        // Leaving inspect via Cancel stops; entering inspect does not.
        let mut app = images_app(entries());
        start(&mut app, t0);
        app.handle_action(KeyAction::Inspect);
        assert!(app.inspect_active());
        assert!(app.slideshow_active());
        app.handle_action(KeyAction::Cancel);
        assert!(!app.inspect_active());
        assert!(!app.slideshow_active());
        // Opening the context menu stops.
        let mut app = images_app(entries());
        app.handle_action(KeyAction::Inspect);
        start(&mut app, t0);
        assert!(app.open_context_menu(None));
        assert!(!app.slideshow_active());
        // The slideshow's own advance does not stop the run.
        let mut app = images_app(entries());
        start(&mut app, t0);
        assert!(app.slideshow_poll(t0 + Duration::from_secs(5)).is_some());
        assert!(app.slideshow_active());
    }

    #[test]
    fn slideshow_survives_zoom_and_hud_toggle() {
        let mut app = images_app(vec![
            media_entry("a.png", 10, None, false),
            media_entry("b.png", 20, None, false),
        ]);
        app.handle_action(KeyAction::Inspect);
        assert!(app.inspect_active());
        let t0 = Instant::now();
        assert!(app.toggle_slideshow(t0));
        app.handle_action(KeyAction::InspectHud);
        assert!(app.slideshow_active());
        app.handle_action(KeyAction::InspectZoomIn);
        assert!(app.slideshow_active());
        app.handle_action(KeyAction::InspectZoomReset);
        assert!(app.slideshow_active());
        assert_eq!(app.slideshow_deadline(), Some(t0 + Duration::from_secs(5)));
    }

    #[test]
    fn hud_mtime_cache_rebuilds_only_on_selection_change() {
        let modified = 1_700_000_000u64;
        let mut app = images_app(vec![
            media_entry("a.png", 10, Some(modified), false),
            media_entry("b.png", 20, None, false),
            media_entry("c.png", 30, Some(modified + 3660), false),
        ]);
        let expected = format_timestamp_local(modified as i64);
        assert_eq!(expected.len(), 16);
        assert_eq!(app.hud_mtime_text(), Some(expected.clone()));
        let key = app.hud_mtime.borrow().key;
        assert_eq!(key, Some((Some(0), app.rows[0].entry, modified)));

        // Hit: the cached string is returned without reformatting.
        app.hud_mtime.borrow_mut().text = Some("sentinel".to_string());
        assert_eq!(app.hud_mtime_text(), Some("sentinel".to_string()));

        // Selection change invalidates the cache and rebuilds the string.
        assert!(app.select_matching("b.png", None));
        assert_eq!(app.hud_mtime_text(), None);
        assert!(app.select_matching("c.png", None));
        let second = format_timestamp_local((modified + 3660) as i64);
        assert_eq!(app.hud_mtime_text(), Some(second));
        assert_ne!(
            app.hud_mtime.borrow().key,
            Some((Some(0), app.rows[0].entry, modified))
        );
        // Re-reading the same selection is a cache hit.
        app.hud_mtime.borrow_mut().text = Some("sentinel-2".to_string());
        assert_eq!(app.hud_mtime_text(), Some("sentinel-2".to_string()));
    }

    // --- P4-D: multi-select marks, batch acceptance, window actions -----

    fn launch_entry(name: &str, bias: i32, frecency: Option<&str>) -> Entry {
        let spec = CommandSpec {
            program: format!("/usr/bin/{name}"),
            args: vec![],
            cwd: None,
            terminal: false,
        };
        Entry {
            text: name.to_string(),
            extra: None,
            info: None,
            icon: None,
            selectable: true,
            source_index: 0,
            action: Action::Launch(spec),
            bias,
            frecency_key: frecency.map(str::to_string),
            origin: ModeId::Drun,
            media: None,
        }
    }

    fn dir_entry(name: &str) -> Entry {
        let mut entry = media_entry(name, 0, None, true);
        entry.action = Action::OpenDirectory(PathBuf::from(name));
        entry
    }

    fn wallpaper_entry(name: &str) -> Entry {
        let mut entry = media_entry(name, 10, None, false);
        entry.action = Action::Wallpaper(PathBuf::from(format!("/tmp/{name}")));
        entry
    }

    #[test]
    fn toggle_mark_row_flips_marks_without_moving_selection() {
        let mut app = dmenu_app(&["a", "b", "c", "d"]);
        app.multi_select = true;
        assert_eq!(app.selected, Some(0));
        assert!(app.toggle_mark_row(1));
        assert!(app.is_marked(1));
        assert_eq!(app.selected, Some(0), "Ctrl+click must not move selection");
        assert_eq!(app.mark_anchor, Some(1));
        assert!(app.toggle_mark_row(1));
        assert!(!app.is_marked(1), "second toggle unmarks");
        assert_eq!(app.selected, Some(0));
        assert!(!app.toggle_mark_row(9), "out-of-range row is ignored");
    }

    #[test]
    fn mark_range_to_marks_between_anchor_and_row_and_is_insert_only() {
        let mut app = dmenu_app(&["a", "b", "c", "d", "e"]);
        app.multi_select = true;
        // First Shift+click with no anchor starts from the selected row (0).
        assert!(app.mark_range_to(2));
        assert_eq!(app.marked_entries_in_row_order(), vec![0, 1, 2]);
        assert_eq!(app.mark_anchor, Some(2));
        // Extending forward from the new anchor marks only the new rows.
        assert!(app.mark_range_to(4));
        assert_eq!(app.marked_entries_in_row_order(), vec![0, 1, 2, 3, 4]);
        // Shrinking the range is insert-only: nothing gets unmarked.
        assert!(!app.mark_range_to(1));
        assert_eq!(app.marked_entries_in_row_order(), vec![0, 1, 2, 3, 4]);
        assert_eq!(app.mark_anchor, Some(1));
        assert!(!app.mark_range_to(99), "out-of-range row is ignored");
    }

    #[test]
    fn mark_range_to_uses_selected_when_anchor_is_none_and_skips_unselectable() {
        let mut entries = dmenu_entries(&["a", "b", "c", "d"]);
        entries[1].selectable = false;
        let mut app = App::new(ModeId::Dmenu, entries, Settings::default());
        app.multi_select = true;
        app.handle_action(KeyAction::Down);
        assert_eq!(app.selected, Some(2));
        assert_eq!(app.mark_anchor, None);
        assert!(app.mark_range_to(3));
        assert_eq!(app.marked_entries_in_row_order(), vec![2, 3]);
        assert!(!app.is_marked(1), "nonselectable row is never marked");
        // Ctrl+click on a nonselectable row does nothing.
        let mut entries = dmenu_entries(&["a", "b"]);
        entries[0].selectable = false;
        let mut app = App::new(ModeId::Dmenu, entries, Settings::default());
        app.multi_select = true;
        assert!(!app.toggle_mark_row(0));
        assert!(!app.is_marked(0));
    }

    #[test]
    fn marks_survive_filtering_but_hidden_rows_are_not_returned() {
        let mut app = dmenu_app(&["alpha", "beta", "alps"]);
        app.multi_select = true;
        assert!(app.toggle_mark_row(0));
        assert!(app.toggle_mark_row(1));
        assert!(app.toggle_mark_row(2));
        app.insert_text("al");
        assert_eq!(row_texts(&app).len(), 2);
        let mut visible_marks = app.marked_entries_in_row_order();
        visible_marks.sort_unstable();
        assert_eq!(visible_marks, vec![0, 2]);
        assert!(app.is_marked(1), "the hidden mark itself is kept");
        assert_eq!(
            app.mark_anchor, None,
            "filter change drops the range anchor"
        );
        match app.handle_action(KeyAction::Accept) {
            Outcome::Accept(Selection::Dmenu(items)) => {
                let mut texts: Vec<&str> = items.iter().map(|item| item.text.as_str()).collect();
                texts.sort_unstable();
                assert_eq!(texts, vec!["alpha", "alps"], "only visible marked rows");
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
        // Clearing the filter brings the hidden mark back.
        app.backspace();
        app.backspace();
        assert_eq!(app.marked_entries_in_row_order(), vec![0, 1, 2]);
    }

    #[test]
    fn marked_dmenu_rows_are_merged_in_row_order_not_source_order() {
        let mut entries = dmenu_entries(&["alpha", "alpine"]);
        entries[1].bias = 100;
        let mut app = App::new(ModeId::Dmenu, entries, Settings::default());
        app.multi_select = true;
        app.insert_text("al");
        assert_eq!(
            row_texts(&app),
            vec!["alpine", "alpha"],
            "bias puts row order ahead of source order"
        );
        assert!(app.toggle_mark_row(0));
        assert!(app.toggle_mark_row(1));
        match app.marked_selection() {
            Some(Outcome::Accept(Selection::Dmenu(items))) => {
                let texts: Vec<&str> = items.iter().map(|item| item.text.as_str()).collect();
                assert_eq!(texts, vec!["alpine", "alpha"]);
                assert_eq!(items[0].index, Some(1));
                assert_eq!(items[1].index, Some(0));
                assert_eq!(items[0].info.as_deref(), Some("info-1"));
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
    }

    #[test]
    fn accept_without_marks_falls_back_to_selected_row() {
        let mut app = dmenu_app(&["one", "two"]);
        app.multi_select = true;
        assert_eq!(
            app.handle_action(KeyAction::Accept),
            Outcome::Accept(Selection::Dmenu(vec![DmenuItem {
                text: "one".to_string(),
                index: Some(0),
                info: Some("info-0".to_string()),
            }]))
        );
    }

    #[test]
    fn marked_selection_single_and_batch_wallpaper() {
        // Single mark keeps the plain Wallpaper selection.
        let mut app = images_app(vec![wallpaper_entry("a.png"), wallpaper_entry("b.png")]);
        app.multi_select = true;
        app.set_marked(1, true);
        assert_eq!(
            app.handle_action(KeyAction::Accept),
            Outcome::Accept(Selection::Wallpaper {
                path: PathBuf::from("/tmp/b.png"),
                output: None,
            })
        );
        // Two marks become a Batch in row order (sort is Name).
        let mut app = images_app(vec![wallpaper_entry("b.png"), wallpaper_entry("a.png")]);
        app.multi_select = true;
        app.set_marked(0, true);
        app.set_marked(1, true);
        match app.handle_action(KeyAction::Accept) {
            Outcome::Accept(Selection::Batch(items)) => {
                assert_eq!(
                    items,
                    vec![
                        Selection::Wallpaper {
                            path: PathBuf::from("/tmp/a.png"),
                            output: None,
                        },
                        Selection::Wallpaper {
                            path: PathBuf::from("/tmp/b.png"),
                            output: None,
                        },
                    ]
                );
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
    }

    #[test]
    fn marked_selection_batches_launches_in_row_order() {
        let mut app = App::new(
            ModeId::Drun,
            vec![
                launch_entry("alpha", 0, Some("alpha")),
                launch_entry("beta", 10, Some("beta")),
                launch_entry("gamma", 5, None),
            ],
            Settings::default(),
        );
        app.multi_select = true;
        // Row order (bias desc): beta, gamma, alpha.
        assert_eq!(row_texts(&app), vec!["beta", "gamma", "alpha"]);
        app.set_marked(0, true); // alpha (entry 0)
        app.set_marked(1, true); // beta (entry 1)
        match app.handle_action(KeyAction::Accept) {
            Outcome::Accept(Selection::Batch(items)) => {
                assert_eq!(items.len(), 2);
                match (&items[0], &items[1]) {
                    (
                        Selection::Launch {
                            spec: first,
                            frecency_key: first_key,
                        },
                        Selection::Launch {
                            spec: second,
                            frecency_key: second_key,
                        },
                    ) => {
                        assert_eq!(first.program, "/usr/bin/beta");
                        assert_eq!(first_key.as_deref(), Some("beta"));
                        assert_eq!(second.program, "/usr/bin/alpha");
                        assert_eq!(second_key.as_deref(), Some("alpha"));
                    }
                    other => panic!("unexpected batch: {other:?}"),
                }
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
        // A single mark is a plain Launch, keeping the existing payload.
        let mut app = App::new(
            ModeId::Drun,
            vec![launch_entry("alpha", 0, Some("alpha"))],
            Settings::default(),
        );
        app.multi_select = true;
        app.set_marked(0, true);
        match app.handle_action(KeyAction::Accept) {
            Outcome::Accept(Selection::Launch { spec, frecency_key }) => {
                assert_eq!(spec.program, "/usr/bin/alpha");
                assert_eq!(frecency_key.as_deref(), Some("alpha"));
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
    }

    #[test]
    fn marked_selection_skips_directories_unless_sole_marked_item() {
        let mut app = App::new(
            ModeId::Filebrowser,
            vec![dir_entry("albums"), launch_entry("photo.png", 0, None)],
            Settings::default(),
        );
        app.multi_select = true;
        // Mixed directory + file: the directory is skipped.
        app.set_marked(0, true);
        app.set_marked(1, true);
        match app.marked_selection() {
            Some(Outcome::Accept(Selection::Launch { spec, .. })) => {
                assert_eq!(spec.program, "/usr/bin/photo.png");
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
        // A sole marked directory navigates into it.
        app.clear_marks();
        app.set_marked(0, true);
        assert_eq!(
            app.marked_selection(),
            Some(Outcome::Navigate(PathBuf::from("albums")))
        );
        // Two marked directories do not batch: no Navigate batch exists.
        let mut dirs = App::new(
            ModeId::Filebrowser,
            vec![dir_entry("one"), dir_entry("two")],
            Settings::default(),
        );
        dirs.multi_select = true;
        dirs.set_marked(0, true);
        dirs.set_marked(1, true);
        assert_eq!(dirs.marked_selection(), None);
    }

    #[test]
    fn marked_selection_drops_mixed_kinds_after_first_row_kind() {
        // Row order: Launch (bias 10) then Wallpaper (bias 0).
        let mut launch = launch_entry("tool", 10, None);
        launch.origin = ModeId::Images;
        let mut wallpaper = wallpaper_entry("pic.png");
        wallpaper.bias = 0;
        let mut app = App::new(ModeId::Combi, vec![wallpaper, launch], Settings::default());
        app.multi_select = true;
        assert_eq!(row_texts(&app), vec!["tool", "pic.png"]);
        app.set_marked(0, true);
        app.set_marked(1, true);
        match app.marked_selection() {
            Some(Outcome::Accept(Selection::Launch { spec, .. })) => {
                assert_eq!(spec.program, "/usr/bin/tool");
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
        // Marked rows that map to no selection are ignored; when nothing is
        // mapped, Accept falls through to the selected row.
        let mut entries = dmenu_entries(&["nothing-a", "nothing-b"]);
        entries[0].action = Action::None;
        entries[1].action = Action::None;
        let mut app = App::new(ModeId::Filebrowser, entries, Settings::default());
        app.multi_select = true;
        app.set_marked(1, true);
        assert_eq!(app.marked_selection(), None);
        assert_eq!(app.handle_action(KeyAction::Accept), Outcome::Continue);
    }

    #[test]
    fn toggle_mark_action_requires_multi_select_and_moves_down() {
        // Without --multi-select the toggle is a no-op.
        let mut app = dmenu_app(&["one", "two"]);
        assert_eq!(app.handle_action(KeyAction::ToggleMark), Outcome::Continue);
        assert!(app.marked.is_empty());
        assert_eq!(app.selected, Some(0));
        // With --multi-select it marks the current row and moves down.
        let mut app = dmenu_app(&["one", "two"]);
        app.multi_select = true;
        assert_eq!(app.handle_action(KeyAction::ToggleMark), Outcome::Continue);
        assert!(app.is_marked(0));
        assert_eq!(app.selected, Some(1));
        // Toggling the already marked first row again unmarks it.
        app.handle_action(KeyAction::Up);
        app.handle_action(KeyAction::ToggleMark);
        assert!(!app.is_marked(0));
        assert_eq!(app.selected, Some(1));
    }

    #[test]
    fn window_close_and_minimize_actions_are_noops_in_app() {
        let mut app = dmenu_app(&["one", "two"]);
        app.multi_select = true;
        app.set_marked(0, true);
        assert_eq!(app.handle_action(KeyAction::WindowClose), Outcome::Continue);
        assert_eq!(
            app.handle_action(KeyAction::WindowMinimize),
            Outcome::Continue
        );
        assert!(app.is_marked(0), "window actions leave marks alone");
        assert_eq!(app.selected, Some(0));
        // In inspect view the window actions are ignored as well.
        let mut images = images_app(vec![media_entry("a.png", 1, None, false)]);
        images.handle_action(KeyAction::Inspect);
        assert!(images.inspect_active());
        assert_eq!(
            images.handle_action(KeyAction::WindowClose),
            Outcome::Continue
        );
        assert_eq!(
            images.handle_action(KeyAction::WindowMinimize),
            Outcome::Continue
        );
        assert!(images.inspect_active());
    }

    #[test]
    fn clear_marks_and_replace_mode_reset_marks_and_anchor() {
        let mut app = dmenu_app(&["one", "two", "three"]);
        app.multi_select = true;
        app.toggle_mark_row(0);
        app.mark_range_to(2);
        assert_eq!(app.marked_entries_in_row_order(), vec![0, 1, 2]);
        assert!(app.mark_anchor.is_some());
        app.clear_marks();
        assert!(app.marked.is_empty());
        assert_eq!(app.mark_anchor, None);
        assert_eq!(app.marked_entries_in_row_order(), Vec::<usize>::new());
        // replace_mode (mode switch) clears marks before recomputing.
        app.toggle_mark_row(0);
        app.mark_range_to(1);
        app.replace_mode(
            ModeId::Dmenu,
            dmenu_entries(&["x", "y"]),
            "Pick".to_string(),
        );
        assert!(app.marked.is_empty());
        assert_eq!(app.mark_anchor, None);
        assert_eq!(row_texts(&app), vec!["x", "y"]);
    }

    #[test]
    fn window_mode_marks_batch_activate_in_row_order() {
        let make = |key: &str, text: &str, bias: i32| Entry {
            text: text.to_string(),
            extra: Some("app".to_string()),
            info: Some("app".to_string()),
            icon: None,
            selectable: true,
            source_index: 0,
            action: Action::Window(key.to_string()),
            bias,
            frecency_key: None,
            origin: ModeId::Window,
            media: None,
        };
        let mut app = App::new(
            ModeId::Window,
            vec![make("wlr:1", "one", 0), make("wlr:2", "two", 20_001)],
            Settings::default(),
        );
        app.multi_select = true;
        assert_eq!(row_texts(&app), vec!["two", "one"]);
        app.set_marked(0, true);
        app.set_marked(1, true);
        match app.handle_action(KeyAction::Accept) {
            Outcome::Accept(Selection::Batch(items)) => {
                assert_eq!(
                    items,
                    vec![
                        Selection::Window("wlr:2".to_string()),
                        Selection::Window("wlr:1".to_string()),
                    ]
                );
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
    }
}
