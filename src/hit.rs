//! Pure layout geometry and pointer hit-testing for the launcher surface.
//!
//! All coordinates are **buffer pixels** (the pixel space of `Renderer::pixmap`).
//! The module is independent of rendering and Wayland state so the renderer,
//! the pointer state machine and unit tests share one source of truth for
//! geometry.

use crate::config::Preset;

/// Axis-aligned rectangle in buffer pixels.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    /// Construct a rectangle from its top-left corner and size.
    pub const fn from_xywh(x: f32, y: f32, w: f32, h: f32) -> Self {
        Rect { x, y, w, h }
    }

    /// Right edge (exclusive).
    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    /// Bottom edge (exclusive).
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    /// Half-open containment: `x` in `[x, right)` and `y` in `[y, bottom)`.
    pub fn contains(&self, px: f32, py: f32) -> bool {
        (self.x..self.right()).contains(&px) && (self.y..self.bottom()).contains(&py)
    }
}

/// Image-grid configuration needed to compute cell geometry.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridSpec {
    pub columns: usize,
    /// Width / height ratio of a grid cell.
    pub aspect: f32,
    pub show_captions: bool,
}

impl Default for GridSpec {
    fn default() -> Self {
        GridSpec {
            columns: 4,
            aspect: 1.0,
            show_captions: true,
        }
    }
}

/// Geometry shared by grid rendering and pointer hit-testing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridMetrics {
    pub columns: usize,
    pub cell_w: f32,
    pub cell_h: f32,
    pub cell_gap: f32,
    /// Visual height of one entry: thumbnail plus optional caption.
    pub row_extent: f32,
    /// Distance from one grid row top to the next grid row top.
    pub row_stride: f32,
}

/// Scrollbar geometry in buffer pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScrollbarGeom {
    /// Drawn track strip (the thumb travels inside it).
    pub track: Rect,
    /// Drawn thumb.
    pub thumb: Rect,
    /// Whether dragging the thumb maps to scrolling.
    pub draggable: bool,
}

/// In-surface context menu geometry (used by the inspect view later).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MenuLayout {
    pub rect: Rect,
    pub items: Vec<Rect>,
}

/// In-surface context menu metrics (buffer pixels, scaled by surface scale).
pub const MENU_OUTER_PAD: f32 = 4.0;
pub const MENU_ITEM_PAD_X: f32 = 10.0;
pub const MENU_ITEM_PAD_Y: f32 = 4.0;
pub const MENU_MIN_WIDTH: f32 = 120.0;
pub const MENU_RADIUS: f32 = 6.0;

impl MenuLayout {
    /// Build the inspect context menu geometry from measured label widths.
    ///
    /// `anchor` is the buffer-pixel right-click position; `None` (keyboard
    /// opened) centres the menu on `bounds` (the inspect canvas). The menu is
    /// clamped inside `bounds` and flips left/up when it would overflow the
    /// right/bottom edge. `rect` covers the full background (padding included)
    /// so hit-testing can treat menu background clicks as `Hit::Outside`.
    pub fn build(
        anchor: Option<(f32, f32)>,
        bounds: Rect,
        widths: &[f32],
        line_height: f32,
        scale: f32,
    ) -> MenuLayout {
        let scale = scale.max(0.1);
        let outer_pad = MENU_OUTER_PAD * scale;
        let item_pad_x = MENU_ITEM_PAD_X * scale;
        let item_h = (line_height + 2.0 * MENU_ITEM_PAD_Y * scale).max(22.0 * scale);
        let max_width = widths.iter().copied().fold(0.0_f32, f32::max);
        let min_w = MENU_MIN_WIDTH * scale;
        let width = (max_width + 2.0 * item_pad_x)
            .max(min_w)
            .min(bounds.w.max(0.0));
        let height = (widths.len() as f32 * item_h + 2.0 * outer_pad).min(bounds.h.max(0.0));
        let (mut x, mut y) = match anchor {
            Some((ax, ay)) => (ax, ay),
            None => (
                bounds.x + (bounds.w - width) / 2.0,
                bounds.y + (bounds.h - height) / 2.0,
            ),
        };
        // Flip left/up when overflowing the right/bottom edge, then clamp so
        // the menu always stays inside the bounds.
        if x + width > bounds.right() {
            x -= width;
        }
        if y + height > bounds.bottom() {
            y -= height;
        }
        x = x.clamp(bounds.x, (bounds.right() - width).max(bounds.x));
        y = y.clamp(bounds.y, (bounds.bottom() - height).max(bounds.y));
        let rect = Rect::from_xywh(x, y, width, height);
        let mut items = Vec::with_capacity(widths.len());
        for index in 0..widths.len() {
            items.push(Rect::from_xywh(
                x + outer_pad,
                y + outer_pad + index as f32 * item_h,
                (width - 2.0 * outer_pad).max(0.0),
                item_h,
            ));
        }
        MenuLayout { rect, items }
    }
}

/// Inspect zoom limits and keyboard/wheel step (multiplier per step).
pub const INSPECT_ZOOM_MIN: f32 = 1.0;
pub const INSPECT_ZOOM_MAX: f32 = 8.0;
pub const INSPECT_ZOOM_STEP: f32 = 1.25;

/// Fit size of an image inside a box (same math as the preview fit).
pub fn fit_size(image: (f32, f32), box_size: (f32, f32)) -> (f32, f32) {
    let (iw, ih) = image;
    let (bw, bh) = box_size;
    if iw <= 0.0 || ih <= 0.0 || bw <= 0.0 || bh <= 0.0 {
        return (0.0, 0.0);
    }
    let scale = (bw / iw).min(bh / ih);
    (iw * scale, ih * scale)
}

/// Clamp a zoom factor to the supported inspect range (NaN falls back to fit).
pub fn clamp_inspect_zoom(zoom: f32) -> f32 {
    if zoom.is_finite() {
        zoom.clamp(INSPECT_ZOOM_MIN, INSPECT_ZOOM_MAX)
    } else {
        INSPECT_ZOOM_MIN
    }
}

/// Clamp the image-centre offset (relative to the canvas centre, buffer px) so
/// a zoomed image always covers the canvas on each axis where it is larger,
/// and stays centred on an axis where it is smaller than the canvas.
pub fn clamp_inspect_pan(
    pan: (f32, f32),
    zoom: f32,
    fit: (f32, f32),
    canvas: (f32, f32),
) -> (f32, f32) {
    let zoom = clamp_inspect_zoom(zoom);
    let max_x = ((fit.0 * zoom - canvas.0) / 2.0).max(0.0);
    let max_y = ((fit.1 * zoom - canvas.1) / 2.0).max(0.0);
    let px = if pan.0.is_finite() {
        pan.0.clamp(-max_x, max_x)
    } else {
        0.0
    };
    let py = if pan.1.is_finite() {
        pan.1.clamp(-max_y, max_y)
    } else {
        0.0
    };
    (px, py)
}

/// Zoom to `new_zoom` keeping the image point under `anchor` (relative to the
/// canvas centre, buffer px) fixed: `pan' = anchor - (anchor - pan) * (new/old)`.
/// Returns the clamped `(zoom, pan)`.
pub fn zoom_inspect_at(
    zoom: f32,
    pan: (f32, f32),
    new_zoom: f32,
    anchor: (f32, f32),
    fit: (f32, f32),
    canvas: (f32, f32),
) -> (f32, (f32, f32)) {
    let old_zoom = clamp_inspect_zoom(zoom);
    let zoom = clamp_inspect_zoom(new_zoom);
    if zoom == INSPECT_ZOOM_MIN {
        // At fit the image is always centred.
        return (INSPECT_ZOOM_MIN, (0.0, 0.0));
    }
    let ratio = zoom / old_zoom;
    let scaled = |a: f32, p: f32| a - (a - p) * ratio;
    let wanted = (scaled(anchor.0, pan.0), scaled(anchor.1, pan.1));
    let clamped = clamp_inspect_pan(wanted, zoom, fit, canvas);
    (zoom, clamped)
}

/// Top-left and size of the drawn image inside the canvas:
/// `canvas centre + pan - fit * zoom / 2`.
pub fn inspect_image_rect(canvas: Rect, fit: (f32, f32), zoom: f32, pan: (f32, f32)) -> Rect {
    let zoom = clamp_inspect_zoom(zoom);
    let w = fit.0 * zoom;
    let h = fit.1 * zoom;
    let cx = canvas.x + canvas.w / 2.0 + pan.0;
    let cy = canvas.y + canvas.h / 2.0 + pan.1;
    Rect::from_xywh(cx - w / 2.0, cy - h / 2.0, w, h)
}

/// What lies under a pointer position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    Header,
    Input,
    Tab(usize),
    /// Absolute index into `app.rows` (already includes `app.scroll`).
    Row(usize),
    Preview,
    PreviewMeta,
    /// `track` is true whenever the pointer is on the scrollbar strip (the
    /// thumb included); `thumb` is true only when the pointer is on the thumb.
    Scrollbar {
        track: bool,
        thumb: bool,
        draggable: bool,
    },
    InspectHud,
    InspectCanvas,
    Menu(usize),
    Outside,
}

/// Geometry of one rendered frame in buffer pixels.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FrameLayout {
    pub header: Rect,
    pub input: Rect,
    pub tabs: Vec<Rect>,
    pub list: Rect,
    pub preview: Option<Rect>,
    pub preview_meta: Option<Rect>,
    pub scrollbar: Option<ScrollbarGeom>,
    pub cells: Option<GridMetrics>,
    pub inspect_canvas: Option<Rect>,
    pub inspect_hud: Option<Rect>,
    pub menu: Option<MenuLayout>,
    /// Row height for list layouts (`Preset::List` and `Preset::ListSplit`).
    pub row_height: f32,
    /// Number of visible rows/cells used for scrolling.
    pub viewport_rows: usize,
    /// Scroll offset (first visible row index) the layout was built with.
    pub scroll: usize,
    /// Total number of rows in `app.rows`.
    pub row_count: usize,
    /// Whether the frame was laid out right-to-left (mirrored chrome).
    pub rtl: bool,
    /// Header message box when `--mesg` is set.
    pub mesg: Option<Rect>,
    /// Header match-counter box when `--counter` is on.
    pub counter: Option<Rect>,
    /// Combi scope chip box when a prefix scope is active.
    pub scope_chip: Option<Rect>,
}

