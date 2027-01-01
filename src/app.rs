//! Mode-agnostic list state, filtering, navigation and acceptance logic.

use crate::config::{CommandTemplate, MouseConfig};
use crate::entry::{Action, CommandSpec, Entry, ModeId, SortMode};
use crate::keybind::{Action as KeyAction, KeyMap};
use crate::matcher::{CaseMode, MatchMode, QueryMatcher};
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;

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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Continue,
    Accept(Selection),
    Navigate(PathBuf),
    Cancel,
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
    /// Configured favorites for quick-jump actions.
    pub favorites: Vec<PathBuf>,
    /// Whether Tab/Shift+Tab mode switching is enabled for this window.
    pub cycle_modes: bool,
    /// Optional mode-switcher strip labels and active index.
    pub mode_tabs: Vec<String>,
    pub mode_tab_index: usize,
    /// Custom action slot commands (images/filebrowser).
    pub custom_actions: BTreeMap<u8, CommandTemplate>,
    /// Draw `[origin]` badges before entries in combi mode.
    pub show_mode_badges: bool,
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
        let mut app = App {
            mode,
            entries,
            rows: Vec::new(),
            selected: None,
            scroll: 0,
            viewport_rows: settings.viewport_rows.max(1),
            grid_columns: 0,
            input: String::new(),
            prompt: settings.prompt,
            matcher_mode: settings.matcher_mode,
            case_mode: settings.case_mode,
            normalize_match: settings.normalize_match,
            keymap: settings.keymap,
            multi_select: settings.multi_select,
            marked: HashSet::new(),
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
            cycle_modes: false,
            mode_tabs: Vec::new(),
            mode_tab_index: 0,
            custom_actions: BTreeMap::new(),
            show_mode_badges: false,
            script_command: None,
            filtered_query: String::new(),
            lowercase_keys: Vec::new(),
            hovered: None,
            mouse: settings.mouse,
        };
        app.lowercase_keys = app.entries.iter().map(|e| e.text.to_lowercase()).collect();
        app.recompute();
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
        let matcher = QueryMatcher::new_normalized(
            self.matcher_mode,
            &self.input,
            self.case_mode,
            self.normalize_match,
        );
        let query_empty = self.input.is_empty();
        let hide_hidden = self.mode == ModeId::Filebrowser && !self.show_hidden;
        let mut rows: Vec<Row> = Vec::new();
        if query_empty {
            rows.extend(
                (0..self.entries.len())
                    .filter(|&entry| !(hide_hidden && entry_is_hidden(&self.entries[entry])))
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
    }

    /// Replace the whole mode/entry set (used by mode switching).
    pub fn replace_mode(&mut self, mode: ModeId, entries: Vec<Entry>, prompt: String) {
        self.mode = mode;
        self.prompt = prompt;
        self.entries = entries;
        self.lowercase_keys = self.entries.iter().map(|e| e.text.to_lowercase()).collect();
        self.marked.clear();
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
            self.recompute();
        }
        changed
    }

    pub fn backspace(&mut self) -> bool {
        if self.input.pop().is_some() {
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
            self.recompute();
            true
        }
    }

    /// Select the row at absolute index `row`, ignoring unselectable rows and
    /// out-of-range indices. Returns true when the selection changed.
    pub fn select_row_at(&mut self, row: usize) -> bool {
        let selectable = self
            .rows
            .get(row)
            .is_some_and(|r| self.entries[r.entry].selectable);
        if !selectable || self.selected == Some(row) {
            return false;
        }
        self.selected = Some(row);
        self.ensure_visible();
        true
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
        self.scroll_to(target)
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
        }
    }

    pub fn exit_inspect(&mut self) {
        self.inspect = false;
    }

    pub fn toggle_hud(&mut self) {
        self.hud_visible = !self.hud_visible;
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

    pub fn set_favorites(&mut self, favorites: Vec<PathBuf>) {
        self.favorites = favorites;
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

    /// Move one cell right in a grid; in list/inspect views this behaves like
    /// the next item.
    pub fn move_right(&mut self) {
        if self.grid_columns <= 1 {
            self.move_down();
            return;
        }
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
        if let Some(entry_idx) = self.selected_row().map(|row| row.entry) {
            if self.entries[entry_idx].selectable && !self.marked.insert(entry_idx) {
                self.marked.remove(&entry_idx);
            }
        }
        self.move_down();
    }

    fn accept_dmenu(&self) -> Outcome {
        if self.multi_select && !self.marked.is_empty() {
            let mut marked: Vec<usize> = self.marked.iter().copied().collect();
            marked.sort_by_key(|&idx| (self.entries[idx].source_index, idx));
            let items = marked
                .into_iter()
                .filter(|&idx| self.entries[idx].selectable)
                .map(|idx| {
                    let entry = &self.entries[idx];
                    DmenuItem {
                        text: entry.text.clone(),
                        index: Some(entry.source_index),
                        info: entry.info.clone(),
                    }
                })
                .collect::<Vec<_>>();
            if !items.is_empty() {
                return Outcome::Accept(Selection::Dmenu(items));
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
        if self.inspect {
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
                KeyAction::ContextMenu => Outcome::Continue,
                KeyAction::Cancel | KeyAction::Inspect => {
                    self.inspect = false;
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
            KeyAction::Favorite(n) => self.favorite_outcome(n),
            KeyAction::AcceptTerminal => self.accept_terminal_action(),
            KeyAction::InspectUp | KeyAction::InspectDown | KeyAction::InspectHud => {
                Outcome::Continue
            }
            KeyAction::ModeNext | KeyAction::ModePrev | KeyAction::Custom(_) => Outcome::Continue,
            // Right-click / Menu key: P2-C opens the inspect context menu here.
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
}
