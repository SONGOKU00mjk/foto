//! Pure pointer state machine: turns hit-tested pointer events into
//! renderer-agnostic actions and cursor shapes.
//!
//! All geometry comes from `hit::FrameLayout`; this module owns no drawing and
//! no Wayland state, so every rule (click vs. double-click, scrollbar drag,
//! wheel scrolling, hover) is unit-testable with synthetic layouts.

use crate::config::MouseConfig;
use crate::hit::{hit_test, FrameLayout, Hit};
use crate::keybind::Mods;
use std::time::{Duration, Instant};

/// One wheel notch is ~10 logical pixels on most Wayland compositors; partial
/// values are accumulated until a whole notch is reached.
const NOTCH: f32 = 10.0;
/// Tolerance used when computing scrollbar thumb travel.
const EPSILON: f32 = 0.001;

/// Mouse configuration subset consumed by pointer logic.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PointerConfig {
    pub hover_select: bool,
    pub double_click_ms: u64,
    pub wheel_rows: usize,
    pub wheel_grid_rows: usize,
}

impl Default for PointerConfig {
    fn default() -> Self {
        PointerConfig {
            hover_select: false,
            double_click_ms: 400,
            wheel_rows: 3,
            wheel_grid_rows: 1,
        }
    }
}

impl From<MouseConfig> for PointerConfig {
    fn from(mouse: MouseConfig) -> Self {
        PointerConfig {
            hover_select: mouse.hover_select,
            double_click_ms: mouse.double_click_ms,
            wheel_rows: mouse.wheel_rows,
            wheel_grid_rows: mouse.wheel_grid_rows,
        }
    }
}

/// Buttons we consume (Linux input codes).
pub const BTN_LEFT: u32 = 272;
pub const BTN_RIGHT: u32 = 273;

/// Active pointer drag.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Drag {
    None,
    /// Scrollbar drag. `thumb_offset` is `pointer_y - thumb.y` at press time
    /// (buffer px), so the thumb does not jump under the cursor.
    Scrollbar {
        thumb_offset: f32,
    },
    /// Inspect canvas pan drag (left button held on a zoomed image).
    InspectPan,
}

/// Cursor shapes, mapped to `wp_cursor_shape_device_v1::Shape` in wayland.rs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CursorShape {
    #[default]
    Default,
    Text,
    Pointer,
    Grab,
    Grabbing,
}

/// One effect requested by the pointer state machine.
#[derive(Debug, Clone, PartialEq)]
pub enum PointerAction {
    /// Select row under pointer (first click or hover_select motion).
    Select(usize),
    /// Second click on the same row within `double_click_ms`: accept through
    /// the existing accept path (same semantics as `KeyAction::Accept`).
    Accept(usize),
    /// Right button: dispatch `KeyAction::ContextMenu` through the existing
    /// action path (no-op outside the inspect menu in P2-B).
    ContextMenu,
    /// Tab click: switch mode to this tab index.
    SwitchMode(usize),
    /// Wheel: scroll viewport by `delta` rows (signed: + = toward end).
    ScrollRows(i32),
    /// Row under the pointer changed; update `App.hovered` and redraw.
    Hover(Option<usize>),
    /// Scrollbar drag moved: target absolute scroll offset.
    ScrollTo(usize),
    /// Left press on the inspect canvas (P2-C hook: pan/zoom).
    InspectCanvasPress { pos_buf: (f32, f32) },
    /// Wheel while inspect is active (P2-C hook). `notches` is positive when
    /// the wheel scrolls down (away from the user) and negative when it
    /// scrolls up, so wheel-up (negative) can mean zoom-in.
    InspectWheel { notches: f32, pos_buf: (f32, f32) },
    /// Left press on the preview pane or its metadata strip while inspect is
    /// inactive: enter inspect (when the mode supports it).
    EnterInspect,
    /// Left press on a menu item while the inspect context menu is open.
    MenuActivate(usize),
    /// Left press outside the menu items while the menu is open: dismiss it.
    MenuDismiss,
    /// Pointer moved onto menu item `index` (hover highlight).
    MenuHover(usize),
    /// Pointer moved while panning the inspect canvas (buffer px).
    InspectPanMove { pos_buf: (f32, f32) },
    /// Left button released, ending an inspect pan drag.
    InspectPanEnd,
    /// Ctrl+left press on a row: toggle its multi-select mark without moving
    /// the selection (effective only when `--multi-select` is on).
    ToggleMark(usize),
    /// Shift+left press on a row: mark the range from the anchor row to this
    /// row (effective only when `--multi-select` is on).
    MarkRange(usize),
}

/// Effects of one pointer event.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PointerOutput {
    pub actions: Vec<PointerAction>,
    /// A redraw is needed regardless of whether action results changed state
    /// (currently driven by hover changes).
    pub redraw: bool,
    /// Set only when the cursor shape actually changed.
    pub cursor: Option<CursorShape>,
}

/// Pure pointer state machine driven by Wayland pointer events.
#[derive(Debug, Clone)]
pub struct PointerState {
    config: PointerConfig,
    /// Logical surface coordinates as received from `wl_pointer`.
    pub logical: (f64, f64),
    /// Buffer pixel coordinates = logical * scale, cached at event time.
    pub buffer: (f32, f32),
    /// Surface scale used to convert logical to buffer pixels.
    pub scale: f32,
    /// Left button currently pressed.
    pub left_down: bool,
    /// Active drag, if any.
    pub drag: Drag,
    /// `(row, press instant)` of the last single click for double-click
    /// detection.
    pub last_click: Option<(usize, Instant)>,
    /// Row currently reported as hovered.
    hover: Option<usize>,
    /// Wheel accumulation (units of `wl_pointer.axis` value).
    axis_accum: f32,
    /// Last cursor shape emitted.
    pub cursor: CursorShape,
    /// Whether `cursor` reflects a shape already sent to the compositor.
    /// Cleared on leave/enter so re-entry re-applies the shape even when it
    /// matches our previous value (another surface may have changed it).
    cursor_known: bool,
}

impl PointerState {
    pub fn new(config: PointerConfig) -> Self {
        // Clamp defensively even though config resolution already clamps.
        let config = PointerConfig {
            hover_select: config.hover_select,
            double_click_ms: config.double_click_ms.clamp(100, 2000),
            wheel_rows: config.wheel_rows.clamp(1, 50),
            wheel_grid_rows: config.wheel_grid_rows.clamp(1, 50),
        };
        PointerState {
            config,
            logical: (0.0, 0.0),
            buffer: (0.0, 0.0),
            scale: 1.0,
            left_down: false,
            drag: Drag::None,
            last_click: None,
            hover: None,
            axis_accum: 0.0,
            cursor: CursorShape::Default,
            cursor_known: false,
        }
    }

