//! Rendering for the image browser: thumbnail grid, split preview, and
//! fullscreen inspect view.

use crate::app::App;
use crate::config::{Colors, Preset};
use crate::entry::Entry;
use crate::text::TextRenderer;
use crate::ui::{
    fill_pixel_rect, fill_round_rect, rounded_rect_path, sk_color, solid_paint, MediaView, Renderer,
};
use tiny_skia::{FilterQuality, Pixmap, PixmapMut, PixmapPaint, Rect, Stroke, Transform};

fn grid_column_count(list_w: f32, scale: f32, configured: usize) -> usize {
    let cell_gap = (4.0f32 * scale).max(2.0f32);
    let min_cell_w = (36.0f32 * scale).max(24.0f32);
    let max_cols = (((list_w + cell_gap) / (min_cell_w + cell_gap))
        .floor()
        .max(1.0)) as usize;
    configured.max(1).min(max_cols)
}

/// Geometry shared by grid rendering and pointer hit-testing.
#[derive(Debug, Clone, Copy, PartialEq)]
struct GridMetrics {
    columns: usize,
    cell_w: f32,
    cell_h: f32,
    cell_gap: f32,
    /// Visual height of one entry: thumbnail plus optional caption.
    row_extent: f32,
    /// Distance from one grid row's top to the next row's top.
    row_stride: f32,
}

