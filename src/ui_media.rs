//! Rendering for the image browser: thumbnail grid, split preview, and
//! fullscreen inspect view.

use crate::app::App;
use crate::config::{Colors, Preset};
use crate::entry::Entry;
use crate::hit::{self, FrameLayout};
use crate::text::{TextAlign, TextRenderer};
use crate::ui::{
    fill_pixel_rect, fill_round_rect, rounded_rect_path, sk_color, solid_paint, MediaView, Renderer,
};
use tiny_skia::{
    FillRule, FilterQuality, Mask, PathBuilder, Pixmap, PixmapMut, PixmapPaint, Rect, Stroke,
    Transform,
};

impl Renderer {
    /// Number of entries visible in the current media layout, used to size
    /// the app's scroll window. Returns `None` for regular list modes.
    pub fn media_visible_capacity(&self, app: &App) -> Option<usize> {
        if !app.mode.is_browser() || app.inspect_active() {
            return None;
        }
        hit::media_visible_capacity(self.preset, &self.media_params())
    }

    /// Column count for the active image grid, used by App for left/right and
    /// row-based up/down navigation. Returns None for list/inspect views.
    pub fn media_grid_columns(&self, app: &App) -> Option<usize> {
        if !app.mode.is_browser() || app.inspect_active() {
            return None;
        }
        hit::media_grid_columns(self.preset, &self.media_params())
    }

    /// Map a pointer position in logical surface coordinates to the row index
    /// under it in the image grid. Returns `None` for list presets, inspect, or
    /// clicks outside cells (gaps, preview pane, clipped rows).
    pub fn media_pointer_row(&self, app: &App, x: f64, y: f64) -> Option<usize> {
        if !app.mode.is_browser() || app.inspect_active() {
            return None;
        }
        hit::media_pointer_row(
            self.preset,
            &self.media_params(),
            x,
            y,
            app.scroll,
            app.rows.len(),
        )
    }