/// Explicit renderer metrics needed to build a [`FrameLayout`].
///
/// `preset` is the **effective** preset: non-browser modes always render as a
/// plain list, so pass `Preset::List` for them.
#[derive(Debug, Clone)]
pub struct BuildParams<'a> {
    pub buffer_w: f32,
    pub buffer_h: f32,
    pub scale: f32,
    pub padding: f32,
    pub header_height: f32,
    pub row_height: f32,
    pub font_px: f32,
    pub line_height: f32,
    pub preset: Preset,
    pub grid: GridSpec,
    pub inspect: bool,
    pub hud_visible: bool,
    /// Visible rows for `Preset::List`; grid and `ListSplit` capacities are
    /// derived from the geometry.
    pub viewport_rows: usize,
    pub row_count: usize,
    pub scroll: usize,
    /// Measured prompt width when a prompt is set (`None` when empty).
    pub prompt_width: Option<f32>,
    /// Measured widths of the mode-tab labels.
    pub tab_widths: &'a [f32],
    pub menu: Option<MenuLayout>,
    /// Mirror the chrome for right-to-left layout.
    pub rtl: bool,
    /// Measured width of the header message (`--mesg`).
    pub mesg_width: Option<f32>,
    /// Measured width of the match counter (`--counter`).
    pub counter_width: Option<f32>,
    /// Measured width of the combi scope chip.
    pub chip_width: Option<f32>,
}

/// Pure geometry inputs shared by the media helpers and [`FrameLayout::build`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MediaParams {
    pub buffer_w: f32,
    pub buffer_h: f32,
    pub padding: f32,
    pub header_height: f32,
    pub scale: f32,
    pub row_height: f32,
    pub font_px: f32,
    pub grid: GridSpec,
    /// Mirror panes and grid columns for right-to-left layout.
    pub rtl: bool,
}

/// Content area plus list/preview panes for grid and split presets.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaneLayout {
    pub content: Rect,
    pub list: Rect,
    pub preview: Option<Rect>,
}

/// Number of grid columns that fit in `list_w` at `scale`.
pub fn grid_column_count(list_w: f32, scale: f32, configured: usize) -> usize {
    let cell_gap = (4.0f32 * scale).max(2.0f32);
    let min_cell_w = (36.0f32 * scale).max(24.0f32);
    let max_cols = (((list_w + cell_gap) / (min_cell_w + cell_gap))
        .floor()
        .max(1.0)) as usize;
    configured.max(1).min(max_cols)
}

/// Compute grid cell geometry for a list rectangle of width `list_w`.
pub fn grid_metrics(
    list_w: f32,
    scale: f32,
    configured_columns: usize,
    aspect: f32,
    font_px: f32,
    show_captions: bool,
) -> GridMetrics {
    let cell_gap = (4.0 * scale).max(2.0);
    let columns = grid_column_count(list_w, scale, configured_columns);
    let cell_w = ((list_w - cell_gap * (columns - 1) as f32) / columns as f32).max(1.0);
    let cell_h = (cell_w / aspect.max(0.05)).max(1.0);
    let caption_h = if show_captions { font_px * 1.35 } else { 0.0 };
    let row_extent = cell_h + caption_h;
    GridMetrics {
        columns,
        cell_w,
        cell_h,
        cell_gap,
        row_extent,
        row_stride: row_extent + cell_gap,
    }
}

/// Logical slot column (0..columns, reading order) to visual column (0 =
/// leftmost on screen). With `rtl`, slot 0 lands in the rightmost column.
pub fn grid_visual_column(columns: usize, slot_column: usize, rtl: bool) -> usize {
    if rtl {
        columns - 1 - slot_column
    } else {
        slot_column
    }
}

/// Mirror a header box horizontally for RTL chrome; leaves the rect unchanged
/// when the caller only invokes it for RTL builds.
fn mirror_x(rect: Rect, buffer_w: f32) -> Rect {
    Rect {
        x: buffer_w - rect.x - rect.w,
        ..rect
    }
}

/// Map a pointer position (in buffer pixels) inside the grid list rectangle to
/// an entry index in `app.rows`, accounting for the current scroll offset.
///
/// Clicks in gaps between cells, in the preview pane, or on a row clipped by
/// the bottom edge select nothing.
pub fn grid_hit_test(
    list: Rect,
    metrics: &GridMetrics,
    pointer: (f32, f32),
    scroll: usize,
    row_count: usize,
    rtl: bool,
) -> Option<usize> {
    let (px, py) = pointer;
    if list.w <= 0.0
        || list.h <= 0.0
        || !(list.x..list.right()).contains(&px)
        || !(list.y..list.bottom()).contains(&py)
    {
        return None;
    }
    let cell_stride = metrics.cell_w + metrics.cell_gap;
    if cell_stride <= 0.0 || metrics.row_stride <= 0.0 {
        return None;
    }
    let rel_x = px - list.x;
    let rel_y = py - list.y;
    let column = (rel_x / cell_stride).floor() as usize;
    if column >= metrics.columns {
        return None;
    }
    if rel_x - column as f32 * cell_stride >= metrics.cell_w {
        return None; // horizontal gap between cells
    }
    let slot_column = grid_visual_column(metrics.columns, column, rtl);
    let grid_row = (rel_y / metrics.row_stride).floor() as usize;
    let row_top = grid_row as f32 * metrics.row_stride;
    if rel_y - row_top >= metrics.row_extent {
        return None; // vertical gap between rows
    }
    if row_top + metrics.cell_h > list.h + 0.5 {
        return None; // row is clipped by the bottom edge
    }
    let index = scroll
        .checked_add(grid_row.checked_mul(metrics.columns)?)?
        .checked_add(slot_column)?;
    (index < row_count).then_some(index)
}

/// Content rectangle below the header: x = padding, y = padding + header +
/// separator, width = buffer - 2 * padding, height = remaining space.
pub fn media_content_rect(
    buffer_w: f32,
    buffer_h: f32,
    padding: f32,
    header_height: f32,
    scale: f32,
) -> Rect {
    let content_x = padding;
    let content_y = padding + header_height + (1.0f32 * scale).max(1.0f32);
    let content_w = (buffer_w - padding * 2.0).max(0.0);
    let content_h = (buffer_h - content_y - padding).max(0.0);
    Rect::from_xywh(content_x, content_y, content_w, content_h)
}

/// List and preview pane rectangles for a grid or split preset.
pub fn pane_layout(preset: Preset, media: &MediaParams) -> PaneLayout {
    let content = media_content_rect(
        media.buffer_w,
        media.buffer_h,
        media.padding,
        media.header_height,
        media.scale,
    );
    let split = matches!(preset, Preset::GridSplit | Preset::ListSplit);
    let preview_w = if split {
        (content.w * 0.42)
            .max(120.0 * media.scale)
            .min(content.w * 0.65)
    } else {
        0.0
    };
    let gap = if split {
        (media.padding * 0.75).max(6.0 * media.scale)
    } else {
        0.0
    };
    let list_w = (content.w - preview_w - gap).max(1.0);
    let (list, preview) = if media.rtl {
        let preview = if split {
            Some(Rect::from_xywh(content.x, content.y, preview_w, content.h))
        } else {
            None
        };
        let list = Rect::from_xywh(content.x + preview_w + gap, content.y, list_w, content.h);
        (list, preview)
    } else {
        let list = Rect::from_xywh(content.x, content.y, list_w, content.h);
        let preview = if split {
            Some(Rect::from_xywh(
                content.x + list_w + gap,
                content.y,
                preview_w,
                content.h,
            ))
        } else {
            None
        };
        (list, preview)
    };
    PaneLayout {
        content,
        list,
        preview,
    }
}

/// Number of entries visible in the current media layout, used to size the
/// app scroll window. Returns `None` for plain list modes.
pub fn media_visible_capacity(preset: Preset, media: &MediaParams) -> Option<usize> {
    let panes = pane_layout(preset, media);
    if panes.content.w <= 0.0 || panes.content.h <= 0.0 {
        return None;
    }
    match preset {
        Preset::Grid | Preset::GridSplit => {
            let metrics = grid_metrics(
                panes.list.w,
                media.scale,
                media.grid.columns,
                media.grid.aspect,
                media.font_px,
                media.grid.show_captions,
            );
            let visible_rows = (((panes.content.h + metrics.cell_gap) / metrics.row_stride)
                .floor()
                .max(1.0)) as usize;
            Some(metrics.columns * visible_rows)
        }
        Preset::ListSplit => {
            let rows = ((panes.content.h / media.row_height.max(1.0))
                .floor()
                .max(1.0)) as usize;
            Some(rows)
        }
        Preset::List => None,
    }
}

/// Column count for the active image grid, used for left/right and row-based
/// up/down navigation. Returns `None` for list/inspect views.
pub fn media_grid_columns(preset: Preset, media: &MediaParams) -> Option<usize> {
    let panes = pane_layout(preset, media);
    if panes.content.w <= 0.0 {
        return None;
    }
    match preset {
        Preset::Grid | Preset::GridSplit => Some(grid_column_count(
            panes.list.w,
            media.scale,
            media.grid.columns,
        )),
        Preset::List | Preset::ListSplit => None,
    }
}

/// Map a pointer position in logical surface coordinates to the row index
/// under it in the image grid. Returns `None` for list presets or clicks
/// outside cells (gaps, preview pane, clipped rows).
pub fn media_pointer_row(
    preset: Preset,
    media: &MediaParams,
    x: f64,
    y: f64,
    scroll: usize,
    row_count: usize,
) -> Option<usize> {
    if !matches!(preset, Preset::Grid | Preset::GridSplit) {
        return None;
    }
    let panes = pane_layout(preset, media);
    if panes.content.w <= 0.0 || panes.content.h <= 0.0 {
        return None;
    }
    let metrics = grid_metrics(
        panes.list.w,
        media.scale,
        media.grid.columns,
        media.grid.aspect,
        media.font_px,
        media.grid.show_captions,
    );
    grid_hit_test(
        panes.list,
        &metrics,
        (x as f32 * media.scale, y as f32 * media.scale),
        scroll,
        row_count,
        media.rtl,
    )
}