fn grid_metrics(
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
fn grid_hit_test(
    list_rect: (f32, f32, f32, f32),
    metrics: &GridMetrics,
    pointer: (f32, f32),
    scroll: usize,
    row_count: usize,
) -> Option<usize> {
    let (rect_x, rect_y, rect_w, rect_h) = list_rect;
    let (px, py) = pointer;
    if rect_w <= 0.0
        || rect_h <= 0.0
        || px < rect_x
        || px >= rect_x + rect_w
        || py < rect_y
        || py >= rect_y + rect_h
    {
        return None;
    }
    let rel_x = px - rect_x;
    let rel_y = py - rect_y;
    let column = (rel_x / (metrics.cell_w + metrics.cell_gap)).floor() as usize;
    if column >= metrics.columns {
        return None;
    }
    if rel_x - column as f32 * (metrics.cell_w + metrics.cell_gap) >= metrics.cell_w {
        return None; // horizontal gap between cells
    }
    let grid_row = (rel_y / metrics.row_stride).floor() as usize;
    let row_top = grid_row as f32 * metrics.row_stride;
    if rel_y - row_top >= metrics.row_extent {
        return None; // vertical gap between rows
    }
    if row_top + metrics.cell_h > rect_h + 0.5 {
        return None; // row is clipped by the bottom edge
    }
    let index = scroll
        .checked_add(grid_row.checked_mul(metrics.columns)?)?
        .checked_add(column)?;
    (index < row_count).then_some(index)
}

impl Renderer {
    /// Number of entries visible in the current media layout, used to size
    /// the app's scroll window. Returns `None` for regular list modes.
    pub fn media_visible_capacity(&self, app: &App) -> Option<usize> {
        if !app.mode.is_browser() || app.inspect_active() {
            return None;
        }
        let bw = self.buffer_w as f32;
        let bh = self.buffer_h as f32;
        let pad = self.padding;
        let header_height = self.header_height;
        let content_w = (bw - pad * 2.0).max(0.0);
        let content_y = pad + header_height + (1.0f32 * self.scale).max(1.0f32);
        let content_h = (bh - content_y - pad).max(0.0);
        if content_w <= 0.0 || content_h <= 0.0 {
            return None;
        }
        let split = matches!(self.preset, Preset::GridSplit | Preset::ListSplit);
        let preview_w = if split {
            (content_w * 0.42)
                .max(120.0 * self.scale)
                .min(content_w * 0.65)
        } else {
            0.0
        };
        let gap = if split {
            (pad * 0.75).max(6.0 * self.scale)
        } else {
            0.0
        };
        let list_w = (content_w - preview_w - gap).max(1.0);
        match self.preset {
            Preset::Grid | Preset::GridSplit => {
                let scale = self.scale;
                let metrics = grid_metrics(
                    list_w,
                    scale,
                    self.image_layout.columns,
                    self.image_layout.aspect,
                    self.text.px(),
                    self.image_layout.show_captions,
                );
                let visible_rows = (((content_h + metrics.cell_gap) / metrics.row_stride)
                    .floor()
                    .max(1.0)) as usize;
                Some(metrics.columns * visible_rows)
            }
            Preset::ListSplit => {
                let rows = ((content_h / self.row_height.max(1.0)).floor().max(1.0)) as usize;
                Some(rows)
            }
            _ => None,
        }
    }

    /// Column count for the active image grid, used by App for left/right and
    /// row-based up/down navigation. Returns None for list/inspect views.
    pub fn media_grid_columns(&self, app: &App) -> Option<usize> {
        if !app.mode.is_browser() || app.inspect_active() {
            return None;
        }
        let bw = self.buffer_w as f32;
        let pad = self.padding;
        let content_w = (bw - pad * 2.0).max(0.0);
        if content_w <= 0.0 {
            return None;
        }
        let split = matches!(self.preset, Preset::GridSplit | Preset::ListSplit);
        let preview_w = if split {
            (content_w * 0.42)
                .max(120.0 * self.scale)
                .min(content_w * 0.65)
        } else {
            0.0
        };
        let gap = if split {
            (pad * 0.75).max(6.0 * self.scale)
        } else {
            0.0
        };
        let list_w = (content_w - preview_w - gap).max(1.0);
        match self.preset {
            Preset::Grid | Preset::GridSplit => Some(grid_column_count(
                list_w,
                self.scale,
                self.image_layout.columns,
            )),
            _ => None,
        }
    }

    /// Map a pointer position in logical surface coordinates to the row index
    /// under it in the image grid. Returns `None` for list presets, inspect, or
    /// clicks outside cells (gaps, preview pane, clipped rows).
    pub fn media_pointer_row(&self, app: &App, x: f64, y: f64) -> Option<usize> {
        if !app.mode.is_browser() || app.inspect_active() {
            return None;
        }
        if !matches!(self.preset, Preset::Grid | Preset::GridSplit) {
            return None;
        }
        let scale = self.scale;
        let pad = self.padding;
        let bw = self.buffer_w as f32;
        let bh = self.buffer_h as f32;
        let content_x = pad;
        let content_y = pad + self.header_height + (1.0f32 * scale).max(1.0f32);
        let content_w = (bw - pad * 2.0).max(0.0);
        let content_h = (bh - content_y - pad).max(0.0);
        if content_w <= 0.0 || content_h <= 0.0 {
            return None;
        }
        let split = matches!(self.preset, Preset::GridSplit);
        let preview_w = if split {
            (content_w * 0.42).max(120.0 * scale).min(content_w * 0.65)
        } else {
            0.0
        };
        let gap = if split {
            (pad * 0.75).max(6.0 * scale)
        } else {
            0.0
        };
        let list_w = (content_w - preview_w - gap).max(1.0);
        let metrics = grid_metrics(
            list_w,
            scale,
            self.image_layout.columns,
            self.image_layout.aspect,
            self.text.px(),
            self.image_layout.show_captions,
        );
        grid_hit_test(
            (content_x, content_y, list_w, content_h),
            &metrics,
            (x as f32 * scale, y as f32 * scale),
            app.scroll,
            app.rows.len(),
        )
    }

    /// Draw the image/filebrowser content for the current frame. Returns
    /// `false` when the active preset should use the regular list renderer.
    pub(crate) fn render_media_content(&mut self, app: &App, view: &MediaView) -> bool {
        if !app.mode.is_browser() {
            return false;
        }
        let preset = self.preset;
        if !app.inspect_active()
            && !matches!(preset, Preset::Grid | Preset::GridSplit | Preset::ListSplit)
        {
            return false;
        }

        let scale = self.scale;
        let pad = self.padding;
        let header_height = self.header_height;
        let row_height = self.row_height;
        let bw = self.buffer_w as f32;
        let bh = self.buffer_h as f32;
        let colors = self.colors;
        let image_layout = self.image_layout;

        let mut pm = self.pixmap.as_mut();
        if app.inspect_active() {
            draw_inspect(
                &mut self.text,
                &mut pm,
                &colors,
                scale,
                pad,
                bw,
                bh,
                app,
                view,
            );
            return true;
        }

        let content_x = pad;
        let content_y = pad + header_height + (1.0f32 * scale).max(1.0f32);
        let content_w = (bw - pad * 2.0).max(0.0);
        let content_h = (bh - content_y - pad).max(0.0);
        if content_w <= 0.0 || content_h <= 0.0 {
            return true;
        }
        let split = matches!(preset, Preset::GridSplit | Preset::ListSplit);
        let preview_w = if split {
            (content_w * 0.42).max(120.0 * scale).min(content_w * 0.65)
        } else {
            0.0
        };
        let gap = if split {
            (pad * 0.75).max(6.0 * scale)
        } else {
            0.0
        };
        let list_w = (content_w - preview_w - gap).max(1.0);
        let list_rect = Rect::from_xywh(content_x, content_y, list_w, content_h);

        match preset {
            Preset::Grid | Preset::GridSplit => {
                if let Some(rect) = list_rect {
                    draw_grid(
                        &mut self.text,
                        &mut pm,
                        app,
                        view,
                        &colors,
                        scale,
                        rect,
                        image_layout.columns,
                        image_layout.aspect,
                        image_layout.show_captions,
                    );
                }
            }
            Preset::ListSplit => {
                if let Some(rect) = list_rect {
                    draw_list_pane(
                        &mut self.text,
                        &mut pm,
                        app,
                        &colors,
                        scale,
                        row_height,
                        rect,
                        view,
                    );
                }
            }
            _ => return false,
        }

        if split {
            if let Some(rect) =
                Rect::from_xywh(content_x + list_w + gap, content_y, preview_w, content_h)
            {
                draw_preview_pane(&mut self.text, &mut pm, &colors, scale, rect, app, view);
            }
        }
        true
    }
}

fn image_fits(width: u32, height: u32, box_w: f32, box_h: f32) -> (f32, f32, f32, f32) {
    let iw = width as f32;
    let ih = height as f32;
    if iw <= 0.0 || ih <= 0.0 || box_w <= 0.0 || box_h <= 0.0 {
        return (0.0, 0.0, 1.0, 1.0);
    }
    let scale = (box_w / iw).min(box_h / ih);
    let draw_w = iw * scale;
    let draw_h = ih * scale;
    (draw_w, draw_h, scale, scale)
}

fn draw_fitted_quality(
    pm: &mut PixmapMut,
    image: &Pixmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    quality: FilterQuality,
) {
    if w <= 1.0 || h <= 1.0 {
        return;
    }
    let (save_w, save_h, sx, sy) = image_fits(image.width(), image.height(), w, h);
    if save_w <= 0.0 || save_h <= 0.0 {
        return;
    }
    let dx = x + (w - save_w) / 2.0;
    let dy = y + (h - save_h) / 2.0;
    let paint = PixmapPaint {
        quality,
        opacity: 1.0,
        ..PixmapPaint::default()
    };
    // The transform also scales pattern space, so translate through the
    // transform rather than the x/y arguments, which would be scaled too.
    let transform = Transform::from_translate(dx.round(), dy.round()).pre_scale(sx, sy);
    pm.draw_pixmap(0, 0, image.as_ref(), &paint, transform, None);
}

pub(crate) fn draw_fitted(pm: &mut PixmapMut, image: &Pixmap, x: f32, y: f32, w: f32, h: f32) {
    draw_fitted_quality(pm, image, x, y, w, h, FilterQuality::Bilinear);
}

/// Higher-quality resampling for the split preview and fullscreen inspect view.
pub(crate) fn draw_fitted_high(pm: &mut PixmapMut, image: &Pixmap, x: f32, y: f32, w: f32, h: f32) {
    draw_fitted_quality(pm, image, x, y, w, h, FilterQuality::Bicubic);
}

fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{} {}", bytes, UNITS[unit])
    } else {
        format!("{:.1} {}", value, UNITS[unit])
    }
}

