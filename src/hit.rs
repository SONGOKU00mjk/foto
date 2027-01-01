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
        .checked_add(column)?;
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
        let input_x = match params.prompt_width {
            Some(width) => text_x + width + (font_px * 0.45).max(2.0),
            None => text_x,
        };
        let tabs_x = bw - pad - tabs_width;
        let show_tabs =
            !params.tab_widths.is_empty() && tabs_x > input_x + (bw - pad - text_x) * 0.35;
        let input_right = if show_tabs {
            (tabs_x - tabs_gap).max(input_x)
        } else {
            bw - pad
        };
        layout.header = Rect::from_xywh(0.0, 0.0, bw, pad + header_height);
        layout.input = Rect::from_xywh(text_x, pad, (input_right - text_x).max(0.0), header_height);
        if show_tabs {
            let mut tab_x = tabs_x;
            for width in params.tab_widths {
                layout
                    .tabs
                    .push(Rect::from_xywh(tab_x, pad, *width, header_height));
                tab_x += width + tabs_gap;
            }
        }

        let media = MediaParams {
            buffer_w: bw,
            buffer_h: bh,
            padding: pad,
            header_height,
            scale,
            row_height,
            font_px,
            grid: params.grid,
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
            let column = slot % metrics.columns;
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
) -> ScrollbarGeom {
    let track_x = bw - (4.0 * scale).max(2.0) - (scale * 1.5).max(1.0);
    let track_y = list_top;
    let track_h = (row_height * viewport_rows as f32)
        .min(bh - list_top)
        .max(0.0);
    let visible_fraction = viewport_rows as f32 / row_count as f32;
    let thumb_w = (2.0 * scale).max(1.0);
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
    let track_x = list.x + list.w - thumb_w;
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
}