impl FrameLayout {
    /// Build a frame layout from explicit renderer metrics.
    pub fn build(params: BuildParams<'_>) -> FrameLayout {
        let bw = params.buffer_w;
        let bh = params.buffer_h;
        let scale = params.scale.max(0.1);
        let pad = params.padding;
        let header_height = params.header_height;
        let row_height = params.row_height;
        let font_px = params.font_px;
        let line_height = params.line_height;
        let mut layout = FrameLayout {
            row_height,
            scroll: params.scroll,
            row_count: params.row_count,
            menu: params.menu.clone(),
            rtl: params.rtl,
            ..FrameLayout::default()
        };

        if params.inspect {
            let inspect = inspect_geometry(bw, bh, pad, scale, line_height, params.hud_visible);
            layout.inspect_canvas = Some(inspect.canvas);
            layout.inspect_hud = inspect.hud;
            return layout;
        }

        let text_x = pad;
        let tabs_gap = (font_px * 0.6).max(4.0);
        let tabs_width = if params.tab_widths.is_empty() {
            0.0
        } else {
            params.tab_widths.iter().sum::<f32>() + tabs_gap * (params.tab_widths.len() - 1) as f32
        };
        layout.header = Rect::from_xywh(0.0, 0.0, bw, pad + header_height);
        // Compute the header in reading order (leading: prompt, chip, input;
        // trailing: counter, mesg, tabs), then mirror the boxes for RTL chrome.
        let constants_font = font_px;
        let prompt_gap = if params.prompt_width.is_some() {
            (constants_font * 0.45).max(2.0)
        } else {
            0.0
        };
        let base_input_x = match params.prompt_width {
            Some(width) => text_x + width + prompt_gap,
            None => text_x,
        };
        let tabs_x = bw - pad - tabs_width;
        let show_tabs =
            !params.tab_widths.is_empty() && tabs_x > base_input_x + (bw - pad - text_x) * 0.35;
        // Scope chip sits between the prompt and the input.
        let mut input_x = base_input_x;
        let mut scope_chip = None;
        if let Some(cw) = params.chip_width.filter(|w| *w > 0.0) {
            let w = cw.min((bw - pad - base_input_x).max(0.0));
            scope_chip = Some(Rect::from_xywh(base_input_x, pad, w, header_height));
            input_x = (base_input_x + w + prompt_gap).min(bw - pad);
        }
        // Trailing elements are laid out from the trailing edge inward:
        // counter first, then mesg to its left; tabs stay put.
        let mut trailing_x = if show_tabs {
            tabs_x - tabs_gap
        } else {
            bw - pad
        };
        let mut counter = None;
        if let Some(cw) = params.counter_width.filter(|w| *w > 0.0) {
            if trailing_x - cw >= input_x {
                counter = Some(Rect::from_xywh(trailing_x - cw, pad, cw, header_height));
                trailing_x -= cw + tabs_gap;
            }
        }
        let mut mesg = None;
        if let Some(mw) = params.mesg_width.filter(|w| *w > 0.0) {
            let avail = (trailing_x - tabs_gap - input_x).max(0.0);
            let w = mw.min(avail);
            if w > 0.0 {
                mesg = Some(Rect::from_xywh(trailing_x - w, pad, w, header_height));
                trailing_x -= w + tabs_gap;
            }
        }
        let input_right = trailing_x.max(input_x);
        layout.input = Rect::from_xywh(
            input_x,
            pad,
            (input_right - input_x).max(0.0),
            header_height,
        );
        if show_tabs {
            let mut tab_x = tabs_x;
            for width in params.tab_widths {
                layout
                    .tabs
                    .push(Rect::from_xywh(tab_x, pad, *width, header_height));
                tab_x += width + tabs_gap;
            }
        }
        if params.rtl {
            layout.input = mirror_x(layout.input, bw);
            for tab in &mut layout.tabs {
                *tab = mirror_x(*tab, bw);
            }
            scope_chip = scope_chip.map(|rect| mirror_x(rect, bw));
            counter = counter.map(|rect| mirror_x(rect, bw));
            mesg = mesg.map(|rect| mirror_x(rect, bw));
        }
        layout.scope_chip = scope_chip;
        layout.counter = counter;
        layout.mesg = mesg;

        let media = MediaParams {
            buffer_w: bw,
            buffer_h: bh,
            padding: pad,
            header_height,
            scale,
            row_height,
            font_px,
            grid: params.grid,
            rtl: params.rtl,
        };
        if params.preset == Preset::List {
            let list_top = pad + header_height;
            layout.list = Rect::from_xywh(0.0, list_top, bw, (bh - list_top).max(0.0));
            layout.viewport_rows = params.viewport_rows.max(1);
            if layout.row_count > layout.viewport_rows {
                layout.scrollbar = Some(list_scrollbar(
                    bw,
                    bh,
                    scale,
                    list_top,
                    row_height,
                    layout.viewport_rows,
                    layout.row_count,
                    layout.scroll,
                    params.rtl,
                ));
            }
            return layout;
        }

        let panes = pane_layout(params.preset, &media);
        layout.list = panes.list;
        layout.preview = panes.preview;
        if let Some(preview) = panes.preview {
            layout.preview_meta = Some(preview_meta_rect(preview, scale, line_height));
        }
        let capacity = media_visible_capacity(params.preset, &media);
        layout.viewport_rows = capacity.unwrap_or(0);
        if matches!(params.preset, Preset::Grid | Preset::GridSplit) {
            let metrics = grid_metrics(
                panes.list.w,
                scale,
                params.grid.columns,
                params.grid.aspect,
                font_px,
                params.grid.show_captions,
            );
            if let Some(capacity) = capacity {
                if layout.row_count > capacity && capacity > 0 {
                    layout.scrollbar = Some(grid_scrollbar(
                        panes.list,
                        &metrics,
                        capacity,
                        layout.row_count,
                        layout.scroll,
                        scale,
                        params.rtl,
                    ));
                }
            }
            layout.cells = Some(metrics);
        }
        layout
    }

    /// Rectangle of one absolute row, if it is currently visible. Grid rows
    /// return the cell rectangle (thumbnail plus caption extent); list rows
    /// return the full row band.
    pub fn row_rect(&self, row: usize) -> Option<Rect> {
        if row < self.scroll || row >= self.row_count {
            return None;
        }
        let slot = row - self.scroll;
        if let Some(metrics) = &self.cells {
            if metrics.columns == 0 {
                return None;
            }
            let column = grid_visual_column(metrics.columns, slot % metrics.columns, self.rtl);
            let grid_row = slot / metrics.columns;
            let top = grid_row as f32 * metrics.row_stride;
            if top + metrics.cell_h > self.list.h + 0.5 {
                return None;
            }
            let x = self.list.x + column as f32 * (metrics.cell_w + metrics.cell_gap);
            let y = self.list.y + top;
            Some(Rect::from_xywh(x, y, metrics.cell_w, metrics.row_extent))
        } else {
            if self.row_height <= 0.0 || slot >= self.viewport_rows {
                return None;
            }
            Some(Rect::from_xywh(
                self.list.x,
                self.list.y + slot as f32 * self.row_height,
                self.list.w,
                self.row_height,
            ))
        }
    }
}

/// Test a pointer position (buffer pixels) against the frame layout.
///
/// Priority: menu > scrollbar thumb/track > inspect HUD > inspect canvas >
/// preview metadata > preview > list rows/cells > tabs > input > header >
/// outside.
pub fn hit_test(layout: &FrameLayout, x: f32, y: f32) -> Hit {
    if let Some(menu) = &layout.menu {
        for (index, item) in menu.items.iter().enumerate() {
            if item.contains(x, y) {
                return Hit::Menu(index);
            }
        }
        if menu.rect.contains(x, y) {
            // Clicking a menu background must not fall through to rows.
            return Hit::Outside;
        }
    }
    if let Some(scrollbar) = &layout.scrollbar {
        if let Some(hit) = scrollbar_hit(scrollbar, x, y) {
            return hit;
        }
    }
    if let Some(hud) = &layout.inspect_hud {
        if hud.contains(x, y) {
            return Hit::InspectHud;
        }
    }
    if let Some(canvas) = &layout.inspect_canvas {
        if canvas.contains(x, y) {
            return Hit::InspectCanvas;
        }
    }
    if let Some(meta) = &layout.preview_meta {
        if meta.contains(x, y) {
            return Hit::PreviewMeta;
        }
    }
    if let Some(preview) = &layout.preview {
        if preview.contains(x, y) {
            return Hit::Preview;
        }
    }
    if layout.list.contains(x, y) {
        if let Some(metrics) = &layout.cells {
            return match grid_hit_test(
                layout.list,
                metrics,
                (x, y),
                layout.scroll,
                layout.row_count,
                layout.rtl,
            ) {
                Some(row)
                    if layout.viewport_rows > 0
                        && row.saturating_sub(layout.scroll) < layout.viewport_rows =>
                {
                    Hit::Row(row)
                }
                _ => Hit::Outside,
            };
        }
        if layout.row_height > 0.0 {
            let rel_y = y - layout.list.y;
            let slot = (rel_y / layout.row_height).floor();
            if slot >= 0.0 {
                let slot = slot as usize;
                if slot < layout.viewport_rows {
                    let row = layout.scroll.saturating_add(slot);
                    if row < layout.row_count {
                        return Hit::Row(row);
                    }
                }
            }
        }
        return Hit::Outside;
    }
    for (index, tab) in layout.tabs.iter().enumerate() {
        if tab.contains(x, y) {
            return Hit::Tab(index);
        }
    }
    if layout.input.contains(x, y) {
        return Hit::Input;
    }
    if layout.header.contains(x, y) {
        return Hit::Header;
    }
    Hit::Outside
}