    /// Draw the image/filebrowser content for the current frame. Returns
    /// `false` when the active preset should use the regular list renderer.
    pub(crate) fn render_media_content(
        &mut self,
        app: &App,
        view: &MediaView,
        layout: &FrameLayout,
    ) -> bool {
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
        let row_height = self.row_height;
        let colors = self.colors;
        let align = self.resolved_align();
        let rtl = self.rtl;

        if app.inspect_active() {
            self.inspect_fit = inspect_fit_for(view, layout);
        }

        let mut pm = self.pixmap.as_mut();
        if app.inspect_active() {
            let bw = self.buffer_w as f32;
            let bh = self.buffer_h as f32;
            draw_inspect(
                &mut self.text,
                &mut pm,
                &colors,
                scale,
                bw,
                bh,
                app,
                view,
                layout,
                align,
            );
            return true;
        }

        let list = match Rect::from_xywh(layout.list.x, layout.list.y, layout.list.w, layout.list.h)
        {
            Some(rect) if layout.list.w > 0.0 && layout.list.h > 0.0 => rect,
            _ => return true,
        };
        if layout.list.w <= 0.0 || layout.list.h <= 0.0 {
            return true;
        }

        match preset {
            Preset::Grid | Preset::GridSplit => {
                draw_grid(
                    &mut self.text,
                    &mut pm,
                    app,
                    view,
                    &colors,
                    scale,
                    list,
                    layout,
                    align,
                );
            }
            Preset::ListSplit => {
                draw_list_pane(
                    &mut self.text,
                    &mut pm,
                    app,
                    &colors,
                    scale,
                    row_height,
                    list,
                    view,
                    align,
                    rtl,
                );
            }
            _ => return false,
        }

        if let Some(preview) = layout
            .preview
            .and_then(|preview| Rect::from_xywh(preview.x, preview.y, preview.w, preview.h))
        {
            draw_preview_pane(
                &mut self.text,
                &mut pm,
                &colors,
                scale,
                preview,
                app,
                view,
                align,
            );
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

/// Fitted inspect image size for the current preview (buffer px). The renderer
/// records it so pointer/keyboard zoom can anchor and clamp against the same
/// geometry that was drawn.
fn inspect_fit_for(view: &MediaView, layout: &FrameLayout) -> (f32, f32) {
    let Some(canvas) = layout.inspect_canvas else {
        return (0.0, 0.0);
    };
    match view.preview {
        Some(preview) => hit::fit_size(
            (preview.width() as f32, preview.height() as f32),
            (canvas.w, canvas.h),
        ),
        None => (0.0, 0.0),
    }
}

/// HUD line for the inspect view: the regular info line plus a rounded zoom
/// percentage when zoomed in (fit shows no percentage).
fn inspect_hud_line(base: String, zoom: f32) -> String {
    let zoom = hit::clamp_inspect_zoom(zoom);
    if zoom > hit::INSPECT_ZOOM_MIN + f32::EPSILON {
        format!("{}  |  {}%", base, (zoom * 100.0).round() as i32)
    } else {
        base
    }
}

/// Draw the inspect image clipped to the canvas and zoomed/panned around the
/// canvas centre. The fit path (zoom 1, no pan) is left untouched so P1-D2's
/// pixel-exact rendering stays identical.
#[allow(clippy::too_many_arguments)]
fn draw_inspect_image(
    pm: &mut PixmapMut,
    preview: &Pixmap,
    canvas: hit::Rect,
    fit: (f32, f32),
    zoom: f32,
    pan: (f32, f32),
) {
    // Keep the drawn view inside the canvas even if the canvas size changed
    // since the pan was last clamped (for example after the HUD toggled).
    let pan = hit::clamp_inspect_pan(pan, zoom, fit, (canvas.w, canvas.h));
    if zoom <= hit::INSPECT_ZOOM_MIN + f32::EPSILON && pan == (0.0, 0.0) {
        draw_fitted_high(pm, preview, canvas.x, canvas.y, canvas.w, canvas.h);
        return;
    }
    let target = hit::inspect_image_rect(canvas, fit, zoom, pan);
    let Some(clip) = Rect::from_xywh(canvas.x, canvas.y, canvas.w, canvas.h) else {
        return;
    };
    if target.x >= clip.right()
        || target.y >= clip.bottom()
        || target.right() <= clip.x()
        || target.bottom() <= clip.y()
    {
        return;
    }
    let width = preview.width() as f32;
    let height = preview.height() as f32;
    if width <= 0.0 || height <= 0.0 || target.w <= 0.0 || target.h <= 0.0 {
        return;
    }
    let Some(mut mask) = Mask::new(pm.width(), pm.height()) else {
        return;
    };
    let clip_path = PathBuilder::from_rect(clip);
    mask.fill_path(&clip_path, FillRule::Winding, false, Transform::identity());
    let paint = PixmapPaint {
        quality: FilterQuality::Bicubic,
        opacity: 1.0,
        ..PixmapPaint::default()
    };
    let transform = Transform::from_translate(target.x.round(), target.y.round())
        .pre_scale(target.w / width, target.h / height);
    pm.draw_pixmap(0, 0, preview.as_ref(), &paint, transform, Some(&mask));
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

fn info_line(entry: &Entry, view: &MediaView, app: &App, with_mtime: bool) -> String {
    let position = app
        .selected
        .map(|selected| format!("{} / {}", selected + 1, app.rows.len()))
        .unwrap_or_else(|| format!("0 / {}", app.rows.len()));
    let mtime = if with_mtime {
        app.hud_mtime_text()
    } else {
        None
    };
    let mut line = match &entry.media {
        Some(media) => {
            if media.is_dir {
                match &mtime {
                    Some(mtime) => {
                        format!("{}  |  directory  |  {mtime}  |  {position}", entry.text)
                    }
                    None => format!("{}  |  directory  |  {position}", entry.text),
                }
            } else {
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
                match &mtime {
                    Some(mtime) => format!(
                        "{}  |  {}  |  {}  |  {}  |  {mtime}  |  {position}",
                        entry.text,
                        dimensions,
                        format_name,
                        human_size(media.file_size),
                    ),
                    None => format!(
                        "{}  |  {}  |  {}  |  {}  |  {position}",
                        entry.text,
                        dimensions,
                        format_name,
                        human_size(media.file_size),
                    ),
                }
            }
        }
        None => entry.text.clone(),
    };
    if app.slideshow_active() {
        line.push_str("  |  slideshow");
    }
    line
}

fn selected_entry(app: &App) -> Option<&Entry> {
    app.selected_entry()
}

#[allow(clippy::too_many_arguments)]
fn draw_preview_pane(
    text: &mut TextRenderer,
    pm: &mut PixmapMut,
    colors: &Colors,
    scale: f32,
    rect: Rect,
    app: &App,
    view: &MediaView,
    align: TextAlign,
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
    let line_height = text.line_height();
    let (margin, metadata_h) = hit::preview_insets(scale, line_height);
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
        text.draw_text_styled(
            pm,
            image_x,
            baseline,
            message,
            colors.foreground.with_opacity(0.7),
            colors.highlight,
            &[],
            image_w.max(font_px),
            crate::text::TextDirection::Auto,
            TextAlign::Center,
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
        let line = info_line(entry, view, app, false);
        let baseline =
            strip_y + (metadata_h - (text.ascent() - text.descent())) / 2.0 + text.ascent();
        text.draw_text_styled(
            pm,
            rect.x() + margin,
            baseline,
            &line,
            colors.foreground,
            colors.highlight,
            &[],
            (rect.width() - margin * 2.0).max(0.0),
            crate::text::TextDirection::Auto,
            align,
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
    align: TextAlign,
    rtl: bool,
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
        let hovered = app.hovered == Some(row_index) && !selected && entry.selectable;
        if selected || hovered {
            fill_round_rect(
                pm,
                rect.x(),
                row_top + 2.0 * scale,
                rect.width(),
                (row_height - 4.0 * scale).max(0.0),
                4.0 * scale,
                sk_color(if selected {
                    colors.selection_background
                } else {
                    colors.selection_background.with_opacity(0.35)
                }),
            );
        }
        let baseline = row_top + (row_height - line_box) / 2.0 + text.ascent();
        let adv = 4.0 * scale;
        let mut content_x = rect.x() + adv;
        let mut content_edge = rect.x() + rect.width() - adv;
        // Multi-select marker: mirrors the main list renderer (ui.rs), so
        // marked rows keep the same ✓ prefix in image/video list panes.
        if app.multi_select {
            let marker_width = text.text_width_directional("✓ ", crate::text::TextDirection::Auto);
            if app.is_marked(row.entry) {
                let marker_x = if rtl {
                    content_edge - marker_width
                } else {
                    content_x
                };
                text.draw_text_styled(
                    pm,
                    marker_x,
                    baseline,
                    "✓",
                    if selected {
                        colors.selection_foreground
                    } else {
                        colors.highlight
                    },
                    colors.highlight,
                    &[],
                    marker_width,
                    crate::text::TextDirection::Auto,
                    align,
                );
            }
            if rtl {
                content_edge -= marker_width;
            } else {
                content_x += marker_width;
            }
        }
        if let Some(icon_name) = &entry.icon {
            if let Some(icon) = view.icons.get(icon_name) {
                let icon_size = (row_height * 0.72).max(1.0);
                let inset = ((row_height - icon_size) / 2.0).max(0.0);
                let icon_x = if rtl {
                    content_edge - icon_size
                } else {
                    content_x
                };
                draw_fitted(pm, icon, icon_x, row_top + inset, icon_size, icon_size);
                if rtl {
                    content_edge -= icon_size + adv;
                } else {
                    content_x += icon_size + adv;
                }
            }
        }
        if entry
            .media
            .as_ref()
            .is_some_and(|media| app.is_favorite(&media.path))
        {
            let star = if text.covers_char('★') { "★" } else { "*" };
            let star_w = text.text_width_directional(star, crate::text::TextDirection::Auto);
            let star_x = if rtl {
                content_edge - star_w
            } else {
                content_x
            };
            text.draw_text_styled(
                pm,
                star_x,
                baseline,
                star,
                colors.highlight,
                colors.highlight,
                &[],
                star_w.max(1.0),
                crate::text::TextDirection::Auto,
                align,
            );
            if rtl {
                content_edge -= star_w + adv;
            } else {
                content_x += star_w + adv;
            }
        }
        let color = if selected {
            colors.selection_foreground
        } else {
            colors.foreground
        };
        let (text_x, max_width) = if rtl {
            (rect.x() + adv, (content_edge - (rect.x() + adv)).max(0.0))
        } else {
            (
                content_x,
                (rect.x() + rect.width() - adv - content_x).max(0.0),
            )
        };
        text.draw_text_styled(
            pm,
            text_x,
            baseline,
            &entry.text,
            color,
            colors.highlight,
            &row.positions,
            max_width,
            crate::text::TextDirection::Auto,
            align,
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
    layout: &FrameLayout,
    align: TextAlign,
) {
    let Some(metrics) = layout.cells else {
        return;
    };
    let columns = metrics.columns;
    let cell_w = metrics.cell_w;
    let cell_h = metrics.cell_h;
    let row_extent = metrics.row_extent;
    let row_stride = metrics.row_stride;
    let caption_h = row_extent - cell_h;
    let capacity = layout.viewport_rows;
    let (start, end) = app.window();
    let line_box = text.ascent() - text.descent();
    for (offset, row_index) in (start..end).take(capacity).enumerate() {
        let row = &app.rows[row_index];
        let Some(entry) = app.entries.get(row.entry) else {
            continue;
        };
        let col = hit::grid_visual_column(columns, offset % columns, layout.rtl);
        let grid_row = offset / columns;
        let (cell_x, cell_y) = match layout.row_rect(row_index) {
            Some(cell) => (cell.x, cell.y),
            None => {
                let x = rect.x() + col as f32 * (metrics.cell_w + metrics.cell_gap);
                let y = rect.y() + grid_row as f32 * row_stride;
                (x, y)
            }
        };
        let x = cell_x;
        let y = cell_y;
        if y + cell_h > rect.y() + rect.height() + 0.5 {
            break;
        }
        let selected = app.selected == Some(row_index);
        let hovered = app.hovered == Some(row_index) && !selected && entry.selectable;
        fill_round_rect(
            pm,
            x,
            y,
            cell_w,
            cell_h,
            6.0 * scale,
            sk_color(if selected {
                colors.selection_background
            } else if hovered {
                colors.selection_background.with_opacity(0.35)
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
            let badge_w = 22.0 * scale;
            let badge_x = if layout.rtl {
                x + cell_w - 4.0 * scale - badge_w
            } else {
                x + 4.0 * scale
            };
            fill_round_rect(
                pm,
                badge_x,
                y + 4.0 * scale,
                badge_w,
                18.0 * scale,
                4.0 * scale,
                sk_color(colors.highlight.with_opacity(0.9)),
            );
            // Glyph overlay: the mark badge is visible on any thumbnail, so
            // draw the tick on top of the fill (selection foreground when the
            // row is selected, matching the list marker).
            let glyph = "✓";
            let glyph_w = text.text_width_directional(glyph, crate::text::TextDirection::Auto);
            let glyph_x = badge_x + ((badge_w - glyph_w) / 2.0).max(0.0);
            let glyph_baseline = y + 4.0 * scale + 18.0 * scale - 4.0 * scale;
            text.draw_text_styled(
                pm,
                glyph_x,
                glyph_baseline,
                glyph,
                colors.selection_foreground,
                colors.highlight,
                &[],
                badge_w,
                crate::text::TextDirection::Auto,
                align,
            );
        }
        if entry
            .media
            .as_ref()
            .is_some_and(|media| app.is_favorite(&media.path))
        {
            // Top-right star badge; mirrors the mark badge but on the
            // opposite edge so both can be shown at once. The embedded
            // default font lacks U+2605, so fall back to ASCII '*' rather
            // than drawing a tofu box.
            let star = if text.covers_char('★') { "★" } else { "*" };
            let star_w = 18.0 * scale;
            let star_x = if layout.rtl {
                x + 4.0 * scale
            } else {
                x + cell_w - 4.0 * scale - star_w
            };
            let baseline = y + 4.0 * scale + 18.0 * scale - 4.0 * scale;
            text.draw_text_styled(
                pm,
                star_x,
                baseline,
                star,
                colors.highlight,
                colors.highlight,
                &[],
                star_w,
                crate::text::TextDirection::Auto,
                align,
            );
        }
        if caption_h > 0.0 {
            let baseline = y + cell_h + (caption_h - line_box) / 2.0 + text.ascent();
            let color = if selected {
                colors.selection_foreground
            } else {
                colors.foreground
            };
            text.draw_text_styled(
                pm,
                x + 2.0 * scale,
                baseline,
                &entry.text,
                color,
                colors.highlight,
                &row.positions,
                (cell_w - 4.0 * scale).max(0.0),
                crate::text::TextDirection::Auto,
                align,
            );
        }
    }
    if let Some(scrollbar) = &layout.scrollbar {
        fill_round_rect(
            pm,
            scrollbar.thumb.x,
            scrollbar.thumb.y,
            scrollbar.thumb.w,
            scrollbar.thumb.h,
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
    bw: f32,
    bh: f32,
    app: &App,
    view: &MediaView,
    layout: &FrameLayout,
    align: TextAlign,
) {
    fill_pixel_rect(
        pm,
        0.0,
        0.0,
        bw,
        bh,
        sk_color(colors.background.with_opacity(1.0)),
    );
    let canvas = match layout.inspect_canvas {
        Some(canvas) => canvas,
        None => return,
    };
    let (image_x, image_y, image_w, image_h) = (canvas.x, canvas.y, canvas.w, canvas.h);
    let entry = app.selected_entry();
    let mut message = "No image";
    if let Some(entry) = entry {
        if let Some(media) = &entry.media {
            if media.is_dir {
                message = "Directory";
            } else if let Some(preview) = view.preview {
                let fit = hit::fit_size(
                    (preview.width() as f32, preview.height() as f32),
                    (canvas.w, canvas.h),
                );
                draw_inspect_image(
                    pm,
                    preview,
                    canvas,
                    fit,
                    app.inspect_zoom(),
                    app.inspect_pan(),
                );
            } else {
                message = "Loading…";
            }
        }
    }
    if view.preview.is_none() {
        let baseline = image_y + image_h / 2.0 + (text.ascent() - text.descent()) / 2.0;
        text.draw_text_styled(
            pm,
            image_x,
            baseline,
            message,
            colors.foreground,
            colors.highlight,
            &[],
            image_w.max(1.0),
            crate::text::TextDirection::Auto,
            TextAlign::Center,
        );
    }
    if let Some(hud) = layout.inspect_hud {
        fill_round_rect(
            pm,
            hud.x,
            hud.y,
            hud.w,
            hud.h,
            hud.h / 2.0,
            sk_color(colors.selection_background.with_opacity(0.85)),
        );
        if let Some(entry) = entry {
            let line = inspect_hud_line(info_line(entry, view, app, true), app.inspect_zoom());
            let baseline = hud.y + (hud.h - (text.ascent() - text.descent())) / 2.0 + text.ascent();
            text.draw_text_styled(
                pm,
                hud.x + 10.0 * scale,
                baseline,
                &line,
                colors.foreground,
                colors.highlight,
                &[],
                (hud.w - 20.0 * scale).max(0.0),
                crate::text::TextDirection::Auto,
                align,
            );
        }
    }
    // Menu overlay is drawn last so it stays above the HUD and image.
    draw_inspect_menu(text, pm, colors, scale, app, layout, align);
}

/// Draw the in-surface inspect context menu (when open) using the shared
/// `hit::MenuLayout` geometry so drawing and hit-testing agree.
fn draw_inspect_menu(
    text: &mut TextRenderer,
    pm: &mut PixmapMut,
    colors: &Colors,
    scale: f32,
    app: &App,
    layout: &FrameLayout,
    align: TextAlign,
) {
    let Some(menu) = &layout.menu else {
        return;
    };
    let open = app.menu.as_ref();
    let Some(context) = open else {
        return;
    };
    fill_round_rect(
        pm,
        menu.rect.x,
        menu.rect.y,
        menu.rect.w,
        menu.rect.h,
        hit::MENU_RADIUS * scale,
        sk_color(colors.background.with_opacity(1.0)),
    );
    if let Some(path) = rounded_rect_path(
        menu.rect.x + 0.5 * scale,
        menu.rect.y + 0.5 * scale,
        (menu.rect.w - 1.0 * scale).max(0.0),
        (menu.rect.h - 1.0 * scale).max(0.0),
        hit::MENU_RADIUS * scale,
    ) {
        pm.stroke_path(
            &path,
            &solid_paint(sk_color(colors.border)),
            &Stroke {
                width: (1.0 * scale).max(1.0),
                ..Stroke::default()
            },
            Transform::identity(),
            None,
        );
    }
    let labels = app.menu_items();
    let item_pad = 2.0 * scale;
    let text_pad = hit::MENU_ITEM_PAD_X * scale;
    let baseline_offset = (text.ascent() - text.descent()) / 2.0;
    for (index, item) in menu.items.iter().enumerate() {
        let label = labels.get(index).map(String::as_str).unwrap_or_default();
        let selected = index == context.selected;
        if selected {
            fill_round_rect(
                pm,
                item.x + item_pad,
                item.y + item_pad,
                (item.w - 2.0 * item_pad).max(0.0),
                (item.h - 2.0 * item_pad).max(0.0),
                (hit::MENU_RADIUS - 2.0).max(0.0) * scale,
                sk_color(colors.selection_background.with_opacity(0.9)),
            );
        }
        let color = if selected {
            colors.selection_foreground
        } else {
            colors.foreground
        };
        let baseline = item.y + item.h / 2.0 - baseline_offset + text.ascent();
        text.draw_text_styled(
            pm,
            item.x + text_pad,
            baseline,
            label,
            color,
            colors.highlight,
            &[],
            (item.w - 2.0 * text_pad).max(0.0),
            crate::text::TextDirection::Auto,
            align,
        );
    }
}

#[cfg(test)]
mod tests {
    use crate::hit::{grid_hit_test, grid_metrics, GridMetrics};

    // 300px list with 3 columns and 4px gaps:
    // cell_w = cell_h = (300 - 8) / 3 = 97.333...
    fn rect() -> crate::hit::Rect {
        crate::hit::Rect::from_xywh(10.0, 20.0, 300.0, 220.0)
    }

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
            grid_hit_test(rect(), &m, (10.0 + 10.0, 20.0 + 10.0), 0, 11, false),
            Some(0)
        );
        assert_eq!(
            grid_hit_test(
                rect(),
                &m,
                (10.0 + 2.0 * stride + 5.0, 20.0 + 5.0),
                0,
                11,
                false
            ),
            Some(2)
        );
        let row1 = m.row_stride;
        assert_eq!(
            grid_hit_test(
                rect(),
                &m,
                (10.0 + stride + 5.0, 20.0 + row1 + 5.0),
                0,
                11,
                false
            ),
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
            grid_hit_test(rect(), &m, second_row_second_col, 6, 11, false),
            Some(10)
        );
        // Tail rows beyond the filtered list select nothing.
        assert_eq!(
            grid_hit_test(rect(), &m, second_row_second_col, 6, 10, false),
            None
        );
    }

    #[test]
    fn grid_hit_test_ignores_gaps_preview_and_clipped_rows() {
        let m = metrics(false);
        let stride = m.cell_w + m.cell_gap;
        // Horizontal gap between columns 0 and 1.
        assert_eq!(
            grid_hit_test(
                rect(),
                &m,
                (10.0 + m.cell_w + 1.0, 20.0 + 5.0),
                0,
                11,
                false
            ),
            None
        );
        // Vertical gap between rows 0 and 1.
        assert_eq!(
            grid_hit_test(
                rect(),
                &m,
                (10.0 + 5.0, 20.0 + m.cell_h + 1.0),
                0,
                11,
                false
            ),
            None
        );
        // Preview pane / outside the list rectangle.
        assert_eq!(
            grid_hit_test(rect(), &m, (10.0 + 300.0 + 5.0, 20.0 + 5.0), 0, 11, false),
            None
        );
        // Header area above the list.
        assert_eq!(
            grid_hit_test(rect(), &m, (10.0 + 5.0, 20.0 - 5.0), 0, 11, false),
            None
        );
        // A row whose thumbnail would be clipped by the bottom edge.
        let row2 = 2.0 * m.row_stride;
        assert!(20.0 + row2 + m.cell_h > 20.0 + 220.0);
        assert_eq!(
            grid_hit_test(rect(), &m, (10.0 + 5.0, 20.0 + row2 + 5.0), 0, 11, false),
            None
        );
        // A fourth column would start past the list width.
        assert_eq!(
            grid_hit_test(
                rect(),
                &m,
                (10.0 + 3.0 * stride + 1.0, 20.0 + 5.0),
                0,
                11,
                false
            ),
            None
        );
    }

    #[test]
    fn grid_hit_test_treats_captions_as_part_of_the_cell_row() {
        let m = metrics(true);
        let x = 10.0 + 5.0;
        // Caption strip sits just below the thumbnail and selects its entry.
        assert_eq!(
            grid_hit_test(rect(), &m, (x, 20.0 + m.cell_h + 1.0), 0, 11, false),
            Some(0)
        );
        // The gap below the caption selects nothing.
        assert_eq!(
            grid_hit_test(rect(), &m, (x, 20.0 + m.row_extent + 1.0), 0, 11, false),
            None
        );
    }

    #[test]
    fn inspect_hud_line_appends_zoom_percent_only_when_zoomed() {
        use super::inspect_hud_line;
        let base = "photo.png  |  1920×1080  |  2.4 MB".to_string();
        // Fit shows the plain info line, unchanged.
        assert_eq!(inspect_hud_line(base.clone(), 1.0), base);
        // Sub-1.0 and NaN-ish values are treated as fit.
        assert_eq!(inspect_hud_line(base.clone(), 0.5), base);
        assert_eq!(inspect_hud_line(base.clone(), f32::NAN), base);
        // Zoomed values append a rounded percentage.
        assert_eq!(
            inspect_hud_line(base.clone(), 1.25),
            format!("{base}  |  125%")
        );
        assert_eq!(
            inspect_hud_line(base.clone(), 8.0),
            format!("{base}  |  800%")
        );
        // Percentage rounds to the nearest integer.
        assert_eq!(
            inspect_hud_line(base.clone(), 1.333),
            format!("{base}  |  133%")
        );
    }

    fn info_entry(
        text: &str,
        is_dir: bool,
        modified: Option<u64>,
        format: Option<&str>,
    ) -> crate::entry::Entry {
        use crate::entry::MediaInfo;
        crate::entry::Entry {
            text: text.to_string(),
            extra: None,
            info: None,
            icon: None,
            selectable: true,
            source_index: 0,
            action: crate::entry::Action::None,
            bias: 0,
            frecency_key: None,
            origin: crate::entry::ModeId::Images,
            media: Some(MediaInfo {
                path: std::path::PathBuf::from(text),
                is_dir,
                file_size: 2048,
                modified_secs: modified,
                format: format.map(str::to_string),
                width: None,
                height: None,
                random_rank: 0,
            }),
        }
    }

    fn info_app(entry: &crate::entry::Entry) -> crate::app::App {
        use crate::app::{App, Settings};
        use crate::entry::ModeId;
        let mut app = App::new(ModeId::Images, vec![entry.clone()], Settings::default());
        app.selected = Some(0);
        app
    }

    fn empty_view<'a>(
        grid: &'a std::collections::HashMap<std::path::PathBuf, std::sync::Arc<tiny_skia::Pixmap>>,
        dims: &'a std::collections::HashMap<std::path::PathBuf, (u32, u32)>,
        icons: &'a std::collections::HashMap<String, std::sync::Arc<tiny_skia::Pixmap>>,
    ) -> crate::ui::MediaView<'a> {
        use crate::ui::MediaView;
        MediaView {
            grid,
            preview: None,
            dimensions: dims,
            icons,
        }
    }

    #[test]
    fn info_line_hud_includes_mtime_and_slideshow() {
        use super::info_line;
        use std::collections::HashMap;
        let entry = info_entry("photo.png", false, Some(0), Some("PNG"));
        let mut app = info_app(&entry);
        let grid = HashMap::new();
        let dims = HashMap::new();
        let icons = HashMap::new();
        let view = empty_view(&grid, &dims, &icons);
        let hud = info_line(&entry, &view, &app, true);
        // 1970-01-01 00:00 UTC is either that or the local offset, never a
        // missing segment: the HUD always shows one formatted timestamp.
        assert!(hud.contains("  |  "), "{hud}");
        let mtime = app.hud_mtime_text().expect("mtime");
        assert_eq!(mtime.len(), 16, "YYYY-MM-DD HH:MM: {mtime}");
        assert!(hud.contains(&format!("  |  {mtime}  |  1 / 1")), "{hud}");
        // Preview strip keeps its HEAD form: no mtime segment.
        let strip = info_line(&entry, &view, &app, false);
        assert!(!strip.contains(&mtime), "{strip}");
        assert!(strip.ends_with("  |  1 / 1"), "{strip}");
        // Inactive slideshow adds nothing to either line.
        assert!(!app.slideshow_active());
        // Active slideshow appends to both the HUD and the preview strip.
        app.toggle_slideshow(std::time::Instant::now());
        assert!(app.slideshow_active());
        let hud_active = info_line(&entry, &view, &app, true);
        let strip_active = info_line(&entry, &view, &app, false);
        assert!(hud_active.ends_with("  |  slideshow"), "{hud_active}");
        assert!(strip_active.ends_with("  |  slideshow"), "{strip_active}");
        // No mtime: the segment and its separator are both omitted.
        let no_mtime = info_entry("plain.png", false, None, Some("PNG"));
        let app2 = info_app(&no_mtime);
        let hud2 = info_line(&no_mtime, &view, &app2, true);
        assert!(hud2.ends_with("  |  1 / 1"), "{hud2}");
        assert!(!hud2.contains("  |    |  "), "{hud2}");
        assert_eq!(hud2.matches("  |  ").count(), 4, "{hud2}");
    }

    #[test]
    fn info_line_dir_hud_has_mtime() {
        use super::info_line;
        use std::collections::HashMap;
        let entry = info_entry("albums", true, Some(0), None);
        let app = info_app(&entry);
        let grid = HashMap::new();
        let dims = HashMap::new();
        let icons = HashMap::new();
        let view = empty_view(&grid, &dims, &icons);
        let mtime = app.hud_mtime_text().expect("mtime");
        let hud = info_line(&entry, &view, &app, true);
        assert_eq!(hud, format!("albums  |  directory  |  {mtime}  |  1 / 1"));
        let strip = info_line(&entry, &view, &app, false);
        assert_eq!(strip, "albums  |  directory  |  1 / 1");
    }

    #[test]
    fn fit_render_unchanged_zoom_1() {
        // The fit path (zoom 1, pan 0) must draw exactly what the existing
        // draw_fitted_high path draws: same Bicubic filter, same translate,
        // same target rect, same pixels.
        use super::{draw_fitted_high, draw_inspect_image};
        let mut source = match tiny_skia::Pixmap::new(7, 5) {
            Some(pixmap) => pixmap,
            None => return,
        };
        for (i, px) in source.pixels_mut().iter_mut().enumerate() {
            let v = (i * 37 % 256) as u8;
            *px = tiny_skia::PremultipliedColorU8::from_rgba(v, 255 - v, v / 2 + 40, 255)
                .expect("opaque");
        }
        let canvas = crate::hit::Rect::from_xywh(10.0, 20.0, 120.0, 90.0);
        let mut fit_pm = tiny_skia::Pixmap::new(200, 150).expect("pixmap");
        draw_fitted_high(
            &mut fit_pm.as_mut(),
            &source,
            canvas.x,
            canvas.y,
            canvas.w,
            canvas.h,
        );
        let mut zoom_pm = tiny_skia::Pixmap::new(200, 150).expect("pixmap");
        draw_inspect_image(
            &mut zoom_pm.as_mut(),
            &source,
            canvas,
            (canvas.w, canvas.h),
            1.0,
            (0.0, 0.0),
        );
        assert_eq!(
            fit_pm.data(),
            zoom_pm.data(),
            "fit path (zoom 1, pan 0) must be pixel-identical to draw_fitted_high"
        );
        // Sanity: the image actually painted non-background pixels.
        assert!(fit_pm.data().iter().any(|&b| b != 0));
    }

    fn render_media_select(
        preset: crate::config::Preset,
        multi_select: bool,
        marked_row: Option<usize>,
    ) -> Option<(Vec<u8>, u32, crate::hit::Rect, crate::hit::Rect)> {
        use crate::app::{App, Settings};
        use crate::config::{Colors, Layout};
        use crate::entry::{Action, Entry, MediaInfo, ModeId};
        use crate::ui::{compute_geometry, ImageLayout, MediaView, Renderer};
        let font = crate::text::load_font_set("JetBrainsMono Nerd Font", &[]).ok()?;
        let layout = Layout {
            preset,
            ..Layout::default()
        };
        let geo = compute_geometry(&layout, 960.0, 1080.0);
        let mut renderer = Renderer::new(
            font,
            &layout,
            &Colors::default(),
            &geo,
            1.0,
            ImageLayout {
                columns: 3,
                aspect: 1.0,
                show_captions: true,
            },
        )
        .ok()?;
        let media_entry = |text: &str| Entry {
            text: text.to_string(),
            extra: None,
            info: None,
            icon: None,
            selectable: true,
            source_index: 0,
            action: Action::None,
            bias: 0,
            frecency_key: None,
            origin: ModeId::Images,
            media: Some(MediaInfo {
                path: std::path::PathBuf::from(text),
                is_dir: false,
                file_size: 10,
                modified_secs: Some(0),
                format: Some("PNG".to_string()),
                width: Some(10),
                height: Some(10),
                random_rank: 0,
            }),
        };
        let entries = vec![media_entry("plain.png"), media_entry("marked.png")];
        let settings = Settings {
            multi_select,
            ..Settings::default()
        };
        let mut app = App::new(ModeId::Images, entries, settings);
        if let Some(row) = marked_row {
            let entry = app.rows.get(row)?.entry;
            app.set_marked(entry, true);
        }
        app.selected = Some(0);
        app.scroll = 0;
        app.recompute();
        let grid = std::collections::HashMap::new();
        let dims = std::collections::HashMap::new();
        let icons = std::collections::HashMap::new();
        let view = MediaView {
            grid: &grid,
            preview: None,
            dimensions: &dims,
            icons: &icons,
        };
        renderer.render(&app, Some(&view));
        let fl = renderer.frame_layout_with_media(&app, true);
        let rect0 = fl.row_rect(0)?;
        let rect1 = fl.row_rect(1)?;
        let width = renderer.pixmap.width();
        Some((renderer.pixmap.data().to_vec(), width, rect0, rect1))
    }

    fn rect_bytes(data: &[u8], width: u32, rect: crate::hit::Rect) -> Vec<u8> {
        let x0 = rect.x.max(0.0) as usize;
        let y0 = rect.y.max(0.0) as usize;
        let x1 = ((rect.x + rect.w).ceil() as usize).min(width as usize);
        let y1 = ((rect.y + rect.h).ceil() as usize).min((data.len() / 4) / width as usize);
        let mut out = Vec::new();
        for y in y0..y1 {
            for x in x0..x1 {
                let idx = (y * width as usize + x) * 4;
                out.extend_from_slice(&data[idx..idx + 4]);
            }
        }
        out
    }

    #[test]
    fn grid_mark_badge_only_on_marked_cell() {
        let Some((plain, width, cell0, cell1)) =
            render_media_select(crate::config::Preset::Grid, true, None)
        else {
            return;
        };
        let Some((marked, _, _, _)) =
            render_media_select(crate::config::Preset::Grid, true, Some(1))
        else {
            return;
        };
        assert_eq!(
            rect_bytes(&plain, width, cell0),
            rect_bytes(&marked, width, cell0),
            "unmarked cell must stay pixel-identical"
        );
        assert_ne!(
            rect_bytes(&plain, width, cell1),
            rect_bytes(&marked, width, cell1),
            "marked cell must show the ✓ badge"
        );
        // All changed pixels stay inside the marked cell's top-left quadrant
        // (the ✓ badge sits opposite the favorite star).
        let w = width as usize;
        let h = plain.len() / 4 / w;
        let mut diff_min_x = usize::MAX;
        let mut diff_max_x = 0usize;
        let mut diff_min_y = usize::MAX;
        let mut diff_max_y = 0usize;
        let mut count = 0usize;
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 4;
                if plain[i..i + 4] != marked[i..i + 4] {
                    count += 1;
                    diff_min_x = diff_min_x.min(x);
                    diff_max_x = diff_max_x.max(x);
                    diff_min_y = diff_min_y.min(y);
                    diff_max_y = diff_max_y.max(y);
                }
            }
        }
        assert!(count > 0, "marked cell must show the ✓ badge");
        let x0 = cell1.x.max(0.0) as usize;
        let y0 = cell1.y.max(0.0) as usize;
        let x1 = ((cell1.x + cell1.w).ceil() as usize).min(w);
        let y1 = ((cell1.y + cell1.h).ceil() as usize).min(h);
        assert!(
            diff_min_x >= x0 && diff_max_x < x1 && diff_min_y >= y0 && diff_max_y < y1,
            "mark diff x {diff_min_x}..={diff_max_x} y {diff_min_y}..={diff_max_y} must stay inside cell {x0}..{x1} {y0}..{y1}"
        );
        assert!(
            diff_max_x < x0 + (x1 - x0) / 2,
            "mark badge must sit in the left half of the cell (max x {diff_max_x}, cell {x0}..{x1})"
        );
        assert!(
            diff_max_y < y0 + (y1 - y0) / 2,
            "mark badge must sit in the top half of the cell (max y {diff_max_y}, cell {y0}..{y1})"
        );
    }

    #[test]
    fn list_split_mark_marker_only_on_marked_row() {
        let Some((plain, width, row0, row1)) =
            render_media_select(crate::config::Preset::ListSplit, true, None)
        else {
            return;
        };
        let Some((marked, _, _, _)) =
            render_media_select(crate::config::Preset::ListSplit, true, Some(1))
        else {
            return;
        };
        assert_eq!(
            rect_bytes(&plain, width, row0),
            rect_bytes(&marked, width, row0),
            "unmarked list row must stay pixel-identical"
        );
        assert_ne!(
            rect_bytes(&plain, width, row1),
            rect_bytes(&marked, width, row1),
            "marked list row must show the ✓ marker"
        );
        // Every changed pixel is inside the second row (and thus inside the
        // list pane, not the preview).
        let w = width as usize;
        let h = plain.len() / 4 / w;
        let (mut min_x, mut max_x) = (usize::MAX, 0usize);
        let (mut min_y, mut max_y) = (usize::MAX, 0usize);
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 4;
                if plain[i..i + 4] != marked[i..i + 4] {
                    min_x = min_x.min(x);
                    max_x = max_x.max(x);
                    min_y = min_y.min(y);
                    max_y = max_y.max(y);
                }
            }
        }
        let x0 = row1.x.max(0.0) as usize;
        let y0 = row1.y.max(0.0) as usize;
        let x1 = ((row1.x + row1.w).ceil() as usize).min(w);
        let y1 = ((row1.y + row1.h).ceil() as usize).min(h);
        assert!(
            min_x >= x0 && max_x < x1 && min_y >= y0 && max_y < y1,
            "mark diff x {min_x}..={max_x} y {min_y}..={max_y} must stay inside row {x0}..{x1} {y0}..{y1}"
        );
        assert!(
            min_x < x0 + (x1 - x0) / 2,
            "✓ marker must sit near the row start (min x {min_x}, row {x0}..{x1})"
        );
    }
}