    pub fn config(&self) -> PointerConfig {
        self.config
    }

    /// Row index currently hovered, if any.
    pub fn hovered(&self) -> Option<usize> {
        self.hover
    }

    /// Synchronise the tracked hover with the application's current value
    /// (for example after the row list was rebuilt and `App.hovered` was
    /// cleared) without emitting an action.
    pub fn sync_hover(&mut self, row: Option<usize>) {
        self.hover = row;
    }

    /// Update the logical position and scale without emitting actions. Returns
    /// the converted buffer-pixel position.
    pub fn set_position(&mut self, x: f64, y: f64, scale: f32) -> (f32, f32) {
        if scale.is_finite() && scale > 0.0 {
            self.scale = scale;
        }
        self.logical = (x, y);
        self.buffer = (x as f32 * self.scale, y as f32 * self.scale);
        self.buffer
    }

    /// Clear transient interaction state (pointer entered the surface /
    /// focus was regained) and set the initial position.
    pub fn reset_for_enter(&mut self, x: f64, y: f64, scale: f32) {
        self.drag = Drag::None;
        self.left_down = false;
        self.last_click = None;
        self.axis_accum = 0.0;
        self.set_position(x, y, scale);
    }

    fn hit(&self, layout: &FrameLayout) -> Hit {
        hit_test(layout, self.buffer.0, self.buffer.1)
    }

    fn update_hover(&mut self, hover: Option<usize>, out: &mut PointerOutput) {
        if self.hover != hover {
            self.hover = hover;
            out.actions.push(PointerAction::Hover(hover));
            out.redraw = true;
        }
    }

    fn update_cursor(&mut self, shape: CursorShape, out: &mut PointerOutput) {
        if !self.cursor_known || self.cursor != shape {
            self.cursor = shape;
            self.cursor_known = true;
            out.cursor = Some(shape);
        }
    }

    fn dragging(&self) -> bool {
        matches!(self.drag, Drag::Scrollbar { .. } | Drag::InspectPan)
    }

    /// Hover reported for a hit region: rows only outside an open menu.
    fn hover_for(&self, hit: Hit, layout: &FrameLayout) -> Option<usize> {
        if layout.menu.is_some() {
            None
        } else {
            match hit {
                Hit::Row(row) => Some(row),
                _ => None,
            }
        }
    }

    /// Pointer motion at the current (already converted) position.
    ///
    /// While dragging the scrollbar the motion only moves the scroll thumb;
    /// hover and selection are left alone. Otherwise hover is refreshed and,
    /// when `hover_select` is enabled outside inspect, the row under the
    /// pointer is selected.
    pub fn on_motion(&mut self, layout: &FrameLayout, _now: Instant) -> PointerOutput {
        let mut out = PointerOutput::default();
        if let Drag::Scrollbar { thumb_offset } = self.drag {
            let scroll = scroll_target(layout, self.buffer.1, thumb_offset);
            out.actions.push(PointerAction::ScrollTo(scroll));
            self.update_cursor(CursorShape::Grabbing, &mut out);
            return out;
        }
        if self.drag == Drag::InspectPan {
            out.actions.push(PointerAction::InspectPanMove {
                pos_buf: self.buffer,
            });
            self.update_cursor(CursorShape::Grabbing, &mut out);
            return out;
        }
        let hit = self.hit(layout);
        if layout.menu.is_some() {
            if let Hit::Menu(index) = hit {
                out.actions.push(PointerAction::MenuHover(index));
            }
            let shape = cursor_for(&hit, false);
            self.update_cursor(shape, &mut out);
            return out;
        }
        let hover = self.hover_for(hit, layout);
        self.update_hover(hover, &mut out);
        if self.config.hover_select && layout.inspect_canvas.is_none() {
            if let Hit::Row(row) = hit {
                out.actions.push(PointerAction::Select(row));
            }
        }
        self.update_cursor(cursor_for(&hit, false), &mut out);
        out
    }

    /// Pointer entered the surface at the position set by
    /// [`PointerState::reset_for_enter`]. Resets drag/click/axis state and
    /// refreshes hover and cursor; it does not move the selection.
    pub fn on_enter(&mut self, layout: &FrameLayout, _now: Instant) -> PointerOutput {
        let mut out = PointerOutput::default();
        self.drag = Drag::None;
        self.left_down = false;
        self.last_click = None;
        self.axis_accum = 0.0;
        // Re-apply the cursor shape on re-entry in case another surface
        // changed it while the pointer was away.
        self.cursor_known = false;
        let hit = self.hit(layout);
        let hover = self.hover_for(hit, layout);
        self.update_hover(hover, &mut out);
        self.update_cursor(cursor_for(&hit, false), &mut out);
        out
    }

    /// Pointer left the surface: clear hover and any in-flight drag.
    pub fn on_leave(&mut self) -> PointerOutput {
        let mut out = PointerOutput::default();
        self.drag = Drag::None;
        self.left_down = false;
        self.last_click = None;
        self.axis_accum = 0.0;
        self.cursor_known = false;
        self.update_hover(None, &mut out);
        out
    }