/// Scrollbar pointer test. The drawn strip is thin (2-4 buffer pixels), so
/// the hit area is widened horizontally by twice the strip width for usability.
fn scrollbar_hit(scrollbar: &ScrollbarGeom, x: f32, y: f32) -> Option<Hit> {
    let slop = scrollbar.track.w.max(1.0) * 2.0;
    let x0 = scrollbar.track.x - slop;
    let x1 = scrollbar.track.right() + slop;
    if !(x0..x1).contains(&x) {
        return None;
    }
    if !(scrollbar.track.y..scrollbar.track.bottom()).contains(&y) {
        return None;
    }
    let on_thumb = (scrollbar.thumb.y..scrollbar.thumb.bottom()).contains(&y);
    Some(Hit::Scrollbar {
        track: true,
        thumb: on_thumb,
        draggable: scrollbar.draggable,
    })
}

/// Insets of the split preview pane: image margin and metadata strip height.
pub fn preview_insets(scale: f32, line_height: f32) -> (f32, f32) {
    let margin = (6.0 * scale).max(2.0);
    let metadata_h = (line_height * 1.8).max(margin * 2.0);
    (margin, metadata_h)
}

/// Geometry of the fullscreen inspect view.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InspectGeometry {
    pub margin: f32,
    pub hud_h: f32,
    pub canvas: Rect,
    pub hud: Option<Rect>,
}

/// Compute the inspect canvas and optional HUD rectangles in buffer pixels.
pub fn inspect_geometry(
    buffer_w: f32,
    buffer_h: f32,
    padding: f32,
    scale: f32,
    line_height: f32,
    hud_visible: bool,
) -> InspectGeometry {
    let scale = scale.max(0.1);
    let margin = padding.max(2.0 * scale);
    let hud_h = (line_height * 1.8).max(20.0 * scale);
    let image_w = (buffer_w - margin * 2.0).max(0.0);
    let image_h = (buffer_h - margin * 2.0 - hud_h - margin * 0.5).max(0.0);
    let canvas = Rect::from_xywh(margin, margin, image_w, image_h);
    let hud = if hud_visible {
        let hud_y = buffer_h - margin - hud_h;
        Some(Rect::from_xywh(margin, hud_y, image_w, hud_h))
    } else {
        None
    };
    InspectGeometry {
        margin,
        hud_h,
        canvas,
        hud,
    }
}

fn preview_meta_rect(preview: Rect, scale: f32, line_height: f32) -> Rect {
    let (_, metadata_h) = preview_insets(scale, line_height);
    let strip_y = preview.y + preview.h - metadata_h;
    Rect::from_xywh(
        preview.x + 1.0 * scale,
        strip_y,
        (preview.w - 2.0 * scale).max(0.0),
        (metadata_h - 1.0 * scale).max(0.0),
    )
}

#[allow(clippy::too_many_arguments)]
fn list_scrollbar(
    bw: f32,
    bh: f32,
    scale: f32,
    list_top: f32,
    row_height: f32,
    viewport_rows: usize,
    row_count: usize,
    scroll: usize,
    rtl: bool,
) -> ScrollbarGeom {
    let thumb_w = (2.0 * scale).max(1.0);
    let track_x = if rtl {
        (4.0 * scale).max(2.0) + (scale * 1.5).max(1.0) - thumb_w
    } else {
        bw - (4.0 * scale).max(2.0) - (scale * 1.5).max(1.0)
    };
    let track_y = list_top;
    let track_h = (row_height * viewport_rows as f32)
        .min(bh - list_top)
        .max(0.0);
    let visible_fraction = viewport_rows as f32 / row_count as f32;
    let thumb_h = (track_h * visible_fraction).max(6.0 * scale).min(track_h);
    let max_scroll = row_count.saturating_sub(viewport_rows).max(1) as f32;
    let progress =
        (scroll.min(row_count.saturating_sub(viewport_rows)) as f32 / max_scroll).clamp(0.0, 1.0);
    let thumb_y = track_y + (track_h - thumb_h) * progress;
    ScrollbarGeom {
        track: Rect::from_xywh(track_x, track_y, thumb_w, track_h),
        thumb: Rect::from_xywh(track_x, thumb_y, thumb_w, thumb_h),
        draggable: true,
    }
}