fn info_line(entry: &Entry, view: &MediaView, app: &App) -> String {
    let position = app
        .selected
        .map(|selected| format!("{} / {}", selected + 1, app.rows.len()))
        .unwrap_or_else(|| format!("0 / {}", app.rows.len()));
    match &entry.media {
        Some(media) => {
            if media.is_dir {
                return format!("{}  |  directory  |  {position}", entry.text);
            }
            let (width, height) = view
                .dimensions
                .get(&media.path)
                .copied()
                .or_else(|| media.width.zip(media.height))
                .unwrap_or((0, 0));
            let dimensions = if width > 0 && height > 0 {
                format!("{width}x{height}")
            } else {
                "…".to_string()
            };
            let format_name = media.format.as_deref().unwrap_or("unknown");
            format!(
                "{}  |  {}  |  {}  |  {}  |  {}",
                entry.text,
                dimensions,
                format_name,
                human_size(media.file_size),
                position
            )
        }
        None => entry.text.clone(),
    }
}

fn selected_entry(app: &App) -> Option<&Entry> {
    app.selected_entry()
}

fn draw_preview_pane(
    text: &mut TextRenderer,
    pm: &mut PixmapMut,
    colors: &Colors,
    scale: f32,
    rect: Rect,
    app: &App,
    view: &MediaView,
) {
    fill_round_rect(
        pm,
        rect.x(),
        rect.y(),
        rect.width(),
        rect.height(),
        6.0 * scale,
        sk_color(colors.border.with_opacity(0.35)),
    );
    if let Some(path) = rounded_rect_path(
        rect.x() + 0.5 * scale,
        rect.y() + 0.5 * scale,
        rect.width() - 1.0 * scale,
        rect.height() - 1.0 * scale,
        6.0 * scale,
    ) {
        pm.stroke_path(
            &path,
            &solid_paint(sk_color(colors.border.with_opacity(0.8))),
            &Stroke {
                width: (1.0 * scale).max(1.0),
                ..Stroke::default()
            },
            Transform::identity(),
            None,
        );
    }
    let margin = (6.0 * scale).max(2.0);
    let line_height = text.line_height();
    let metadata_h = (line_height * 1.8).max(margin * 2.0);
    let image_x = rect.x() + margin;
    let image_y = rect.y() + margin;
    let image_w = (rect.width() - margin * 2.0).max(0.0);
    let image_h = (rect.height() - metadata_h - margin * 2.0).max(0.0);
    let entry = selected_entry(app);
    let mut message = "No preview";
    if let Some(entry) = entry {
        if let Some(media) = &entry.media {
            if media.is_dir {
                message = "Directory";
            } else if let Some(preview) = view.preview {
                draw_fitted_high(pm, preview, image_x, image_y, image_w, image_h);
            } else {
                message = "Loading…";
            }
        }
        if view.preview.is_none() {
            if let Some(icon_name) = &entry.icon {
                if let Some(icon) = view.icons.get(icon_name) {
                    let side = (image_w.min(image_h) * 0.45).max(16.0 * scale);
                    let x = image_x + (image_w - side) / 2.0;
                    let y = image_y + (image_h - side) / 2.0;
                    draw_fitted(pm, icon, x, y, side, side);
                    message = "";
                }
            }
        }
    }
    if !message.is_empty() && view.preview.is_none() {
        let font_px = text.px();
        let baseline = image_y + image_h / 2.0 + (text.ascent() - text.descent()) / 2.0;
        let width = text.text_width(message);
        let x = image_x + (image_w - width).max(0.0) / 2.0;
        text.draw_text(
            pm,
            x,
            baseline,
            message,
            colors.foreground.with_opacity(0.7),
            colors.highlight,
            &[],
            image_w.max(font_px),
        );
    }
    // Metadata strip.
    let strip_y = rect.y() + rect.height() - metadata_h;
    fill_round_rect(
        pm,
        rect.x() + 1.0 * scale,
        strip_y,
        (rect.width() - 2.0 * scale).max(0.0),
        (metadata_h - 1.0 * scale).max(0.0),
        4.0 * scale,
        sk_color(colors.selection_background.with_opacity(0.75)),
    );
    if let Some(entry) = entry {
        let line = info_line(entry, view, app);
        let baseline =
            strip_y + (metadata_h - (text.ascent() - text.descent())) / 2.0 + text.ascent();
        text.draw_text(
            pm,
            rect.x() + margin,
            baseline,
            &line,
            colors.foreground,
            colors.highlight,
            &[],
            (rect.width() - margin * 2.0).max(0.0),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_list_pane(
    text: &mut TextRenderer,
    pm: &mut PixmapMut,
    app: &App,
    colors: &Colors,
    scale: f32,
    row_height: f32,
    rect: Rect,
    view: &MediaView,
) {
    let (start, end) = app.window();
    let line_box = text.ascent() - text.descent();
    let max_rows = ((rect.height() / row_height).floor().max(1.0)) as usize;
    for (offset, row_index) in (start..end).take(max_rows).enumerate() {
        let row = &app.rows[row_index];
        let Some(entry) = app.entries.get(row.entry) else {
            continue;
        };
        let row_top = rect.y() + offset as f32 * row_height;
        let selected = app.selected == Some(row_index);
        if selected {
            fill_round_rect(
                pm,
                rect.x(),
                row_top + 2.0 * scale,
                rect.width(),
                (row_height - 4.0 * scale).max(0.0),
                4.0 * scale,
                sk_color(colors.selection_background),
            );
        }
        let baseline = row_top + (row_height - line_box) / 2.0 + text.ascent();
        let mut content_x = rect.x() + 4.0 * scale;
        if let Some(icon_name) = &entry.icon {
            if let Some(icon) = view.icons.get(icon_name) {
                let icon_size = (row_height * 0.72).max(1.0);
                let inset = ((row_height - icon_size) / 2.0).max(0.0);
                draw_fitted(pm, icon, content_x, row_top + inset, icon_size, icon_size);
                content_x += icon_size + 4.0 * scale;
            }
        }
        let color = if selected {
            colors.selection_foreground
        } else {
            colors.foreground
        };
        text.draw_text(
            pm,
            content_x,
            baseline,
            &entry.text,
            color,
            colors.highlight,
            &row.positions,
            (rect.x() + rect.width() - 4.0 * scale - content_x).max(0.0),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_grid(
    text: &mut TextRenderer,
    pm: &mut PixmapMut,
    app: &App,
    view: &MediaView,
    colors: &Colors,
    scale: f32,
    rect: Rect,
    configured_columns: usize,
    aspect: f32,
    show_captions: bool,
) {
    let metrics = grid_metrics(
        rect.width(),
        scale,
        configured_columns,
        aspect,
        text.px(),
        show_captions,
    );
    let GridMetrics {
        columns,
        cell_w,
        cell_h,
        cell_gap,
        row_extent,
        row_stride,
    } = metrics;
    let caption_h = row_extent - cell_h;
    let visible_rows = (((rect.height() + cell_gap) / row_stride).floor().max(1.0)) as usize;
    let capacity = columns * visible_rows;
    let (start, end) = app.window();
    let line_box = text.ascent() - text.descent();
    for (offset, row_index) in (start..end).take(capacity).enumerate() {
        let row = &app.rows[row_index];
        let Some(entry) = app.entries.get(row.entry) else {
            continue;
        };
        let col = offset % columns;
        let grid_row = offset / columns;
        let x = rect.x() + col as f32 * (cell_w + cell_gap);
        let y = rect.y() + grid_row as f32 * row_stride;
        if y + cell_h > rect.y() + rect.height() + 0.5 {
            break;
        }
        let selected = app.selected == Some(row_index);
        fill_round_rect(
            pm,
            x,
            y,
            cell_w,
            cell_h,
            6.0 * scale,
            sk_color(if selected {
                colors.selection_background
            } else {
                colors.border.with_opacity(0.35)
            }),
        );
        if selected {
            if let Some(path) = rounded_rect_path(
                x + 1.0 * scale,
                y + 1.0 * scale,
                cell_w - 2.0 * scale,
                cell_h - 2.0 * scale,
                6.0 * scale,
            ) {
                pm.stroke_path(
                    &path,
                    &solid_paint(sk_color(colors.highlight)),
                    &Stroke {
                        width: (2.0 * scale).max(1.0),
                        ..Stroke::default()
                    },
                    Transform::identity(),
                    None,
                );
            }
        }
        if let Some(media) = &entry.media {
            if !media.is_dir {
                if let Some(image) = view.grid.get(&media.path) {
                    let inset = (3.0 * scale).max(1.0);
                    draw_fitted(
                        pm,
                        image,
                        x + inset,
                        y + inset,
                        (cell_w - inset * 2.0).max(0.0),
                        (cell_h - inset * 2.0).max(0.0),
                    );
                }
            }
            let drew_image = !media.is_dir && view.grid.contains_key(&media.path);
            if !drew_image {
                if let Some(icon_name) = &entry.icon {
                    if let Some(icon) = view.icons.get(icon_name) {
                        let side = (cell_w.min(cell_h) * 0.45).max(12.0 * scale);
                        let x = x + (cell_w - side) / 2.0;
                        let y = y + (cell_h - side) / 2.0;
                        draw_fitted(pm, icon, x, y, side, side);
                    }
                }
            }
        } else if let Some(icon_name) = &entry.icon {
            if let Some(icon) = view.icons.get(icon_name) {
                let side = (cell_w.min(cell_h) * 0.45).max(12.0 * scale);
                let x = x + (cell_w - side) / 2.0;
                let y = y + (cell_h - side) / 2.0;
                draw_fitted(pm, icon, x, y, side, side);
            }
        }
        if app.is_marked(row.entry) {
            fill_round_rect(
                pm,
                x + 4.0 * scale,
                y + 4.0 * scale,
                22.0 * scale,
                18.0 * scale,
                4.0 * scale,
                sk_color(colors.highlight.with_opacity(0.9)),
            );
        }
        if caption_h > 0.0 {
            let baseline = y + cell_h + (caption_h - line_box) / 2.0 + text.ascent();
            let color = if selected {
                colors.selection_foreground
            } else {
                colors.foreground
            };
            text.draw_text(
                pm,
                x + 2.0 * scale,
                baseline,
                &entry.text,
                color,
                colors.highlight,
                &row.positions,
                (cell_w - 4.0 * scale).max(0.0),
            );
        }
    }
    if app.rows.len() > capacity && visible_rows > 0 && columns > 0 {
        let track_h = cell_h * visible_rows as f32;
        let visible_fraction = capacity as f32 / app.rows.len() as f32;
        let thumb_h = (track_h * visible_fraction).max(6.0 * scale).min(track_h);
        let max_scroll = app.rows.len().saturating_sub(capacity).max(1) as f32;
        let progress = (app.scroll.min(app.rows.len().saturating_sub(capacity)) as f32
            / max_scroll)
            .clamp(0.0, 1.0);
        let thumb_y = rect.y() + (track_h - thumb_h) * progress;
        fill_round_rect(
            pm,
            rect.x() + rect.width() - (2.0 * scale).max(1.0),
            thumb_y,
            (2.0 * scale).max(1.0),
            thumb_h,
            (1.0 * scale).max(0.5),
            sk_color(colors.border),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_inspect(
    text: &mut TextRenderer,
    pm: &mut PixmapMut,
    colors: &Colors,
    scale: f32,
    pad: f32,
    bw: f32,
    bh: f32,
    app: &App,
    view: &MediaView,
) {
    fill_pixel_rect(
        pm,
        0.0,
        0.0,
        bw,
        bh,
        sk_color(colors.background.with_opacity(1.0)),
    );
    let margin = pad.max(2.0 * scale);
    let line_height = text.line_height();
    let hud_h = (line_height * 1.8).max(20.0 * scale);
    let image_x = margin;
    let image_y = margin;
    let image_w = (bw - margin * 2.0).max(0.0);
    let image_h = (bh - margin * 2.0 - hud_h - margin * 0.5).max(0.0);
    let entry = app.selected_entry();
    let mut message = "No image";
    if let Some(entry) = entry {
        if let Some(media) = &entry.media {
            if media.is_dir {
                message = "Directory";
            } else if let Some(preview) = view.preview {
                draw_fitted_high(pm, preview, image_x, image_y, image_w, image_h);
            } else {
                message = "Loading…";
            }
        }
    }
    if view.preview.is_none() {
        let baseline = image_y + image_h / 2.0 + (text.ascent() - text.descent()) / 2.0;
        let width = text.text_width(message);
        let x = image_x + (image_w - width).max(0.0) / 2.0;
        text.draw_text(
            pm,
            x,
            baseline,
            message,
            colors.foreground,
            colors.highlight,
            &[],
            image_w.max(1.0),
        );
    }
    if !app.hud_visible {
        return;
    }
    let hud_y = bh - margin - hud_h;
    fill_round_rect(
        pm,
        margin,
        hud_y,
        (bw - margin * 2.0).max(0.0),
        hud_h,
        hud_h / 2.0,
        sk_color(colors.selection_background.with_opacity(0.85)),
    );
    if let Some(entry) = entry {
        let line = info_line(entry, view, app);
        let baseline = hud_y + (hud_h - (text.ascent() - text.descent())) / 2.0 + text.ascent();
        text.draw_text(
            pm,
            margin + 10.0 * scale,
            baseline,
            &line,
            colors.foreground,
            colors.highlight,
            &[],
            (bw - margin * 2.0 - 20.0 * scale).max(0.0),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 300px list with 3 columns and 4px gaps:
    // cell_w = cell_h = (300 - 8) / 3 = 97.333...
    const RECT: (f32, f32, f32, f32) = (10.0, 20.0, 300.0, 220.0);

    fn metrics(show_captions: bool) -> GridMetrics {
        grid_metrics(300.0, 1.0, 3, 1.0, 10.0, show_captions)
    }

    #[test]
    fn grid_metrics_matches_draw_grid_math() {
        let m = metrics(false);
        assert_eq!(m.columns, 3);
        assert!((m.cell_w - 292.0 / 3.0).abs() < 0.01);
        assert!((m.cell_h - 292.0 / 3.0).abs() < 0.01);
        assert_eq!(m.cell_gap, 4.0);
        assert!((m.row_extent - 292.0 / 3.0).abs() < 0.01);
        assert!((m.row_stride - (292.0 / 3.0 + 4.0)).abs() < 0.01);
        let captions = metrics(true);
        assert!((captions.row_extent - (292.0 / 3.0 + 13.5)).abs() < 0.01);
        assert!((captions.row_stride - (292.0 / 3.0 + 13.5 + 4.0)).abs() < 0.01);
    }

    #[test]
    fn grid_hit_test_selects_cell_under_pointer() {
        let m = metrics(false);
        let stride = m.cell_w + m.cell_gap;
        assert_eq!(
            grid_hit_test(RECT, &m, (10.0 + 10.0, 20.0 + 10.0), 0, 11),
            Some(0)
        );
        assert_eq!(
            grid_hit_test(RECT, &m, (10.0 + 2.0 * stride + 5.0, 20.0 + 5.0), 0, 11),
            Some(2)
        );
        let row1 = m.row_stride;
        assert_eq!(
            grid_hit_test(RECT, &m, (10.0 + stride + 5.0, 20.0 + row1 + 5.0), 0, 11),
            Some(4)
        );
    }

    #[test]
    fn grid_hit_test_accounts_for_scroll_offset() {
        let m = metrics(false);
        let stride = m.cell_w + m.cell_gap;
        let row1 = m.row_stride;
        let second_row_second_col = (10.0 + stride + 5.0, 20.0 + row1 + 5.0);
        // Visible row 1 with scroll=6 maps to entry 6 + 3 + 1 = 10.
        assert_eq!(
            grid_hit_test(RECT, &m, second_row_second_col, 6, 11),
            Some(10)
        );
        // Tail rows beyond the filtered list select nothing.
        assert_eq!(grid_hit_test(RECT, &m, second_row_second_col, 6, 10), None);
    }

    #[test]
    fn grid_hit_test_ignores_gaps_preview_and_clipped_rows() {
        let m = metrics(false);
        let stride = m.cell_w + m.cell_gap;
        // Horizontal gap between columns 0 and 1.
        assert_eq!(
            grid_hit_test(RECT, &m, (10.0 + m.cell_w + 1.0, 20.0 + 5.0), 0, 11),
            None
        );
        // Vertical gap between rows 0 and 1.
        assert_eq!(
            grid_hit_test(RECT, &m, (10.0 + 5.0, 20.0 + m.cell_h + 1.0), 0, 11),
            None
        );
        // Preview pane / outside the list rectangle.
        assert_eq!(
            grid_hit_test(RECT, &m, (10.0 + 300.0 + 5.0, 20.0 + 5.0), 0, 11),
            None
        );
        // Header area above the list.
        assert_eq!(
            grid_hit_test(RECT, &m, (10.0 + 5.0, 20.0 - 5.0), 0, 11),
            None
        );
        // A row whose thumbnail would be clipped by the bottom edge.
        let row2 = 2.0 * m.row_stride;
        assert!(20.0 + row2 + m.cell_h > 20.0 + RECT.3);
        assert_eq!(
            grid_hit_test(RECT, &m, (10.0 + 5.0, 20.0 + row2 + 5.0), 0, 11),
            None
        );
        // A fourth column would start past the list width.
        assert_eq!(
            grid_hit_test(RECT, &m, (10.0 + 3.0 * stride + 1.0, 20.0 + 5.0), 0, 11),
            None
        );
    }

    #[test]
    fn grid_hit_test_treats_captions_as_part_of_the_cell_row() {
        let m = metrics(true);
        let x = 10.0 + 5.0;
        // Caption strip sits just below the thumbnail and selects its entry.
        assert_eq!(
            grid_hit_test(RECT, &m, (x, 20.0 + m.cell_h + 1.0), 0, 11),
            Some(0)
        );
        // The gap below the caption selects nothing.
        assert_eq!(
            grid_hit_test(RECT, &m, (x, 20.0 + m.row_extent + 1.0), 0, 11),
            None
        );
    }
}