    /// Left button press: select the row under the pointer, accept on a
    /// second press on the same row inside the double-click window, start a
    /// scrollbar drag, or switch tabs. Ctrl+click requests a mark toggle and
    /// Shift+click a range mark; modifier clicks never select or accept.
    pub fn on_left_press(
        &mut self,
        layout: &FrameLayout,
        now: Instant,
        mods: Mods,
    ) -> PointerOutput {
        let mut out = PointerOutput::default();
        self.left_down = true;
        self.drag = Drag::None;
        let hit = self.hit(layout);
        if layout.menu.is_some() {
            match hit {
                Hit::Menu(index) => out.actions.push(PointerAction::MenuActivate(index)),
                _ => out.actions.push(PointerAction::MenuDismiss),
            }
            self.update_cursor(cursor_for(&hit, false), &mut out);
            return out;
        }
        match hit {
            Hit::Row(row) => {
                if mods.ctrl {
                    // Ctrl+click marks/unmarks without selecting; a modifier
                    // click never participates in double-click acceptance.
                    self.last_click = None;
                    out.actions.push(PointerAction::ToggleMark(row));
                    self.update_hover(Some(row), &mut out);
                } else if mods.shift {
                    self.last_click = None;
                    out.actions.push(PointerAction::MarkRange(row));
                    self.update_hover(Some(row), &mut out);
                } else {
                    let within_window = self.last_click.is_some_and(|(last_row, last_at)| {
                        last_row == row
                            && now.saturating_duration_since(last_at)
                                <= Duration::from_millis(self.config.double_click_ms)
                    });
                    if within_window {
                        // The first press selected this row; a third press starts
                        // a new click sequence.
                        self.last_click = None;
                        out.actions.push(PointerAction::Accept(row));
                    } else {
                        self.last_click = Some((row, now));
                        out.actions.push(PointerAction::Select(row));
                        self.update_hover(Some(row), &mut out);
                    }
                }
            }
            Hit::Scrollbar {
                thumb, draggable, ..
            } if draggable => {
                if let Some(scrollbar) = &layout.scrollbar {
                    if thumb {
                        self.drag = Drag::Scrollbar {
                            thumb_offset: self.buffer.1 - scrollbar.thumb.y,
                        };
                    } else {
                        // Pressing the track centres the thumb on the pointer
                        // and starts dragging from there.
                        let offset = scrollbar.thumb.h / 2.0;
                        self.drag = Drag::Scrollbar {
                            thumb_offset: offset,
                        };
                        let target = scroll_target(layout, self.buffer.1, offset);
                        out.actions.push(PointerAction::ScrollTo(target));
                    }
                }
            }
            Hit::Tab(index) => {
                out.actions.push(PointerAction::SwitchMode(index));
            }
            Hit::InspectCanvas => {
                out.actions.push(PointerAction::InspectCanvasPress {
                    pos_buf: self.buffer,
                });
                if layout.menu.is_none() {
                    self.drag = Drag::InspectPan;
                }
            }
            Hit::Preview | Hit::PreviewMeta if layout.inspect_canvas.is_none() => {
                out.actions.push(PointerAction::EnterInspect);
            }
            // Input/header/inspect HUD/menu/outside and non-draggable
            // scrollbars change nothing on press in P2-B.
            _ => {}
        }
        let shape = cursor_for(&hit, self.dragging());
        self.update_cursor(shape, &mut out);
        out
    }

    /// Left button release: ends a scrollbar drag and clears the pressed flag.
    pub fn on_left_release(&mut self, layout: &FrameLayout) -> PointerOutput {
        let mut out = PointerOutput::default();
        self.left_down = false;
        let was_dragging = self.dragging();
        let was_pan = self.drag == Drag::InspectPan;
        self.drag = Drag::None;
        if was_pan {
            out.actions.push(PointerAction::InspectPanEnd);
        }
        if was_dragging {
            let hit = self.hit(layout);
            self.update_cursor(cursor_for(&hit, false), &mut out);
        }
        out
    }

    /// Right button press: request the context menu. P2-B dispatches
    /// `KeyAction::ContextMenu`, which is a no-op outside inspect; the anchor
    /// coordinates are available as `self.buffer` for P2-C.
    pub fn on_right_press(&mut self, _layout: &FrameLayout) -> PointerOutput {
        let mut out = PointerOutput::default();
        let hit = self.hit(_layout);
        if _layout.menu.is_some() {
            // Right-click on the open menu or its canvas closes it; the HUD
            // ignores right-clicks (Q4).
            if !matches!(hit, Hit::InspectHud) {
                out.actions.push(PointerAction::MenuDismiss);
            }
        } else if _layout.inspect_canvas.is_some() && hit != Hit::InspectCanvas {
            // Right-click on the inspect HUD is a no-op (Q4).
        } else {
            out.actions.push(PointerAction::ContextMenu);
        }
        out
    }

    /// Vertical wheel axis. Values are accumulated into whole notches;
    /// positive `value` (wheel down) scrolls toward the end of the list.
    pub fn on_axis(&mut self, layout: &FrameLayout, value: f64) -> PointerOutput {
        let mut out = PointerOutput::default();
        if !value.is_finite() {
            return out;
        }
        if layout.menu.is_some() {
            return out;
        }
        self.axis_accum += value as f32;
        let whole = (self.axis_accum / NOTCH).trunc();
        if whole == 0.0 {
            return out;
        }
        self.axis_accum -= whole * NOTCH;
        if layout.inspect_canvas.is_some() {
            out.actions.push(PointerAction::InspectWheel {
                notches: whole,
                pos_buf: self.buffer,
            });
        } else {
            let per_notch = if layout.cells.is_some() {
                self.config.wheel_grid_rows
            } else {
                self.config.wheel_rows
            } as i32;
            let rows = (whole as i32).saturating_mul(per_notch);
            if rows != 0 {
                out.actions.push(PointerAction::ScrollRows(rows));
            }
        }
        out
    }

    /// Axis gesture ended: drop any partial notch accumulation.
    pub fn on_axis_stop(&mut self) -> PointerOutput {
        self.axis_accum = 0.0;
        PointerOutput::default()
    }

    /// Recompute hover and cursor for a new layout without pointer motion
    /// (e.g. after a resize or mode/row change). Never selects or accepts.
    pub fn refresh(&mut self, layout: &FrameLayout) -> PointerOutput {
        let mut out = PointerOutput::default();
        if self.dragging() {
            self.update_cursor(CursorShape::Grabbing, &mut out);
            return out;
        }
        let hit = self.hit(layout);
        let hover = self.hover_for(hit, layout);
        self.update_hover(hover, &mut out);
        self.update_cursor(cursor_for(&hit, false), &mut out);
        out
    }
}

/// Guard for the second click of a double click.
///
/// A row may only be accepted when it is selectable and is still the selected
/// row. The pointer state machine sees only the `FrameLayout`, which carries
/// geometry but not selectability, so a double click on a non-selectable row
/// still produces `Accept(row)`; the runtime checks this guard before
/// dispatching Accept so it never accepts an unrelated previously selected
/// row.
pub fn double_click_accepts(selected: Option<usize>, row: usize, selectable: bool) -> bool {
    selectable && selected == Some(row)
}