fn grid_scrollbar(
    list: Rect,
    metrics: &GridMetrics,
    capacity: usize,
    row_count: usize,
    scroll: usize,
    scale: f32,
    rtl: bool,
) -> ScrollbarGeom {
    let visible_rows = capacity.checked_div(metrics.columns).unwrap_or(0);
    let track_h = metrics.cell_h * visible_rows as f32;
    let visible_fraction = capacity as f32 / row_count as f32;
    let thumb_h = (track_h * visible_fraction).max(6.0 * scale).min(track_h);
    let max_scroll = row_count.saturating_sub(capacity).max(1) as f32;
    let progress =
        (scroll.min(row_count.saturating_sub(capacity)) as f32 / max_scroll).clamp(0.0, 1.0);
    let thumb_y = list.y + (track_h - thumb_h) * progress;
    let thumb_w = (2.0 * scale).max(1.0);
    let track_x = if rtl {
        list.x
    } else {
        list.x + list.w - thumb_w
    };
    ScrollbarGeom {
        track: Rect::from_xywh(track_x, list.y, thumb_w, track_h),
        thumb: Rect::from_xywh(track_x, thumb_y, thumb_w, thumb_h),
        draggable: true,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Preset;

    const NO_TABS: &[f32] = &[];
    const TABS: &[f32] = &[40.0, 50.0, 60.0];
    const GRID_CELL_W: f32 = 772.0 / 3.0;
    const GRID_ROW_STRIDE: f32 = GRID_CELL_W + 4.0;

    fn assert_rect(actual: Rect, expected: Rect) {
        let close = |a: f32, b: f32| (a - b).abs() <= 0.05;
        assert!(
            close(actual.x, expected.x)
                && close(actual.y, expected.y)
                && close(actual.w, expected.w)
                && close(actual.h, expected.h),
            "expected {expected:?}, got {actual:?}"
        );
    }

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
            tab_widths: NO_TABS,
            menu: None,
            rtl: false,
            mesg_width: None,
            counter_width: None,
            chip_width: None,
        }
    }

    fn grid_params(preset: Preset) -> BuildParams<'static> {
        BuildParams {
            buffer_w: 800.0,
            buffer_h: 800.0,
            scale: 1.0,
            padding: 10.0,
            header_height: 30.0,
            row_height: 30.0,
            font_px: 10.0,
            line_height: 12.0,
            preset,
            grid: GridSpec {
                columns: 3,
                aspect: 1.0,
                show_captions: false,
            },
            inspect: false,
            hud_visible: true,
            viewport_rows: 6,
            row_count: 20,
            scroll: 0,
            prompt_width: None,
            tab_widths: NO_TABS,
            menu: None,
            rtl: false,
            mesg_width: None,
            counter_width: None,
            chip_width: None,
        }
    }

    fn grid_col1_x() -> f32 {
        10.0 + (GRID_CELL_W + 4.0) + 5.0
    }

    fn grid_row1_y() -> f32 {
        41.0 + GRID_ROW_STRIDE + 5.0
    }

    #[test]
    fn rect_half_open_edges() {
        let rect = Rect::from_xywh(10.0, 20.0, 30.0, 40.0);
        assert_eq!(rect.right(), 40.0);
        assert_eq!(rect.bottom(), 60.0);
        assert!(rect.contains(10.0, 20.0));
        assert!(rect.contains(39.5, 59.5));
        assert!(!rect.contains(40.0, 20.0));
        assert!(!rect.contains(10.0, 60.0));
        assert!(!rect.contains(9.9, 20.0));
    }

    #[test]
    fn list_layout_regions_and_rows() {
        let layout = FrameLayout::build(list_params());
        assert_rect(layout.header, Rect::from_xywh(0.0, 0.0, 800.0, 40.0));
        assert_rect(layout.input, Rect::from_xywh(10.0, 10.0, 780.0, 30.0));
        assert_rect(layout.list, Rect::from_xywh(0.0, 40.0, 800.0, 260.0));
        assert_eq!(layout.tabs.len(), 0);
        assert_eq!(layout.viewport_rows, 6);
        assert!(layout.scrollbar.is_some());
        assert_eq!(hit_test(&layout, 5.0, 5.0), Hit::Header);
        assert_eq!(hit_test(&layout, 400.0, 20.0), Hit::Input);
        assert_eq!(hit_test(&layout, 400.0, 39.9), Hit::Input);
        assert_eq!(hit_test(&layout, 100.0, 40.0), Hit::Row(0));
        assert_eq!(hit_test(&layout, 100.0, 69.9), Hit::Row(0));
        assert_eq!(hit_test(&layout, 100.0, 70.0), Hit::Row(1));
        assert_eq!(hit_test(&layout, 100.0, 215.0), Hit::Row(5));
        assert_eq!(hit_test(&layout, 100.0, 220.0), Hit::Outside);
        assert_eq!(hit_test(&layout, 100.0, 299.0), Hit::Outside);
        assert_eq!(hit_test(&layout, 900.0, 100.0), Hit::Outside);
        assert_eq!(hit_test(&layout, 100.0, 300.0), Hit::Outside);
    }

    #[test]
    fn list_scrollbar_thumb_vs_track() {
        let layout = FrameLayout::build(list_params());
        let scrollbar = layout.scrollbar.expect("scrollbar");
        assert_rect(scrollbar.track, Rect::from_xywh(794.5, 40.0, 2.0, 180.0));
        assert_rect(scrollbar.thumb, Rect::from_xywh(794.5, 40.0, 2.0, 54.0));
        assert!(scrollbar.draggable);
        assert_eq!(
            hit_test(&layout, 795.0, 50.0),
            Hit::Scrollbar {
                track: true,
                thumb: true,
                draggable: true,
            }
        );
        assert_eq!(
            hit_test(&layout, 795.0, 150.0),
            Hit::Scrollbar {
                track: true,
                thumb: false,
                draggable: true,
            }
        );
        // Just left of the widened hit strip the click falls through to the row.
        assert_eq!(hit_test(&layout, 788.0, 50.0), Hit::Row(0));
        // Below the scrollbar track there is no row band either.
        assert_eq!(hit_test(&layout, 795.0, 250.0), Hit::Outside);
    }

    #[test]
    fn list_scroll_offset_maps_to_absolute_rows() {
        let mut params = list_params();
        params.scroll = 5;
        let layout = FrameLayout::build(params);
        assert_eq!(hit_test(&layout, 100.0, 45.0), Hit::Row(5));
        assert_eq!(hit_test(&layout, 100.0, 215.0), Hit::Row(10));
        let scrollbar = layout.scrollbar.expect("scrollbar");
        assert!((scrollbar.thumb.y - 85.0).abs() < 0.05);
        assert_eq!(
            hit_test(&layout, 795.0, 90.0),
            Hit::Scrollbar {
                track: true,
                thumb: true,
                draggable: true,
            }
        );
        assert_eq!(
            hit_test(&layout, 795.0, 50.0),
            Hit::Scrollbar {
                track: true,
                thumb: false,
                draggable: true,
            }
        );
    }

    #[test]
    fn scale_two_geometry() {
        let mut params = list_params();
        params.buffer_w = 1600.0;
        params.buffer_h = 600.0;
        params.scale = 2.0;
        params.padding = 20.0;
        params.header_height = 60.0;
        params.row_height = 60.0;
        params.font_px = 20.0;
        params.line_height = 24.0;
        let layout = FrameLayout::build(params);
        assert_rect(layout.list, Rect::from_xywh(0.0, 80.0, 1600.0, 520.0));
        assert_eq!(hit_test(&layout, 300.0, 110.0), Hit::Row(0));
        assert_eq!(hit_test(&layout, 300.0, 140.0), Hit::Row(1));
        assert_eq!(hit_test(&layout, 300.0, 390.0), Hit::Row(5));
        assert_eq!(hit_test(&layout, 300.0, 440.0), Hit::Outside);
        let scrollbar = layout.scrollbar.expect("scrollbar");
        assert_rect(scrollbar.track, Rect::from_xywh(1589.0, 80.0, 4.0, 360.0));
        assert!((scrollbar.thumb.h - 108.0).abs() < 0.05);
        assert_eq!(
            hit_test(&layout, 1591.0, 100.0),
            Hit::Scrollbar {
                track: true,
                thumb: true,
                draggable: true,
            }
        );
    }

    #[test]
    fn tabs_map_individually_and_hide_when_empty() {
        let mut params = list_params();
        params.tab_widths = TABS;
        let layout = FrameLayout::build(params);
        assert_eq!(layout.tabs.len(), 3);
        assert_rect(layout.tabs[0], Rect::from_xywh(628.0, 10.0, 40.0, 30.0));
        assert_rect(layout.tabs[1], Rect::from_xywh(674.0, 10.0, 50.0, 30.0));
        assert_rect(layout.tabs[2], Rect::from_xywh(730.0, 10.0, 60.0, 30.0));
        assert_eq!(hit_test(&layout, 640.0, 20.0), Hit::Tab(0));
        assert_eq!(hit_test(&layout, 695.0, 20.0), Hit::Tab(1));
        assert_eq!(hit_test(&layout, 760.0, 20.0), Hit::Tab(2));
        assert_eq!(hit_test(&layout, 300.0, 20.0), Hit::Input);
        assert_eq!(hit_test(&layout, 5.0, 5.0), Hit::Header);

        let hidden = FrameLayout::build(list_params());
        assert!(hidden.tabs.is_empty());
        assert_eq!(hit_test(&hidden, 760.0, 20.0), Hit::Input);
    }

    #[test]
    fn grid_cells_gaps_and_clipped_rows() {
        let layout = FrameLayout::build(grid_params(Preset::Grid));
        let metrics = layout.cells.expect("grid metrics");
        assert_eq!(metrics.columns, 3);
        assert!((metrics.cell_w - GRID_CELL_W).abs() < 0.01);
        assert!((metrics.cell_h - GRID_CELL_W).abs() < 0.01);
        assert_eq!(metrics.cell_gap, 4.0);
        assert_rect(layout.list, Rect::from_xywh(10.0, 41.0, 780.0, 749.0));
        assert_eq!(layout.viewport_rows, 6);
        assert_eq!(hit_test(&layout, 20.0, 51.0), Hit::Row(0));
        let col2_x = 10.0 + 2.0 * (GRID_CELL_W + 4.0) + 5.0;
        assert_eq!(hit_test(&layout, col2_x, 51.0), Hit::Row(2));
        assert_eq!(hit_test(&layout, grid_col1_x(), grid_row1_y()), Hit::Row(4));
        // Horizontal gap between cells.
        assert_eq!(
            hit_test(&layout, 10.0 + GRID_CELL_W + 1.0, 51.0),
            Hit::Outside
        );
        // Vertical gap between grid rows.
        assert_eq!(
            hit_test(&layout, 20.0, 41.0 + GRID_CELL_W + 1.0),
            Hit::Outside
        );
        // Third grid row is clipped by the bottom edge: its top is inside the
        // list rectangle, but the thumbnail bottom extends past the edge.
        let list_bottom = layout.list.bottom();
        let third_row_top = layout.list.y + 2.0 * GRID_ROW_STRIDE;
        let row2_y = third_row_top + 5.0;
        assert!(third_row_top < list_bottom);
        assert!(third_row_top + GRID_CELL_W > list_bottom + 0.5);
        assert_eq!(hit_test(&layout, 20.0, row2_y), Hit::Outside);
    }

    #[test]
    fn grid_scroll_maps_slots_to_absolute_rows() {
        let mut params = grid_params(Preset::Grid);
        params.scroll = 5;
        let layout = FrameLayout::build(params);
        assert_eq!(hit_test(&layout, 20.0, 51.0), Hit::Row(5));
        assert_eq!(hit_test(&layout, grid_col1_x(), grid_row1_y()), Hit::Row(9));
        let scrollbar = layout.scrollbar.expect("scrollbar");
        let expected_thumb_y = 41.0 + (2.0 * GRID_CELL_W - 154.4) * (5.0 / 14.0);
        assert!((scrollbar.thumb.y - expected_thumb_y).abs() < 0.05);
        assert_eq!(
            hit_test(&layout, 789.0, 200.0),
            Hit::Scrollbar {
                track: true,
                thumb: true,
                draggable: true,
            }
        );
        assert_eq!(
            hit_test(&layout, 789.0, 500.0),
            Hit::Scrollbar {
                track: true,
                thumb: false,
                draggable: true,
            }
        );
    }

    #[test]
    fn grid_tail_and_capacity_limits() {
        let mut params = grid_params(Preset::Grid);
        params.scroll = 5;
        params.row_count = 7;
        let layout = FrameLayout::build(params);
        assert_eq!(hit_test(&layout, 20.0, 51.0), Hit::Row(5));
        // The second grid row maps past the filtered row count.
        assert_eq!(hit_test(&layout, 20.0, grid_row1_y()), Hit::Outside);
        // The third column of the first grid row is also past the tail.
        let col2_x = 10.0 + 2.0 * (GRID_CELL_W + 4.0) + 5.0;
        assert_eq!(hit_test(&layout, col2_x, 51.0), Hit::Outside);
    }

    #[test]
    fn grid_hits_outside_viewport_capacity_are_ignored() {
        let layout = FrameLayout {
            list: Rect::from_xywh(0.0, 0.0, 100.0, 200.0),
            cells: Some(GridMetrics {
                columns: 1,
                cell_w: 96.0,
                cell_h: 96.0,
                cell_gap: 4.0,
                row_extent: 96.0,
                row_stride: 100.0,
            }),
            viewport_rows: 1,
            row_count: 5,
            ..FrameLayout::default()
        };
        assert_eq!(hit_test(&layout, 10.0, 10.0), Hit::Row(0));
        // The second grid row fits inside the list rectangle but is beyond the
        // viewport capacity, so nothing is drawn there and nothing is hit.
        assert_eq!(hit_test(&layout, 10.0, 110.0), Hit::Outside);
    }

    #[test]
    fn list_split_preview_does_not_fall_through_to_rows() {
        let layout = FrameLayout::build(grid_params(Preset::ListSplit));
        assert!(layout.cells.is_none());
        assert!(layout.scrollbar.is_none());
        assert!(layout.preview.is_some());
        assert!(layout.preview_meta.is_some());
        assert_eq!(layout.viewport_rows, 24);
        assert_rect(layout.list, Rect::from_xywh(10.0, 41.0, 444.9, 749.0));
        let preview = layout.preview.expect("preview");
        assert!((preview.x - 462.4).abs() < 0.05);
        assert!((preview.w - 327.6).abs() < 0.05);
        // Rows live only inside the list pane.
        assert_eq!(hit_test(&layout, 20.0, 45.0), Hit::Row(0));
        assert_eq!(hit_test(&layout, 20.0, 65.0), Hit::Row(0));
        assert_eq!(hit_test(&layout, 20.0, 71.0), Hit::Row(1));
        // The preview pane reports Preview, never Row.
        assert_eq!(hit_test(&layout, 470.0, 400.0), Hit::Preview);
        // Metadata strip has priority over Preview.
        let meta = layout.preview_meta.expect("preview meta");
        assert_eq!(
            hit_test(&layout, meta.x + 10.0, meta.y + 5.0),
            Hit::PreviewMeta
        );
        // Gap between the list and preview panes is Outside.
        assert_eq!(hit_test(&layout, 458.0, 400.0), Hit::Outside);
    }

    #[test]
    fn grid_split_preview_and_scrollbar_priority() {
        let layout = FrameLayout::build(grid_params(Preset::GridSplit));
        let metrics = layout.cells.expect("grid metrics");
        assert_eq!(metrics.columns, 3);
        let preview = layout.preview.expect("preview");
        assert!((preview.x - 462.4).abs() < 0.05);
        // Cell clicks in the list pane still select rows.
        assert_eq!(hit_test(&layout, 20.0, 51.0), Hit::Row(0));
        // Clicking the preview pane returns Preview, not a row behind it.
        assert_eq!(hit_test(&layout, 470.0, 200.0), Hit::Preview);
        let meta = layout.preview_meta.expect("preview meta");
        assert_eq!(
            hit_test(&layout, meta.x + 5.0, meta.y + 5.0),
            Hit::PreviewMeta
        );
        let scrollbar = layout.scrollbar.expect("scrollbar");
        assert_eq!(
            hit_test(&layout, scrollbar.track.x + 1.0, scrollbar.thumb.y + 2.0),
            Hit::Scrollbar {
                track: true,
                thumb: true,
                draggable: true,
            }
        );
    }

    #[test]
    fn inspect_regions() {
        let mut params = grid_params(Preset::Grid);
        params.inspect = true;
        let layout = FrameLayout::build(params.clone());
        let canvas = layout.inspect_canvas.expect("canvas");
        let hud = layout.inspect_hud.expect("hud");
        assert_rect(canvas, Rect::from_xywh(10.0, 10.0, 780.0, 753.4));
        assert_rect(hud, Rect::from_xywh(10.0, 768.4, 780.0, 21.6));
        assert!(layout.list.w == 0.0 && layout.tabs.is_empty());
        assert_eq!(hit_test(&layout, 400.0, 400.0), Hit::InspectCanvas);
        assert_eq!(hit_test(&layout, 400.0, 775.0), Hit::InspectHud);
        assert_eq!(hit_test(&layout, 5.0, 5.0), Hit::Outside);
        assert_eq!(hit_test(&layout, 400.0, 5.0), Hit::Outside);

        params.hud_visible = false;
        let hidden = FrameLayout::build(params);
        assert!(hidden.inspect_hud.is_none());
        assert_eq!(hit_test(&hidden, 400.0, 775.0), Hit::Outside);
        assert_eq!(hit_test(&hidden, 400.0, 400.0), Hit::InspectCanvas);
    }

    #[test]
    fn menu_items_and_background_priority() {
        let mut params = list_params();
        params.menu = Some(MenuLayout {
            rect: Rect::from_xywh(300.0, 100.0, 120.0, 100.0),
            items: vec![
                Rect::from_xywh(300.0, 100.0, 120.0, 30.0),
                Rect::from_xywh(300.0, 130.0, 120.0, 30.0),
                Rect::from_xywh(300.0, 160.0, 120.0, 30.0),
            ],
        });
        let layout = FrameLayout::build(params.clone());
        assert_eq!(hit_test(&layout, 350.0, 115.0), Hit::Menu(0));
        assert_eq!(hit_test(&layout, 350.0, 145.0), Hit::Menu(1));
        assert_eq!(hit_test(&layout, 350.0, 175.0), Hit::Menu(2));
        // The menu background swallows the click instead of selecting the row behind it.
        assert_eq!(hit_test(&layout, 305.0, 195.0), Hit::Outside);

        params.menu = Some(MenuLayout {
            rect: Rect::from_xywh(760.0, 50.0, 40.0, 60.0),
            items: vec![Rect::from_xywh(760.0, 50.0, 40.0, 60.0)],
        });
        let layout = FrameLayout::build(params);
        // The menu wins over the scrollbar thumb and list row underneath.
        assert_eq!(hit_test(&layout, 795.0, 60.0), Hit::Menu(0));
    }

    #[test]
    fn menu_layout_build_places_items_inside_bounds() {
        let bounds = Rect::from_xywh(10.0, 10.0, 780.0, 753.4);
        let widths = [60.0, 120.0, 30.0];
        let menu = MenuLayout::build(Some((200.0, 150.0)), bounds, &widths, 12.0, 1.0);
        // Width = max label + 2*pad-x = 120 + 20 = 140 (> min 120).
        // Item height = max(line_height + 2*4, 22) = max(20, 22) = 22.
        assert_rect(
            menu.rect,
            Rect::from_xywh(200.0, 150.0, 140.0, 3.0 * 22.0 + 8.0),
        );
        assert_eq!(menu.items.len(), 3);
        for (index, item) in menu.items.iter().enumerate() {
            assert_rect(
                *item,
                Rect::from_xywh(204.0, 154.0 + index as f32 * 22.0, 132.0, 22.0),
            );
            assert!(menu.rect.contains(item.x, item.y));
            assert!(menu
                .rect
                .contains(item.right() - 0.01, item.bottom() - 0.01));
        }
        // Non-overlapping and ordered.
        for pair in menu.items.windows(2) {
            assert!(pair[0].bottom() <= pair[1].y);
        }
        // Narrow labels still get the minimum width.
        let narrow = MenuLayout::build(Some((200.0, 150.0)), bounds, &[10.0], 12.0, 1.0);
        assert_eq!(narrow.rect.w, 120.0);
    }

    #[test]
    fn menu_layout_build_flips_and_clamps_at_edges() {
        let bounds = Rect::from_xywh(10.0, 10.0, 780.0, 600.0);
        let widths = [60.0, 60.0, 60.0];
        let menu = MenuLayout::build(Some((700.0, 590.0)), bounds, &widths, 12.0, 1.0);
        // Minimum width 120 at x=700 flips left to x=580; 74 tall at y=590
        // overflows the bottom (610) and flips up to y=516; both stay inside.
        assert_rect(menu.rect, Rect::from_xywh(580.0, 516.0, 120.0, 74.0));
        assert!(menu.rect.right() <= bounds.right());
        assert!(menu.rect.bottom() <= bounds.bottom());
        // Extreme anchors are clamped inside the bounds.
        let clamped = MenuLayout::build(Some((-50.0, -50.0)), bounds, &widths, 12.0, 1.0);
        assert_rect(clamped.rect, Rect::from_xywh(10.0, 10.0, 120.0, 74.0));
        let clamped2 = MenuLayout::build(Some((900.0, 700.0)), bounds, &widths, 12.0, 1.0);
        assert!(clamped2.rect.right() <= bounds.right());
        assert!(clamped2.rect.bottom() <= bounds.bottom());
        assert!(clamped2.rect.x >= bounds.x && clamped2.rect.y >= bounds.y);
    }

    #[test]
    fn menu_layout_build_centres_without_anchor_and_scales() {
        let bounds = Rect::from_xywh(10.0, 10.0, 780.0, 600.0);
        let widths = [60.0, 60.0];
        let menu = MenuLayout::build(None, bounds, &widths, 12.0, 1.0);
        let w = 120.0_f32;
        let h = 2.0 * 22.0 + 8.0;
        assert_rect(
            menu.rect,
            Rect::from_xywh(
                bounds.x + (bounds.w - w) / 2.0,
                bounds.y + (bounds.h - h) / 2.0,
                w,
                h,
            ),
        );
        // At 2x scale every metric doubles.
        let scaled = MenuLayout::build(Some((100.0, 100.0)), bounds, &[120.0], 24.0, 2.0);
        // item_h = max(24 + 2*8, 44) = 44; width = max(120 + 40, 240) = 240.
        assert_eq!(scaled.rect.w, 240.0);
        assert_eq!(scaled.rect.h, 44.0 + 16.0);
        assert_eq!(scaled.items[0].w, 240.0 - 16.0);
        assert_eq!(scaled.items[0].h, 44.0);
    }

    #[test]
    fn inspect_helpers_fit_and_clamp() {
        assert_eq!(fit_size((800.0, 600.0), (400.0, 400.0)), (400.0, 300.0));
        assert_eq!(fit_size((600.0, 800.0), (400.0, 400.0)), (300.0, 400.0));
        assert_eq!(fit_size((0.0, 10.0), (400.0, 400.0)), (0.0, 0.0));
        assert_eq!(clamp_inspect_zoom(0.5), 1.0);
        assert_eq!(clamp_inspect_zoom(9.0), 8.0);
        assert_eq!(clamp_inspect_zoom(f32::NAN), 1.0);
        // 2x on a 400x300 fit inside a 400x400 canvas: x spans 800 vs 400 -> pan x
        // in [-200, 200]; y spans 600 vs 400 -> pan y in [-100, 100].
        let fit = (400.0, 300.0);
        let canvas = (400.0, 400.0);
        assert_eq!(
            clamp_inspect_pan((300.0, -200.0), 2.0, fit, canvas),
            (200.0, -100.0)
        );
        assert_eq!(clamp_inspect_pan((0.0, 0.0), 1.0, fit, canvas), (0.0, 0.0));
        // Axis smaller than canvas stays centred.
        assert_eq!(clamp_inspect_pan((50.0, 0.0), 1.0, fit, canvas), (0.0, 0.0));
        assert_eq!(
            clamp_inspect_pan((f32::NAN, 10.0), 2.0, fit, canvas),
            (0.0, 10.0)
        );
    }

    #[test]
    fn inspect_zoom_keeps_anchor_and_resets_at_fit() {
        let fit = (400.0, 300.0);
        let canvas = (400.0, 400.0);
        // Anchor relative to canvas centre (e.g. 100 px right, 50 px up).
        let anchor = (100.0, -50.0);
        let (zoom, pan) = zoom_inspect_at(1.0, (0.0, 0.0), 2.0, anchor, fit, canvas);
        assert_eq!(zoom, 2.0);
        // Image point under anchor: (anchor - pan)/zoom stays (50, -25).
        // Zooming in at a point right of centre shifts the image left.
        assert!((pan.0 + 100.0).abs() < 1e-4);
        assert!((pan.1 - 50.0).abs() < 1e-4);
        let before = ((anchor.0 - pan.0) / zoom, (anchor.1 - pan.1) / zoom);
        let (zoom2, pan2) = zoom_inspect_at(zoom, pan, 3.0, anchor, fit, canvas);
        let after = ((anchor.0 - pan2.0) / zoom2, (anchor.1 - pan2.1) / zoom2);
        assert!((before.0 - after.0).abs() < 1e-4);
        assert!((before.1 - after.1).abs() < 1e-4);
        // Zooming at the canvas centre leaves the pan untouched.
        let (zoom3, pan3) = zoom_inspect_at(1.0, (0.0, 0.0), 2.0, (0.0, 0.0), fit, canvas);
        assert_eq!((zoom3, pan3), (2.0, (0.0, 0.0)));
        // Cap at 8x.
        let (capped, _) = zoom_inspect_at(7.0, (0.0, 0.0), 100.0, (0.0, 0.0), fit, canvas);
        assert_eq!(capped, 8.0);
        // Returning to fit resets the pan.
        let (reset_zoom, reset_pan) =
            zoom_inspect_at(2.0, (120.0, -40.0), 1.0, anchor, fit, canvas);
        assert_eq!((reset_zoom, reset_pan), (1.0, (0.0, 0.0)));
    }

    #[test]
    fn inspect_image_rect_matches_fit_and_zoom() {
        let canvas = Rect::from_xywh(10.0, 10.0, 400.0, 400.0);
        let fit = (400.0, 300.0);
        // At fit the rect is the centred image inside the canvas.
        let fitted = inspect_image_rect(canvas, fit, 1.0, (0.0, 0.0));
        assert_rect(fitted, Rect::from_xywh(10.0, 60.0, 400.0, 300.0));
        // At 2x with pan (20, -10): size doubles, centre shifts by pan.
        let zoomed = inspect_image_rect(canvas, fit, 2.0, (20.0, -10.0));
        assert_rect(
            zoomed,
            Rect::from_xywh(
                10.0 + 200.0 + 20.0 - 400.0,
                10.0 + 200.0 - 10.0 - 300.0,
                800.0,
                600.0,
            ),
        );
        // Zoom is clamped inside the helper.
        let capped = inspect_image_rect(canvas, fit, 100.0, (0.0, 0.0));
        assert_eq!((capped.w, capped.h), (3200.0, 2400.0));
    }

    #[test]
    fn row_rect_maps_list_and_grid_rows() {
        let list = FrameLayout::build(list_params());
        assert_rect(
            list.row_rect(0).expect("row 0"),
            Rect::from_xywh(0.0, 40.0, 800.0, 30.0),
        );
        assert_rect(
            list.row_rect(5).expect("row 5"),
            Rect::from_xywh(0.0, 190.0, 800.0, 30.0),
        );
        assert_eq!(list.row_rect(6), None);
        assert_eq!(list.row_rect(19), None);

        let mut params = grid_params(Preset::Grid);
        params.scroll = 5;
        let grid = FrameLayout::build(params);
        assert_rect(
            grid.row_rect(5).expect("grid slot 0"),
            Rect::from_xywh(10.0, 41.0, GRID_CELL_W, GRID_CELL_W),
        );
        assert_rect(
            grid.row_rect(9).expect("grid slot 4"),
            Rect::from_xywh(
                10.0 + (GRID_CELL_W + 4.0),
                41.0 + GRID_ROW_STRIDE,
                GRID_CELL_W,
                GRID_CELL_W,
            ),
        );
        assert_eq!(grid.row_rect(4), None);
    }

    #[test]
    fn media_helpers_match_layout_build() {
        let media = MediaParams {
            buffer_w: 800.0,
            buffer_h: 800.0,
            padding: 10.0,
            header_height: 30.0,
            scale: 1.0,
            row_height: 30.0,
            font_px: 10.0,
            grid: GridSpec {
                columns: 3,
                aspect: 1.0,
                show_captions: false,
            },
            rtl: false,
        };
        assert_eq!(media_visible_capacity(Preset::Grid, &media), Some(6));
        assert_eq!(media_grid_columns(Preset::Grid, &media), Some(3));
        assert_eq!(
            media_pointer_row(Preset::Grid, &media, 20.0, 51.0, 0, 20),
            Some(0)
        );
        assert_eq!(
            media_pointer_row(Preset::Grid, &media, 20.0, 51.0, 5, 20),
            Some(5)
        );
        assert_eq!(
            media_pointer_row(Preset::List, &media, 20.0, 51.0, 0, 20),
            None
        );
        assert_eq!(media_visible_capacity(Preset::List, &media), None);
    }

    fn rtl_list_params() -> BuildParams<'static> {
        let mut params = list_params();
        params.rtl = true;
        params.tab_widths = TABS;
        params.prompt_width = Some(80.0);
        params
    }

    #[test]
    fn rtl_grid_row_rect_mirrors_columns_and_pointer_matches() {
        for &scale in &[1.0f32, 2.0] {
            let mut params = grid_params(Preset::Grid);
            params.buffer_w = 800.0 * scale;
            params.buffer_h = 800.0 * scale;
            params.scale = scale;
            params.rtl = true;
            let layout = FrameLayout::build(params);
            let metrics = layout.cells.expect("grid metrics");
            // At scale 2 the grid is still 3 columns but cells are wider, so
            // the layout width changes; derive the expected cell rects from
            // the same metrics and assert the mirror of slot 0 vs column 2.
            let cell_w = metrics.cell_w;
            let gap = metrics.cell_gap;
            let stride = cell_w + gap;
            let col0 = layout.list.x + 2.0 * stride;
            let col2 = layout.list.x;
            let rect0 = layout.row_rect(0).expect("slot 0");
            assert!((rect0.x - col0).abs() < 0.01, "slot 0 x {}", rect0.x);
            assert!((rect0.w - cell_w).abs() < 0.01);
            // Slot 2 (third logical column) lands in the leftmost column.
            let rect2 = layout.row_rect(2).expect("slot 2");
            assert!((rect2.x - col2).abs() < 0.01, "slot 2 x {}", rect2.x);
            // Hit at the centre of each rendered cell returns the logical slot.
            for slot in 0..3usize {
                let rect = layout.row_rect(slot).expect("cell");
                let hit = hit_test(&layout, rect.x + rect.w * 0.5, rect.y + rect.h * 0.5);
                assert_eq!(hit, Hit::Row(slot), "slot {slot} at scale {scale}");
            }
            // media_pointer_row mirrors identically.
            let media = MediaParams {
                buffer_w: 800.0 * scale,
                buffer_h: 800.0 * scale,
                padding: 10.0 * scale,
                header_height: 30.0 * scale,
                scale,
                row_height: 30.0 * scale,
                font_px: 10.0 * scale,
                grid: GridSpec {
                    columns: metrics.columns,
                    aspect: 1.0,
                    show_captions: false,
                },
                rtl: true,
            };
            let panes = pane_layout(Preset::Grid, &media);
            let rect = layout.row_rect(0).expect("slot 0");
            let px = (rect.x + rect.w * 0.5) as f64 / scale as f64;
            let py = (rect.y + rect.h * 0.5) as f64 / scale as f64;
            assert_eq!(
                media_pointer_row(Preset::Grid, &media, px, py, 0, 20),
                Some(0)
            );
            assert!(panes.list.x >= panes.content.x);
            // Neighbouring renderer and hit-test agree for the whole first row.
            for slot in 0..metrics.columns {
                let rect = layout.row_rect(slot).expect("cell");
                assert!(
                    layout.list.contains(rect.x, rect.y),
                    "slot {slot} rect inside list"
                );
                let _ = rect;
            }
        }
    }

    #[test]
    fn rtl_list_header_mirrors_input_prompt_and_tabs() {
        let layout = FrameLayout::build(rtl_list_params());
        assert_eq!(layout.tabs.len(), 3);
        // Tabs pack leftwards from the right edge of the tab strip, so the
        // last tab ends up nearest the left pad and tab 0 nearest the input.
        assert_rect(layout.tabs[0], Rect::from_xywh(132.0, 10.0, 40.0, 30.0));
        assert_rect(layout.tabs[1], Rect::from_xywh(76.0, 10.0, 50.0, 30.0));
        assert_rect(layout.tabs[2], Rect::from_xywh(10.0, 10.0, 60.0, 30.0));
        // Input ends to the left of the prompt, which ends at bw - pad.
        let input = layout.input;
        assert!(
            (input.right() - (800.0 - 10.0 - 80.0 - 4.5)).abs() < 0.01,
            "{:?}",
            input
        );
        assert!((input.x - (10.0 + 162.0 + 6.0)).abs() < 0.01, "{:?}", input);
        // Hit-testing agrees with the mirrored boxes.
        assert_eq!(hit_test(&layout, 150.0, 20.0), Hit::Tab(0));
        assert_eq!(hit_test(&layout, 100.0, 20.0), Hit::Tab(1));
        assert_eq!(hit_test(&layout, 40.0, 20.0), Hit::Tab(2));
        assert_eq!(hit_test(&layout, 400.0, 20.0), Hit::Input);
        assert_eq!(hit_test(&layout, 790.0, 20.0), Hit::Header);

        // A wide prompt hides the tabs in RTL just as it does in LTR.
        let mut hide = list_params();
        hide.rtl = true;
        hide.tab_widths = TABS;
        hide.prompt_width = Some(400.0);
        let hidden = FrameLayout::build(hide);
        assert!(hidden.tabs.is_empty());
        assert_eq!(hit_test(&hidden, 20.0, 20.0), Hit::Input);
        assert_eq!(hit_test(&hidden, 300.0, 20.0), Hit::Input);
        assert_eq!(hit_test(&hidden, 400.0, 20.0), Hit::Header);
        // Prompt region is header, not input.
        let mut wide = list_params();
        wide.rtl = true;
        wide.prompt_width = Some(200.0);
        let wide_layout = FrameLayout::build(wide);
        assert_eq!(hit_test(&wide_layout, 500.0, 20.0), Hit::Input);
        assert_eq!(hit_test(&wide_layout, 700.0, 20.0), Hit::Header);
        assert_eq!(hit_test(&wide_layout, 790.0, 20.0), Hit::Header);
    }

    #[test]
    fn rtl_list_scrollbar_sits_on_the_left() {
        let layout = FrameLayout::build(rtl_list_params());
        let scrollbar = layout.scrollbar.expect("scrollbar");
        // Thumb width 2, track at left with the mirrored strip margin.
        assert!(
            (scrollbar.track.x - 3.5).abs() < 0.01,
            "{:?}",
            scrollbar.track
        );
        assert!((scrollbar.track.w - 2.0).abs() < 0.01);
        assert_eq!(
            hit_test(&layout, 4.5, 50.0),
            Hit::Scrollbar {
                track: true,
                thumb: true,
                draggable: true,
            }
        );
        // The widened hit strip now sits on the left; the right edge is a row.
        assert_eq!(hit_test(&layout, 788.0, 50.0), Hit::Row(0));
        assert_eq!(hit_test(&layout, 600.0, 50.0), Hit::Row(0));
    }

    #[test]
    fn rtl_split_panes_put_preview_left_and_list_right() {
        let mut params = grid_params(Preset::GridSplit);
        params.rtl = true;
        let layout = FrameLayout::build(params);
        let preview = layout.preview.expect("preview");
        assert!(preview.x < layout.list.x, "preview left of list");
        // Preview hugs the content left edge and list hugs the right edge.
        let right_margin = 800.0 - (layout.list.x + layout.list.w);
        assert!((preview.x - 10.0).abs() < 0.01, "{:?}", preview);
        assert!((right_margin - 10.0).abs() < 0.01, "{:?}", layout.list);
        // Frame-level hit testing returns the preview pane on the left.
        let centre = (preview.x + preview.w * 0.5, preview.y + preview.h * 0.5);
        assert_eq!(hit_test(&layout, centre.0, centre.1), Hit::Preview);
        let cell = layout.row_rect(0).expect("first cell");
        let list_centre = (cell.x + cell.w * 0.5, cell.y + cell.h * 0.5);
        assert_eq!(hit_test(&layout, list_centre.0, list_centre.1), Hit::Row(0));
        // No split list/grid: list uses the full content width.
        let mut plain = grid_params(Preset::Grid);
        plain.rtl = true;
        let plain_layout = FrameLayout::build(plain);
        assert!(plain_layout.preview.is_none());
    }

    fn header_params() -> BuildParams<'static> {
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
            prompt_width: Some(60.0),
            tab_widths: &[40.0, 50.0],
            menu: None,
            rtl: false,
            mesg_width: None,
            counter_width: None,
            chip_width: None,
        }
    }

    fn close_f32(a: f32, b: f32) -> bool {
        (a - b).abs() <= 0.05
    }

    #[test]
    fn header_mesg_counter_chip_geometry_ltr() {
        let baseline = FrameLayout::build(header_params());
        let mut params = header_params();
        params.mesg_width = Some(80.0);
        params.counter_width = Some(40.0);
        params.chip_width = Some(50.0);
        let layout = FrameLayout::build(params);
        // Header box and list start are unchanged.
        assert_rect(layout.header, Rect::from_xywh(0.0, 0.0, 800.0, 40.0));
        assert!(close_f32(layout.list.y, 40.0));
        // Leading: prompt (60) + gap (4.5) + chip (50) + gap (4.5) = 129.
        assert_rect(
            layout.scope_chip.unwrap(),
            Rect::from_xywh(74.5, 10.0, 50.0, 30.0),
        );
        assert!(close_f32(layout.input.x, 129.0), "{:?}", layout.input);
        // Tabs sit at the same x as without mesg/counter/chip.
        assert_eq!(layout.tabs.len(), baseline.tabs.len());
        assert!(close_f32(layout.tabs[0].x, baseline.tabs[0].x));
        assert!(close_f32(layout.tabs[1].x, baseline.tabs[1].x));
        // Trailing: tabs | counter | mesg | input.
        let mesg = layout.mesg.unwrap();
        let counter = layout.counter.unwrap();
        assert_rect(counter, Rect::from_xywh(648.0, 10.0, 40.0, 30.0));
        assert_rect(mesg, Rect::from_xywh(562.0, 10.0, 80.0, 30.0));
        assert!(close_f32(mesg.right(), 642.0));
        assert!(close_f32(counter.right(), 688.0));
        assert!(mesg.right() <= counter.x - 4.0);
        assert!(counter.right() <= layout.tabs[0].x - 4.0);
        assert!(layout.input.right() <= mesg.x - 4.0);
        assert!(close_f32(layout.input.right(), 556.0));
        // Rows are unchanged by the extra header boxes.
        assert_eq!(layout.row_rect(0), baseline.row_rect(0));
        assert_eq!(layout.row_rect(5), baseline.row_rect(5));
        // Hits on chip/mesg/counter are non-interactive header hits.
        for (x, y) in [
            (99.5, 25.0),
            (mesg.x + mesg.w * 0.5, 25.0),
            (counter.x + counter.w * 0.5, 25.0),
        ] {
            assert_eq!(hit_test(&layout, x, y), Hit::Header, "at {x},{y}");
        }
        // The input box between chip and mesg still hits as input.
        assert_eq!(hit_test(&layout, 300.0, 25.0), Hit::Input);
    }

    #[test]
    fn header_without_tabs_places_counter_then_mesg_at_trailing_edge() {
        let mut params = header_params();
        params.prompt_width = None;
        params.tab_widths = NO_TABS;
        params.mesg_width = Some(80.0);
        params.counter_width = Some(40.0);
        let layout = FrameLayout::build(params);
        assert!(layout.tabs.is_empty());
        let mesg = layout.mesg.unwrap();
        let counter = layout.counter.unwrap();
        assert!(close_f32(counter.right(), 790.0));
        assert!(close_f32(mesg.right(), 744.0));
        assert!(close_f32(mesg.right(), counter.x - 6.0));
        assert!(close_f32(layout.input.right(), mesg.x - 6.0));

        // Counter off: mesg hugs the trailing edge.
        let mut params = header_params();
        params.prompt_width = None;
        params.tab_widths = NO_TABS;
        params.mesg_width = Some(80.0);
        let layout = FrameLayout::build(params);
        assert!(layout.counter.is_none());
        let mesg = layout.mesg.unwrap();
        assert!(close_f32(mesg.right(), 790.0));
        assert!(close_f32(layout.input.right(), mesg.x - 6.0));

        // Mesg off: counter hugs the trailing edge.
        let mut params = header_params();
        params.prompt_width = None;
        params.tab_widths = NO_TABS;
        params.counter_width = Some(40.0);
        let layout = FrameLayout::build(params);
        assert!(layout.mesg.is_none());
        let counter = layout.counter.unwrap();
        assert!(close_f32(counter.right(), 790.0));
        assert!(close_f32(layout.input.right(), counter.x - 6.0));
    }

    #[test]
    fn header_narrow_mesg_truncates_or_omits_deterministically() {
        let mut params = header_params();
        params.buffer_w = 120.0;
        params.prompt_width = Some(40.0);
        params.tab_widths = &[20.0, 20.0];
        params.chip_width = Some(30.0);
        params.mesg_width = Some(80.0);
        params.counter_width = Some(40.0);
        let layout = FrameLayout::build(params);
        assert!(layout.tabs.is_empty());
        let chip = layout.scope_chip.unwrap();
        assert!(close_f32(chip.x, 54.5));
        assert!(close_f32(layout.input.x, 89.0));
        // Counter would cross the input start, so it is omitted.
        assert!(layout.counter.is_none());
        // Mesg is truncated to the space left before the input.
        let mesg = layout.mesg.unwrap();
        assert!(close_f32(mesg.w, 15.0));
        assert!(close_f32(mesg.x, 95.0));
        assert!(layout.input.w >= 0.0);
        assert!(layout.input.right() >= layout.input.x);
        for rect in [layout.header, layout.input, chip, mesg] {
            assert!(rect.w >= 0.0 && rect.h >= 0.0, "{rect:?}");
        }
        assert_eq!(hit_test(&layout, 90.0, 25.0), Hit::Header);

        // Even narrower: mesg omitted, input collapses to zero width.
        let mut params = header_params();
        params.buffer_w = 70.0;
        params.prompt_width = Some(40.0);
        params.tab_widths = NO_TABS;
        params.mesg_width = Some(80.0);
        params.counter_width = Some(40.0);
        let layout = FrameLayout::build(params);
        assert!(layout.counter.is_none());
        assert!(layout.mesg.is_none());
        assert!(layout.input.w >= 0.0);
        assert!(layout.input.right() >= layout.input.x);
    }

    #[test]
    fn header_rtl_mirrors_mesg_counter_chip_and_tabs() {
        let mut params = header_params();
        params.mesg_width = Some(80.0);
        params.counter_width = Some(40.0);
        params.chip_width = Some(50.0);
        let ltr = FrameLayout::build(params.clone());
        params.rtl = true;
        let rtl = FrameLayout::build(params);
        let mirror = |rect: Rect| (800.0 - rect.x - rect.w, rect.y, rect.w, rect.h);
        let check = |rtl_rect: Rect, ltr_rect: Rect, name: &str| {
            let (x, y, w, h) = mirror(ltr_rect);
            assert!(
                close_f32(rtl_rect.x, x)
                    && close_f32(rtl_rect.y, y)
                    && close_f32(rtl_rect.w, w)
                    && close_f32(rtl_rect.h, h),
                "{name}: expected ({x},{y},{w},{h}), got {rtl_rect:?}"
            );
        };
        check(rtl.input, ltr.input, "input");
        check(rtl.mesg.unwrap(), ltr.mesg.unwrap(), "mesg");
        check(rtl.counter.unwrap(), ltr.counter.unwrap(), "counter");
        check(rtl.scope_chip.unwrap(), ltr.scope_chip.unwrap(), "chip");
        assert_eq!(rtl.tabs.len(), ltr.tabs.len());
        for (index, (r, l)) in rtl.tabs.iter().zip(ltr.tabs.iter()).enumerate() {
            check(*r, *l, &format!("tab {index}"));
        }
        // Row geometry stays unmirrored in the header-mirroring test.
        assert_eq!(rtl.row_rect(0), ltr.row_rect(0));
        // Hits on the mirrored elements are non-interactive header hits.
        let mesg = rtl.mesg.unwrap();
        let counter = rtl.counter.unwrap();
        let chip = rtl.scope_chip.unwrap();
        for (x, y) in [
            (mesg.x + mesg.w * 0.5, 25.0),
            (counter.x + counter.w * 0.5, 25.0),
            (chip.x + chip.w * 0.5, 25.0),
        ] {
            assert_eq!(hit_test(&rtl, x, y), Hit::Header, "at {x},{y}");
        }
        // The input sits between the trailing elements and the chip.
        assert!(rtl.input.x < chip.x);
        assert!(rtl.input.w > 0.0);
    }
}