/// Maximum scroll offset for a frame layout, matching `App::max_scroll` so
/// dragging the thumb can reach both ends of the list.
pub fn max_scroll(layout: &FrameLayout) -> usize {
    if let Some(cells) = &layout.cells {
        let columns = cells.columns.max(1);
        let capacity = layout.viewport_rows.max(1);
        let visible_rows = (capacity / columns).max(1);
        let total_rows = layout.row_count.div_ceil(columns);
        total_rows.saturating_sub(visible_rows) * columns
    } else {
        layout.row_count.saturating_sub(layout.viewport_rows.max(1))
    }
}

/// Target scroll offset for a pointer at `pointer_y` (buffer px) dragging a
/// thumb whose top is `pointer_y - thumb_offset` at press time.
fn scroll_target(layout: &FrameLayout, pointer_y: f32, thumb_offset: f32) -> usize {
    let Some(scrollbar) = &layout.scrollbar else {
        return 0;
    };
    let travel = scrollbar.track.h - scrollbar.thumb.h;
    if travel <= EPSILON {
        return 0;
    }
    let progress = ((pointer_y - thumb_offset - scrollbar.track.y) / travel).clamp(0.0, 1.0);
    (progress * max_scroll(layout) as f32).round() as usize
}

/// Cursor shape for a hit region. While a scrollbar drag is active the cursor
/// stays `Grabbing` even if the pointer leaves the scrollbar strip (callers
/// pass `dragging` for motion; press passes the post-press state).
fn cursor_for(hit: &Hit, dragging: bool) -> CursorShape {
    match hit {
        Hit::Input => CursorShape::Text,
        Hit::Scrollbar { .. } => {
            if dragging {
                CursorShape::Grabbing
            } else {
                CursorShape::Pointer
            }
        }
        Hit::Tab(_) | Hit::Row(_) | Hit::Preview | Hit::PreviewMeta | Hit::InspectHud => {
            CursorShape::Pointer
        }
        Hit::InspectCanvas => CursorShape::Grab,
        Hit::Menu(_) | Hit::Header | Hit::Outside => CursorShape::Default,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Preset;
    use crate::hit::{BuildParams, GridSpec};

    fn list_params() -> BuildParams<'static> {
        BuildParams {
            buffer_w: 800.0,
            buffer_h: 300.0,
            scale: 1.0,
            padding: 10.0,
            header_height: 30.0,
            row_height: 30.0,
            font_px: 10.0,
            line_height: 12.0,
            preset: Preset::List,
            grid: GridSpec::default(),
            inspect: false,
            hud_visible: true,
            viewport_rows: 6,
            row_count: 20,
            scroll: 0,
            prompt_width: None,
            tab_widths: &[],
            menu: None,
            rtl: false,
            mesg_width: None,
            counter_width: None,
            chip_width: None,
        }
    }

    fn list_layout() -> FrameLayout {
        FrameLayout::build(list_params())
    }

    fn split_params(preset: Preset) -> BuildParams<'static> {
        BuildParams {
            buffer_w: 800.0,
            buffer_h: 400.0,
            preset,
            ..list_params()
        }
    }

    fn grid_params() -> BuildParams<'static> {
        BuildParams {
            buffer_w: 800.0,
            buffer_h: 800.0,
            preset: Preset::Grid,
            grid: GridSpec {
                columns: 3,
                aspect: 1.0,
                show_captions: false,
            },
            row_count: 20,
            viewport_rows: 6,
            ..list_params()
        }
    }

    fn inspect_layout() -> FrameLayout {
        let mut params = list_params();
        params.buffer_h = 600.0;
        params.inspect = true;
        FrameLayout::build(params)
    }

    fn state() -> PointerState {
        PointerState::new(PointerConfig::default())
    }

    fn state_at(x: f64, y: f64) -> PointerState {
        let mut state = state();
        state.set_position(x, y, 1.0);
        state
    }

    fn press(state: &mut PointerState, layout: &FrameLayout, now: Instant) -> PointerOutput {
        state.on_left_press(layout, now, Mods::default())
    }

    fn press_with_mods(
        state: &mut PointerState,
        layout: &FrameLayout,
        now: Instant,
        mods: Mods,
    ) -> PointerOutput {
        state.on_left_press(layout, now, mods)
    }

    fn has_action(out: &PointerOutput, wanted: &PointerAction) -> bool {
        out.actions.iter().any(|action| action == wanted)
    }

    #[test]
    fn left_click_selects_row_under_pointer() {
        let layout = list_layout();
        let mut state = state_at(100.0, 85.0);
        let out = press(&mut state, &layout, Instant::now());
        assert_eq!(
            out.actions,
            vec![PointerAction::Select(1), PointerAction::Hover(Some(1))]
        );
        assert!(out.redraw);
        assert!(state.left_down);
        assert!(state.last_click.is_some());
        assert_eq!(out.cursor, Some(CursorShape::Pointer));
    }

    #[test]
    fn second_click_same_row_within_window_accepts() {
        let layout = list_layout();
        let mut state = state_at(100.0, 55.0);
        let now = Instant::now();
        let first = press(&mut state, &layout, now);
        assert!(has_action(&first, &PointerAction::Select(0)));
        state.on_left_release(&layout);
        let second = press(&mut state, &layout, now + Duration::from_millis(300));
        assert_eq!(second.actions, vec![PointerAction::Accept(0)]);
        // A third click starts a new sequence.
        let third = press(&mut state, &layout, now + Duration::from_millis(350));
        assert!(has_action(&third, &PointerAction::Select(0)));
    }

    #[test]
    fn second_click_after_window_selects_again() {
        let layout = list_layout();
        let mut state = state_at(100.0, 55.0);
        let now = Instant::now();
        press(&mut state, &layout, now);
        // Hover is already Some(0) from the first press, so only the selection
        // is emitted again.
        let second = press(&mut state, &layout, now + Duration::from_millis(450));
        assert_eq!(second.actions, vec![PointerAction::Select(0)]);
    }

    #[test]
    fn click_other_row_resets_timer() {
        let layout = list_layout();
        let now = Instant::now();
        let mut state = state_at(100.0, 55.0);
        press(&mut state, &layout, now);
        state.set_position(100.0, 85.0, 1.0);
        let other = press(&mut state, &layout, now + Duration::from_millis(100));
        assert!(has_action(&other, &PointerAction::Select(1)));
        assert!(!has_action(&other, &PointerAction::Accept(1)));
        let again = press(&mut state, &layout, now + Duration::from_millis(150));
        assert_eq!(again.actions, vec![PointerAction::Accept(1)]);
    }

    #[test]
    fn no_click_behind_preview_selects_row() {
        // ListSplit: the preview pane covers the right side of the surface.
        let layout = FrameLayout::build(split_params(Preset::ListSplit));
        assert!(layout.preview.is_some());
        let mut state = state_at(600.0, 100.0);
        let out = press(&mut state, &layout, Instant::now());
        assert!(
            !out.actions
                .iter()
                .any(|action| matches!(action, PointerAction::Select(_))),
            "click in preview must not select a row: {:?}",
            out.actions
        );
        assert!(has_action(&out, &PointerAction::EnterInspect));
        assert!(state.last_click.is_none());

        // Preview metadata strip enters inspect too, never a row.
        state.set_position(600.0, 380.0, 1.0);
        let meta = press(&mut state, &layout, Instant::now());
        assert_eq!(meta.actions, vec![PointerAction::EnterInspect]);

        // GridSplit: preview pane and cell gaps select nothing.
        let grid = FrameLayout::build(split_params(Preset::GridSplit));
        assert!(grid.preview.is_some());
        let mut state = state_at(600.0, 100.0);
        let out = press(&mut state, &grid, Instant::now());
        assert_eq!(out.actions, vec![PointerAction::EnterInspect]);

        // A gap between grid cells is Outside, not a row.
        let grid = FrameLayout::build(grid_params());
        let mut state = state_at(269.0, 100.0);
        let out = press(&mut state, &grid, Instant::now());
        assert!(out.actions.is_empty(), "gap selected: {:?}", out.actions);
    }

    #[test]
    fn click_on_scrollbar_thumb_does_not_select_row() {
        let layout = list_layout();
        let mut state = state_at(795.0, 50.0);
        let out = press(&mut state, &layout, Instant::now());
        assert!(
            out.actions.is_empty(),
            "thumb press emitted: {:?}",
            out.actions
        );
        assert!(state.last_click.is_none());
        assert!(matches!(
            state.drag,
            Drag::Scrollbar { thumb_offset } if (thumb_offset - 10.0).abs() < 0.01
        ));
        assert_eq!(out.cursor, Some(CursorShape::Grabbing));
    }

    #[test]
    fn track_press_centers_thumb_and_drags() {
        let layout = list_layout();
        let scrollbar = layout.scrollbar.expect("scrollbar");
        let mut state = state_at(795.0, 150.0);
        let out = press(&mut state, &layout, Instant::now());
        // offset = thumb.h / 2 = 27; progress = (150 - 27 - 40) / (180 - 54).
        assert_eq!(out.actions, vec![PointerAction::ScrollTo(9)]);
        assert!(matches!(
            state.drag,
            Drag::Scrollbar { thumb_offset } if (thumb_offset - scrollbar.thumb.h / 2.0).abs() < 0.01
        ));
        assert_eq!(out.cursor, Some(CursorShape::Grabbing));
    }

    #[test]
    fn drag_motion_scrolls_and_release_ends_drag() {
        let layout = list_layout();
        let mut state = state_at(795.0, 50.0);
        press(&mut state, &layout, Instant::now());
        // thumb_offset = 10; drag to the bottom of the track.
        state.set_position(795.0, 166.0, 1.0);
        let motion = state.on_motion(&layout, Instant::now());
        assert_eq!(motion.actions, vec![PointerAction::ScrollTo(13)]);
        assert_eq!(motion.cursor, None); // already Grabbing
                                         // Dragging must not hover or select rows.
        state.set_position(100.0, 85.0, 1.0);
        let motion = state.on_motion(&layout, Instant::now());
        assert!(!motion
            .actions
            .iter()
            .any(|action| matches!(action, PointerAction::Hover(_) | PointerAction::Select(_))));
        let release = state.on_left_release(&layout);
        assert_eq!(state.drag, Drag::None);
        assert!(!state.left_down);
        assert_eq!(release.cursor, Some(CursorShape::Pointer));
    }

    #[test]
    fn wheel_list_scrolls_viewport_by_three() {
        let layout = list_layout();
        let mut state = state_at(100.0, 100.0);
        let down = state.on_axis(&layout, 10.0);
        assert_eq!(down.actions, vec![PointerAction::ScrollRows(3)]);
        let up = state.on_axis(&layout, -10.0);
        assert_eq!(up.actions, vec![PointerAction::ScrollRows(-3)]);
    }

    #[test]
    fn wheel_accumulates_partial_notches() {
        let layout = list_layout();
        let mut state = state_at(100.0, 100.0);
        let partial = state.on_axis(&layout, 4.0);
        assert!(partial.actions.is_empty());
        let partial = state.on_axis(&layout, 4.0);
        assert!(partial.actions.is_empty());
        let full = state.on_axis(&layout, 4.0);
        assert_eq!(full.actions, vec![PointerAction::ScrollRows(3)]);
        // Horizontal axis values are never forwarded by wayland; a zero value
        // does nothing either.
        assert!(state.on_axis(&layout, 0.0).actions.is_empty());
        state.on_axis_stop();
        let after = state.on_axis(&layout, 9.0);
        assert!(after.actions.is_empty());
    }

    #[test]
    fn wheel_grid_scrolls_one_grid_row() {
        let layout = FrameLayout::build(grid_params());
        let mut state = state_at(100.0, 100.0);
        let down = state.on_axis(&layout, 10.0);
        assert_eq!(down.actions, vec![PointerAction::ScrollRows(1)]);
        let up = state.on_axis(&layout, -10.0);
        assert_eq!(up.actions, vec![PointerAction::ScrollRows(-1)]);
    }

    #[test]
    fn wheel_inspect_emits_hook_without_scrolling() {
        let layout = inspect_layout();
        let mut state = state_at(400.0, 300.0);
        let out = state.on_axis(&layout, 10.0);
        assert_eq!(
            out.actions,
            vec![PointerAction::InspectWheel {
                notches: 1.0,
                pos_buf: (400.0, 300.0),
            }]
        );
        let up = state.on_axis(&layout, -20.0);
        assert_eq!(
            up.actions,
            vec![PointerAction::InspectWheel {
                notches: -2.0,
                pos_buf: (400.0, 300.0),
            }]
        );
    }

    #[test]
    fn hover_motion_updates_hovered() {
        let layout = list_layout();
        let mut state = state_at(400.0, 20.0);
        let first = state.on_motion(&layout, Instant::now());
        assert!(first.actions.is_empty());
        state.set_position(100.0, 115.0, 1.0);
        let over = state.on_motion(&layout, Instant::now());
        assert_eq!(over.actions, vec![PointerAction::Hover(Some(2))]);
        assert!(over.redraw);
        assert_eq!(over.cursor, Some(CursorShape::Pointer));
        // Same row again: no duplicate hover action and no redraw.
        let again = state.on_motion(&layout, Instant::now());
        assert!(again.actions.is_empty());
        assert!(!again.redraw);
        // Moving off the rows clears the hover.
        state.set_position(400.0, 250.0, 1.0);
        let off = state.on_motion(&layout, Instant::now());
        assert_eq!(off.actions, vec![PointerAction::Hover(None)]);
        assert!(off.redraw);
    }

    #[test]
    fn hover_select_moves_selection_outside_inspect() {
        let layout = list_layout();
        let mut state = PointerState::new(PointerConfig {
            hover_select: true,
            ..PointerConfig::default()
        });
        state.set_position(100.0, 115.0, 1.0);
        let out = state.on_motion(&layout, Instant::now());
        assert_eq!(
            out.actions,
            vec![PointerAction::Hover(Some(2)), PointerAction::Select(2)]
        );

        // In inspect the hover highlight is off and no row is selected.
        let inspect = inspect_layout();
        let mut state = PointerState::new(PointerConfig {
            hover_select: true,
            ..PointerConfig::default()
        });
        state.set_position(400.0, 300.0, 1.0);
        let out = state.on_motion(&inspect, Instant::now());
        assert!(
            out.actions.is_empty(),
            "inspect motion emitted: {:?}",
            out.actions
        );
        assert_eq!(out.cursor, Some(CursorShape::Grab));
    }

    #[test]
    fn leave_clears_hover_and_drag() {
        let layout = list_layout();
        let mut state = state_at(795.0, 50.0);
        press(&mut state, &layout, Instant::now());
        assert!(matches!(state.drag, Drag::Scrollbar { .. }));
        // No row was hovered before leaving, so no hover action is emitted.
        let leave = state.on_leave();
        assert!(leave.actions.is_empty());
        assert_eq!(state.hovered(), None);
        assert_eq!(state.drag, Drag::None);
        assert!(!state.left_down);
        assert!(state.last_click.is_none());

        // Hover is cleared on leave too.
        let mut state = state_at(100.0, 55.0);
        state.on_motion(&layout, Instant::now());
        assert_eq!(state.hovered(), Some(0));
        let leave = state.on_leave();
        assert_eq!(leave.actions, vec![PointerAction::Hover(None)]);
        assert_eq!(state.hovered(), None);
    }

    #[test]
    fn cursor_shapes_per_hit() {
        let list = list_layout();
        // Input -> Text.
        let mut state = state_at(400.0, 20.0);
        assert_eq!(
            state.on_motion(&list, Instant::now()).cursor,
            Some(CursorShape::Text)
        );
        // Row -> Pointer.
        let mut state = state_at(100.0, 55.0);
        assert_eq!(
            state.on_motion(&list, Instant::now()).cursor,
            Some(CursorShape::Pointer)
        );
        // Header -> Default (the initial cursor is already Default, so moving
        // from Text to Header reports the change).
        let mut state = state_at(400.0, 20.0);
        state.on_motion(&list, Instant::now());
        state.set_position(5.0, 5.0, 1.0);
        assert_eq!(
            state.on_motion(&list, Instant::now()).cursor,
            Some(CursorShape::Default)
        );
        // Scrollbar thumb -> Pointer, then Grabbing while dragging.
        let mut state = state_at(795.0, 50.0);
        assert_eq!(
            state.on_motion(&list, Instant::now()).cursor,
            Some(CursorShape::Pointer)
        );
        let press_out = press(&mut state, &list, Instant::now());
        assert_eq!(press_out.cursor, Some(CursorShape::Grabbing));
        state.set_position(100.0, 55.0, 1.0);
        let drag_out = state.on_motion(&list, Instant::now());
        assert_eq!(drag_out.cursor, None); // stays Grabbing
                                           // Repeating the same hit emits no cursor change.
        let mut state = state_at(100.0, 55.0);
        state.on_motion(&list, Instant::now());
        let repeat = state.on_motion(&list, Instant::now());
        assert_eq!(repeat.cursor, None);

        // Tabs -> Pointer.
        let mut params = list_params();
        params.tab_widths = &[40.0, 50.0, 60.0];
        let tabs = FrameLayout::build(params);
        assert_eq!(tabs.tabs.len(), 3);
        let mut state = state_at(640.0, 20.0);
        assert_eq!(
            state.on_motion(&tabs, Instant::now()).cursor,
            Some(CursorShape::Pointer)
        );

        // Inspect canvas -> Grab, inspect HUD -> Pointer.
        let inspect = inspect_layout();
        let mut state = state_at(400.0, 300.0);
        assert_eq!(
            state.on_motion(&inspect, Instant::now()).cursor,
            Some(CursorShape::Grab)
        );
        let mut state = state_at(400.0, 580.0);
        assert_eq!(
            state.on_motion(&inspect, Instant::now()).cursor,
            Some(CursorShape::Pointer)
        );
    }

    #[test]
    fn tab_click_switches_mode() {
        let mut params = list_params();
        params.tab_widths = &[40.0, 50.0, 60.0];
        let layout = FrameLayout::build(params);
        let tab_rects = layout.tabs.clone();
        assert_eq!(tab_rects.len(), 3);
        for (index, tab) in tab_rects.iter().enumerate() {
            let mut state = state_at((tab.x + tab.w / 2.0) as f64, (tab.y + tab.h / 2.0) as f64);
            let out = press(&mut state, &layout, Instant::now());
            assert_eq!(out.actions, vec![PointerAction::SwitchMode(index)]);
        }
    }

    #[test]
    fn right_click_emits_context_menu() {
        let layout = list_layout();
        let mut state = state_at(100.0, 55.0);
        let out = state.on_right_press(&layout);
        assert_eq!(out.actions, vec![PointerAction::ContextMenu]);
        // Anchor coordinates stay available for P2-C.
        assert_eq!(state.buffer, (100.0, 55.0));
        // Right press never selects, accepts or starts a drag.
        assert!(state.last_click.is_none());
        assert_eq!(state.drag, Drag::None);
        assert!(!state.left_down);
    }

    // --- P2-C menu / pan pointer tests -----------------------------------

    fn inspect_menu_layout() -> FrameLayout {
        use crate::hit::MenuLayout;
        let mut params = list_params();
        params.buffer_h = 600.0;
        params.inspect = true;
        let bounds = crate::hit::inspect_geometry(800.0, 600.0, 10.0, 1.0, 12.0, true).canvas;
        let widths = [80.0, 40.0, 100.0];
        params.menu = Some(MenuLayout::build(
            Some((bounds.x + 100.0, bounds.y + 100.0)),
            bounds,
            &widths,
            12.0,
            1.0,
        ));
        FrameLayout::build(params)
    }

    fn menu_item_centre(layout: &FrameLayout, index: usize) -> (f64, f64) {
        let item = &layout.menu.as_ref().expect("menu").items[index];
        (
            (item.x + item.w / 2.0) as f64,
            (item.y + item.h / 2.0) as f64,
        )
    }

    #[test]
    fn menu_left_click_activates_item_or_dismisses_outside() {
        let layout = inspect_menu_layout();
        let (ix, iy) = menu_item_centre(&layout, 1);
        let mut state = state_at(ix, iy);
        let out = press(&mut state, &layout, Instant::now());
        assert_eq!(out.actions, vec![PointerAction::MenuActivate(1)]);
        // A click on the canvas outside the menu dismisses it.
        let mut state = state_at(50.0, 50.0);
        let out = press(&mut state, &layout, Instant::now());
        assert_eq!(out.actions, vec![PointerAction::MenuDismiss]);
        // A click on menu background between items also dismisses.
        let menu = layout.menu.as_ref().unwrap();
        let mut state = state_at(
            (menu.rect.x + 2.0) as f64,
            (menu.rect.y + menu.rect.h - 2.0) as f64,
        );
        let out = press(&mut state, &layout, Instant::now());
        assert_eq!(out.actions, vec![PointerAction::MenuDismiss]);
    }

    #[test]
    fn menu_motion_hovers_items_without_row_hover() {
        let layout = inspect_menu_layout();
        let (ix, iy) = menu_item_centre(&layout, 2);
        let mut state = state_at(ix, iy);
        let out = state.on_motion(&layout, Instant::now());
        assert_eq!(out.actions, vec![PointerAction::MenuHover(2)]);
        assert_eq!(out.cursor, Some(CursorShape::Default));
        // Moving off the menu onto the canvas emits no menu hover and keeps
        // the canvas cursor; outside the canvas the cursor is Default.
        state.set_position(50.0, 50.0, 1.0);
        let out = state.on_motion(&layout, Instant::now());
        assert!(out.actions.is_empty(), "actions: {:?}", out.actions);
        assert_eq!(out.cursor, Some(CursorShape::Grab));
        state.set_position(5.0, 5.0, 1.0);
        let out = state.on_motion(&layout, Instant::now());
        assert!(out.actions.is_empty(), "actions: {:?}", out.actions);
        assert_eq!(out.cursor, Some(CursorShape::Default));
    }

    #[test]
    fn menu_right_click_dismisses_but_hud_noop() {
        let layout = inspect_menu_layout();
        // Right-click on the canvas closes the open menu.
        let mut state = state_at(50.0, 50.0);
        let out = state.on_right_press(&layout);
        assert_eq!(out.actions, vec![PointerAction::MenuDismiss]);
        // Right-click on the HUD is a no-op even with the menu open.
        let mut state = state_at(400.0, 580.0);
        let out = state.on_right_press(&layout);
        assert!(out.actions.is_empty(), "actions: {:?}", out.actions);
    }

    #[test]
    fn menu_wheel_does_not_zoom() {
        let layout = inspect_menu_layout();
        let mut state = state_at(400.0, 300.0);
        let out = state.on_axis(&layout, 10.0);
        assert!(out.actions.is_empty(), "actions: {:?}", out.actions);
    }

    #[test]
    fn inspect_canvas_drag_pans_and_release_ends_drag() {
        let layout = inspect_layout();
        let mut state = state_at(400.0, 300.0);
        let down = press(&mut state, &layout, Instant::now());
        assert_eq!(
            down.actions,
            vec![PointerAction::InspectCanvasPress {
                pos_buf: (400.0, 300.0),
            }]
        );
        assert_eq!(state.drag, Drag::InspectPan);
        assert_eq!(down.cursor, Some(CursorShape::Grab));
        // Motion while panning emits the pan hook and shows Grabbing.
        state.set_position(450.0, 320.0, 1.0);
        let motion = state.on_motion(&layout, Instant::now());
        assert_eq!(
            motion.actions,
            vec![PointerAction::InspectPanMove {
                pos_buf: (450.0, 320.0),
            }]
        );
        assert_eq!(motion.cursor, Some(CursorShape::Grabbing));
        // Release emits InspectPanEnd and restores the Grab cursor.
        let up = state.on_left_release(&layout);
        assert_eq!(up.actions, vec![PointerAction::InspectPanEnd]);
        assert_eq!(state.drag, Drag::None);
        assert!(!state.left_down);
        assert_eq!(up.cursor, Some(CursorShape::Grab));
    }

    #[test]
    fn right_click_inspect_hud_without_menu_is_noop() {
        let layout = inspect_layout();
        let mut state = state_at(400.0, 580.0);
        let out = state.on_right_press(&layout);
        assert!(out.actions.is_empty(), "actions: {:?}", out.actions);
        // Right-click on the canvas outside inspect still requests the menu.
        let list = list_layout();
        let mut state = state_at(100.0, 55.0);
        let out = state.on_right_press(&list);
        assert_eq!(out.actions, vec![PointerAction::ContextMenu]);
    }

    #[test]
    fn inspect_canvas_press_hook_and_hud_noop() {
        let layout = inspect_layout();
        let mut state = state_at(400.0, 300.0);
        let out = press(&mut state, &layout, Instant::now());
        assert_eq!(
            out.actions,
            vec![PointerAction::InspectCanvasPress {
                pos_buf: (400.0, 300.0),
            }]
        );
        assert_eq!(out.cursor, Some(CursorShape::Grab));
        assert!(state.last_click.is_none());
        // HUD press is a no-op in P2-B.
        state.set_position(400.0, 580.0, 1.0);
        let hud = press(&mut state, &layout, Instant::now());
        assert!(
            hud.actions.is_empty(),
            "HUD press emitted: {:?}",
            hud.actions
        );
    }

    #[test]
    fn enter_inspect_on_preview_click_only_when_inactive() {
        let layout = FrameLayout::build(split_params(Preset::ListSplit));
        let mut state = state_at(600.0, 100.0);
        let out = press(&mut state, &layout, Instant::now());
        assert_eq!(out.actions, vec![PointerAction::EnterInspect]);

        // Inside inspect the same coordinates hit the inspect canvas, so only
        // the canvas hook fires (never EnterInspect).
        let inspect = inspect_layout();
        let mut state = state_at(600.0, 100.0);
        let out = press(&mut state, &inspect, Instant::now());
        assert_eq!(
            out.actions,
            vec![PointerAction::InspectCanvasPress {
                pos_buf: (600.0, 100.0),
            }]
        );
    }

    #[test]
    fn enter_resets_transient_state() {
        let layout = list_layout();
        let now = Instant::now();
        let mut state = state_at(795.0, 50.0);
        press(&mut state, &layout, now);
        state.reset_for_enter(100.0, 55.0, 1.0);
        let out = state.on_enter(&layout, now);
        assert_eq!(out.actions, vec![PointerAction::Hover(Some(0))]);
        assert_eq!(out.cursor, Some(CursorShape::Pointer));
        assert_eq!(state.drag, Drag::None);
        assert!(!state.left_down);
        assert!(state.last_click.is_none());
        // A click right after Enter is a fresh single click (no accept); the
        // hover was already reported by Enter.
        let click = press(&mut state, &layout, now);
        assert_eq!(click.actions, vec![PointerAction::Select(0)]);
    }

    #[test]
    fn refresh_tracks_layout_changes_without_selecting() {
        let mut state = state_at(100.0, 115.0);
        let layout = list_layout();
        state.on_motion(&layout, Instant::now());
        assert_eq!(state.hovered(), Some(2));
        // Scrolling the list moves row 2 out from under the pointer.
        let mut params = list_params();
        params.scroll = 10;
        let scrolled = FrameLayout::build(params);
        let out = state.refresh(&scrolled);
        // y=115 is row slot 2 of the new window -> absolute row 12.
        assert_eq!(out.actions, vec![PointerAction::Hover(Some(12))]);
        assert!(!out
            .actions
            .iter()
            .any(|action| matches!(action, PointerAction::Select(_))));
    }

    #[test]
    fn scale_converts_logical_surface_to_buffer_pixels() {
        let mut params = list_params();
        params.buffer_w = 1600.0;
        params.buffer_h = 600.0;
        params.scale = 2.0;
        params.row_height = 60.0;
        let layout = FrameLayout::build(params);
        let mut state = state();
        // Logical (50, 27.5) -> buffer (100, 55) -> first row.
        state.set_position(50.0, 27.5, 2.0);
        assert_eq!(state.buffer, (100.0, 55.0));
        let out = press(&mut state, &layout, Instant::now());
        assert!(has_action(&out, &PointerAction::Select(0)));
    }

    #[test]
    fn grid_clicks_hit_cells_and_gaps_never_select() {
        let layout = FrameLayout::build(grid_params());
        // Row 0 col 1.
        let mut state = state_at(300.0, 100.0);
        let out = press(&mut state, &layout, Instant::now());
        assert!(has_action(&out, &PointerAction::Select(1)));
        // Grid row 1 col 0 -> row 3.
        let mut state = state_at(100.0, 400.0);
        let out = press(&mut state, &layout, Instant::now());
        assert!(has_action(&out, &PointerAction::Select(3)));
        // Vertical gap between grid rows -> Outside.
        let mut state = state_at(100.0, 300.0);
        let out = press(&mut state, &layout, Instant::now());
        assert!(out.actions.is_empty(), "gap selected: {:?}", out.actions);
    }

    #[test]
    fn double_click_accept_requires_selected_selectable_row() {
        // Normal case: first click selected row 2, second click accepts it.
        assert!(double_click_accepts(Some(2), 2, true));
        // Non-selectable row: even when it happens to be the selected index,
        // it must never be accepted (it could never have become selected).
        assert!(!double_click_accepts(Some(2), 2, false));
        // Stale selection: the row under the pointer is not what is selected.
        assert!(!double_click_accepts(Some(1), 2, true));
        assert!(!double_click_accepts(None, 2, true));
    }

    #[test]
    fn max_scroll_matches_layout_and_grid_semantics() {
        let list = list_layout();
        assert_eq!(max_scroll(&list), 14);
        let grid = FrameLayout::build(grid_params());
        // 20 entries / 3 columns = 7 grid rows; 6 capacity / 3 columns = 2
        // visible grid rows; (7 - 2) * 3 = 15 entries.
        assert_eq!(max_scroll(&grid), 15);
        // Dragging to the track end reaches max_scroll.
        let mut state = state_at(795.0, 50.0);
        press(&mut state, &list, Instant::now());
        state.set_position(795.0, 250.0, 1.0);
        let out = state.on_motion(&list, Instant::now());
        assert_eq!(out.actions, vec![PointerAction::ScrollTo(14)]);
    }

    #[test]
    fn ctrl_click_requests_mark_toggle_without_select_or_accept() {
        let layout = list_layout();
        let mut state = state_at(100.0, 85.0);
        let ctrl = Mods {
            ctrl: true,
            ..Mods::default()
        };
        let first = press_with_mods(&mut state, &layout, Instant::now(), ctrl);
        assert_eq!(
            first.actions,
            vec![PointerAction::ToggleMark(1), PointerAction::Hover(Some(1))]
        );
        assert!(first.redraw);
        // Ctrl+click never opens a double-click window, so a plain click right
        // after it only selects.
        let after = press_with_mods(
            &mut state,
            &layout,
            Instant::now() + Duration::from_millis(50),
            Mods::default(),
        );
        assert!(!has_action(&after, &PointerAction::Accept(1)));
        assert!(has_action(&after, &PointerAction::Select(1)));
    }

    #[test]
    fn shift_click_requests_mark_range_and_ctrl_wins() {
        let layout = list_layout();
        let mut state = state_at(100.0, 85.0);
        let shift = Mods {
            shift: true,
            ..Mods::default()
        };
        let out = press_with_mods(&mut state, &layout, Instant::now(), shift);
        assert_eq!(
            out.actions,
            vec![PointerAction::MarkRange(1), PointerAction::Hover(Some(1))]
        );
        let both = Mods {
            ctrl: true,
            shift: true,
            ..Mods::default()
        };
        let out = press_with_mods(&mut state, &layout, Instant::now(), both);
        // Ctrl wins; hover is already on row 1 from the previous press, so no
        // Hover action is emitted.
        assert_eq!(out.actions, vec![PointerAction::ToggleMark(1)]);
    }
}
