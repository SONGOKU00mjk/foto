//! Geometry calculations and CPU rendering of the launcher surface.

use crate::app::App;
use crate::config::{Color as UiColor, Colors, Layout, Preset};
use crate::text::TextRenderer;
use fontdue::Font as DueFont;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use tiny_skia::{
    Color as SkColor, FillRule, Paint, Path, PathBuilder, Pixmap, PixmapMut, Rect, Stroke,
    Transform,
};

const KAPPA: f32 = 0.552_284_8;

/// Layout parameters for image grids coming from the `[images]` config.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ImageLayout {
    pub columns: usize,
    /// Width / height ratio of a grid cell.
    pub aspect: f32,
    pub show_captions: bool,
}

impl Default for ImageLayout {
    fn default() -> Self {
        ImageLayout {
            columns: 4,
            aspect: 1.0,
            show_captions: true,
        }
    }
}

/// Thumbnail data available to the renderer for the current frame.
pub struct MediaView<'a> {
    /// Grid/list thumbnails keyed by image path.
    pub grid: &'a HashMap<PathBuf, Arc<Pixmap>>,
    /// Larger preview image for the selected entry (split preview or inspect).
    pub preview: Option<&'a Arc<Pixmap>>,
    /// Natural dimensions discovered while decoding thumbnails.
    pub dimensions: &'a HashMap<PathBuf, (u32, u32)>,
    /// Icons for visible rows keyed by the entry's icon name or path.
    pub icons: &'a HashMap<String, std::sync::Arc<Pixmap>>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Geometry {
    pub logical_w: f32,
    pub logical_h: f32,
    pub rows: usize,
}

/// Compute logical surface size and the number of visible result rows.
pub fn compute_geometry(layout: &Layout, output_w: f32, output_h: f32) -> Geometry {
    let output_w = output_w.max(1.0);
    let output_h = output_h.max(1.0);
    let padding = layout.padding.max(0.0);
    let row_height = layout.row_height().max(1.0);
    let header_height = row_height;
    let lines = layout.lines.max(1);

    let logical_w = layout.width.resolve(output_w).round().clamp(1.0, output_w);

    let auto_height = padding * 2.0 + header_height + lines as f32 * row_height;
    let (logical_h, rows) = match layout.height {
        Some(dimension) => {
            let minimum = padding * 2.0 + header_height + row_height;
            let requested = dimension.resolve(output_h).round().clamp(1.0, output_h);
            let h = requested.max(minimum).min(output_h);
            let fit = (((h - padding * 2.0 - header_height) / row_height)
                .floor()
                .max(1.0)) as usize;
            (h, lines.min(fit))
        }
        None => {
            if auto_height <= output_h {
                (auto_height, lines)
            } else {
                let fit = (((output_h - padding * 2.0 - header_height) / row_height)
                    .floor()
                    .max(1.0)) as usize;
                let rows = lines.min(fit);
                (
                    (padding * 2.0 + header_height + rows as f32 * row_height).min(output_h),
                    rows,
                )
            }
        }
    };
    Geometry {
        logical_w: logical_w.max(1.0),
        logical_h: logical_h.max(1.0),
        rows,
    }
}

/// Compute the number of result rows that fit in an already-configured logical
/// surface size. The compositor may choose a size different from our request;
/// rendering must still use the size we were actually configured with.
pub fn geometry_for_size(layout: &Layout, logical_w: f32, logical_h: f32) -> Geometry {
    let padding = layout.padding.max(0.0);
    let row_height = layout.row_height().max(1.0);
    let header_height = row_height;
    let available = (logical_h - padding * 2.0 - header_height).max(0.0);
    let fit = (available / row_height).floor().max(1.0) as usize;
    let rows = fit.min(layout.lines.max(1)).max(1);
    Geometry {
        logical_w: logical_w.max(1.0),
        logical_h: logical_h.max(1.0),
        rows,
    }
}

pub(crate) fn rounded_rect_path(x: f32, y: f32, w: f32, h: f32, radius: f32) -> Option<Path> {
    if !(w > 0.0 && h > 0.0) {
        return None;
    }
    let r = radius.max(0.0).min(w / 2.0).min(h / 2.0);
    if r <= 0.0 {
        return Some(PathBuilder::from_rect(Rect::from_xywh(x, y, w, h)?));
    }
    let k = KAPPA * r;
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();
    pb.finish()
}

pub(crate) fn sk_color(color: UiColor) -> SkColor {
    SkColor::from_rgba8(color.r, color.g, color.b, color.a)
}

pub(crate) fn solid_paint(color: SkColor) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color(color);
    paint.anti_alias = true;
    paint
}

pub(crate) fn fill_round_rect(
    pm: &mut PixmapMut,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    radius: f32,
    color: SkColor,
) {
    if let Some(path) = rounded_rect_path(x, y, w, h, radius) {
        pm.fill_path(
            &path,
            &solid_paint(color),
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
}

/// Fill an axis-aligned rectangle on whole device pixels. Using a non-AA fill
/// avoids tiny-skia's hairline rasterizer (which has an assertion on certain
/// sub-pixel rectangle widths) and keeps 1px cursors/dividers crisp.
pub(crate) fn fill_pixel_rect(pm: &mut PixmapMut, x: f32, y: f32, w: f32, h: f32, color: SkColor) {
    let x = x.round();
    let y = y.round();
    let w = w.round().max(1.0);
    let h = h.round().max(1.0);
    if let Some(rect) = Rect::from_xywh(x, y, w, h) {
        let mut paint = solid_paint(color);
        paint.anti_alias = false;
        pm.fill_rect(rect, &paint, Transform::identity(), None);
    }
}

/// Key of the static panel background (everything painted before any content).
/// The renderer rebuilds the cached background whenever any input changes, so
/// direct field mutation by tests or callers can never leave a stale cache.
#[derive(Clone, Copy, PartialEq, Eq)]
struct PanelBackgroundKey {
    colors: Colors,
    background_opacity_bits: u32,
    border_width_bits: u32,
    border_radius_bits: u32,
    buffer_w: u32,
    buffer_h: u32,
}

/// Cached full-frame background (transparent clear + panel fill + border).
/// Rendering starts by blitting these bytes into the framebuffer, which
/// reproduces the previous per-frame paint commands bit for bit.
struct PanelBackground {
    key: PanelBackgroundKey,
    data: Vec<u8>,
}

/// Paint the empty panel background: transparent clear, rounded panel fill and
/// inner border. Kept as one function so the cached background and the
/// uncached fallback always produce identical pixels.
fn paint_panel_background(
    pm: &mut PixmapMut,
    colors: &Colors,
    bw: f32,
    bh: f32,
    radius: f32,
    border_width: f32,
    background_opacity: f32,
) {
    pm.fill(SkColor::TRANSPARENT);
    fill_round_rect(
        pm,
        0.0,
        0.0,
        bw,
        bh,
        radius,
        sk_color(colors.background.with_opacity(background_opacity)),
    );
    if border_width > 0.0 && radius >= 0.0 {
        let inset = (border_width / 2.0).min(bw / 2.0).min(bh / 2.0);
        if let Some(path) = rounded_rect_path(
            inset,
            inset,
            bw - inset * 2.0,
            bh - inset * 2.0,
            (radius - inset).max(0.0),
        ) {
            let stroke = Stroke {
                width: border_width,
                ..Stroke::default()
            };
            pm.stroke_path(
                &path,
                &solid_paint(sk_color(colors.border)),
                &stroke,
                Transform::identity(),
                None,
            );
        }
    }
}

pub struct Renderer {
    pub text: TextRenderer,
    pub colors: Colors,
    pub scale: f32,
    pub padding: f32,
    pub border_width: f32,
    pub border_radius: f32,
    pub background_opacity: f32,
    pub row_height: f32,
    pub header_height: f32,
    pub rows: usize,
    pub preset: Preset,
    pub image_layout: ImageLayout,
    pub logical_w: f32,
    pub logical_h: f32,
    pub buffer_w: u32,
    pub buffer_h: u32,
    pub pixmap: Pixmap,
    panel_background: Option<PanelBackground>,
}

impl Renderer {
    pub fn new(
        font: Arc<DueFont>,
        layout: &Layout,
        colors: &Colors,
        geo: &Geometry,
        scale: f32,
        image_layout: ImageLayout,
    ) -> Result<Renderer, String> {
        let scale = scale.max(0.1);
        let buffer_w = (geo.logical_w * scale).round().max(1.0) as u32;
        let buffer_h = (geo.logical_h * scale).round().max(1.0) as u32;
        let pixmap = Pixmap::new(buffer_w, buffer_h)
            .ok_or_else(|| format!("cannot allocate {buffer_w}x{buffer_h} framebuffer"))?;
        Ok(Renderer {
            text: TextRenderer::new(font, layout.font_size * scale),
            colors: *colors,
            scale,
            padding: layout.padding * scale,
            border_width: layout.border_width * scale,
            border_radius: layout.border_radius * scale,
            background_opacity: layout.background_opacity,
            row_height: layout.row_height() * scale,
            header_height: layout.row_height() * scale,
            rows: geo.rows,
            preset: layout.preset,
            image_layout,
            logical_w: geo.logical_w,
            logical_h: geo.logical_h,
            buffer_w,
            buffer_h,
            pixmap,
            panel_background: None,
        })
    }

    pub fn render(&mut self, app: &App, media: Option<&MediaView>) {
        let colors = self.colors;
        let scale = self.scale;
        let bw = self.buffer_w as f32;
        let bh = self.buffer_h as f32;
        let pad = self.padding;
        let header_height = self.header_height;
        let row_height = self.row_height;
        let radius = self.border_radius.min(bw.min(bh) / 2.0);

        // The panel background (transparent clear, rounded panel fill and inner
        // border) only depends on the renderer's immutable configuration, so
        // paint it once and memcpy the cached bytes into the framebuffer on
        // later frames. The key is recomputed every frame so direct field
        // writes still invalidate the cache.
        let key = PanelBackgroundKey {
            colors,
            background_opacity_bits: self.background_opacity.to_bits(),
            border_width_bits: self.border_width.to_bits(),
            border_radius_bits: self.border_radius.to_bits(),
            buffer_w: self.buffer_w,
            buffer_h: self.buffer_h,
        };
        let framebuffer_matches =
            self.pixmap.width() == self.buffer_w && self.pixmap.height() == self.buffer_h;
        let mut reused = false;
        if framebuffer_matches {
            if let Some(bg) = &self.panel_background {
                if bg.key == key && bg.data.len() == self.pixmap.data().len() {
                    self.pixmap.data_mut().copy_from_slice(&bg.data);
                    reused = true;
                }
            }
        }
        if !reused {
            self.panel_background = None;
            if framebuffer_matches {
                if let Some(mut bg_pixmap) = Pixmap::new(self.buffer_w, self.buffer_h) {
                    paint_panel_background(
                        &mut bg_pixmap.as_mut(),
                        &colors,
                        bw,
                        bh,
                        radius,
                        self.border_width,
                        self.background_opacity,
                    );
                    let data = bg_pixmap.take();
                    self.pixmap.data_mut().copy_from_slice(&data);
                    self.panel_background = Some(PanelBackground { key, data });
                    reused = true;
                }
            }
            if !reused {
                // Either the framebuffer was replaced externally or the cache
                // allocation failed; paint the background directly.
                let mut pm = self.pixmap.as_mut();
                paint_panel_background(
                    &mut pm,
                    &colors,
                    bw,
                    bh,
                    radius,
                    self.border_width,
                    self.background_opacity,
                );
            }
        }

        let mut pm = self.pixmap.as_mut();

        let ascent = self.text.ascent();
        let descent = self.text.descent();
        let line_box = ascent - descent;
        let baseline = pad + (header_height - line_box) / 2.0 + ascent;
        let font_size = self.text.px();

        // Prompt and input line.
        let text_x = pad;
        let header_baseline = baseline;
        let mut input_x = text_x;
        if !app.prompt.is_empty() {
            let max_prompt = (bw - pad - text_x).max(0.0);
            let prompt_width = self.text.draw_text(
                &mut pm,
                text_x,
                header_baseline,
                &app.prompt,
                colors.foreground,
                colors.highlight,
                &[],
                max_prompt,
            );
            input_x += prompt_width + (font_size * 0.45).max(2.0);
        }

        let cursor_width = (1.5 * scale).max(1.0);
        // Optional mode-switcher strip on the right side of the header.
        let tabs_gap = (font_size * 0.6).max(4.0);
        let tab_widths: Vec<f32> = app
            .mode_tabs
            .iter()
            .map(|label| self.text.text_width(label))
            .collect();
        let tabs_width = if tab_widths.is_empty() {
            0.0
        } else {
            tab_widths.iter().sum::<f32>() + tabs_gap * (tab_widths.len() - 1) as f32
        };
        let tabs_x = bw - pad - tabs_width;
        let show_tabs = !app.mode_tabs.is_empty() && tabs_x > input_x + (bw - pad - text_x) * 0.35;
        let input_right = if show_tabs {
            (tabs_x - tabs_gap).max(input_x)
        } else {
            bw - pad
        };
        let input_available = (input_right - input_x - cursor_width).max(0.0);
        let display_input = if app.password {
            "•".repeat(app.input.chars().count())
        } else {
            app.input.clone()
        };
        let mut shown_input = display_input;
        // Show the tail of long queries so the cursor is always visible.
        if self.text.text_width(&shown_input) > input_available && input_available > 0.0 {
            let chars: Vec<char> = shown_input.chars().collect();
            let mut start = 0usize;
            while start < chars.len() {
                let candidate: String = chars[start..].iter().collect();
                if self.text.text_width(&candidate) <= input_available {
                    shown_input = candidate;
                    break;
                }
                start += 1;
            }
            if start >= chars.len() {
                shown_input.clear();
            }
        }
        let input_width = if shown_input.is_empty() {
            0.0
        } else {
            self.text.draw_text(
                &mut pm,
                input_x,
                header_baseline,
                &shown_input,
                colors.foreground,
                colors.highlight,
                &[],
                input_available,
            )
        };
        let cursor_x = (input_x + input_width).min((input_right - cursor_width).max(pad));
        let cursor_height = (font_size * 1.15).min(header_height);
        let cursor_y = pad + (header_height - cursor_height) / 2.0;
        fill_pixel_rect(
            &mut pm,
            cursor_x,
            cursor_y,
            cursor_width,
            cursor_height,
            sk_color(colors.foreground),
        );
        if show_tabs {
            let mut tab_x = tabs_x;
            for (index, (label, width)) in app.mode_tabs.iter().zip(tab_widths.iter()).enumerate() {
                let color = if index == app.mode_tab_index {
                    colors.highlight
                } else {
                    colors.foreground.with_opacity(0.5)
                };
                self.text.draw_text(
                    &mut pm,
                    tab_x,
                    header_baseline,
                    label,
                    color,
                    colors.highlight,
                    &[],
                    *width + 1.0,
                );
                tab_x += width + tabs_gap;
            }
        }

        // Subtle separator between input and results.
        fill_pixel_rect(
            &mut pm,
            pad,
            pad + header_height,
            (bw - pad * 2.0).max(1.0),
            (1.0 * scale).max(1.0),
            sk_color(colors.border.with_opacity(0.55)),
        );

        let _ = pm;
        if let Some(view) = media {
            if self.render_media_content(app, view) {
                return;
            }
        }
        let mut pm = self.pixmap.as_mut();

        // Result rows.
        let list_top = pad + header_height;
        let (start, mut end) = app.window();
        end = end.min(start + self.rows).min(app.rows.len());
        let selection_x = pad * 0.5;
        let selection_w = bw - selection_x * 2.0;
        let marker_width = if app.multi_select {
            self.text.text_width("✓ ")
        } else {
            0.0
        };
        for (offset, row_index) in (start..end).enumerate() {
            let row = &app.rows[row_index];
            let Some(entry) = app.entries.get(row.entry) else {
                continue;
            };
            let row_top = list_top + offset as f32 * row_height;
            let selected = app.selected == Some(row_index);
            if selected {
                fill_round_rect(
                    &mut pm,
                    selection_x,
                    row_top + 2.0 * scale,
                    selection_w,
                    (row_height - 4.0 * scale).max(0.0),
                    radius.min(row_height / 2.0),
                    sk_color(colors.selection_background),
                );
            }
            let baseline = row_top + (row_height - line_box) / 2.0 + ascent;
            let normal_color = if selected {
                colors.selection_foreground
            } else if !entry.selectable {
                colors.foreground.with_opacity(0.55)
            } else {
                colors.foreground
            };
            let mut content_x = pad;
            if app.multi_select {
                let marker = if app.is_marked(row.entry) { "✓" } else { "" };
                if !marker.is_empty() {
                    self.text.draw_text(
                        &mut pm,
                        content_x,
                        baseline,
                        marker,
                        if selected {
                            colors.selection_foreground
                        } else {
                            colors.highlight
                        },
                        colors.highlight,
                        &[],
                        marker_width,
                    );
                }
                content_x += marker_width;
            }
            if let Some(view) = media {
                if let Some(icon_name) = &entry.icon {
                    if let Some(icon) = view.icons.get(icon_name) {
                        let icon_size = (row_height * 0.72).max(1.0);
                        let inset = ((row_height - icon_size) / 2.0).max(0.0);
                        crate::ui_media::draw_fitted(
                            &mut pm,
                            icon,
                            content_x,
                            row_top + inset,
                            icon_size,
                            icon_size,
                        );
                        content_x += icon_size + (4.0 * scale).max(2.0);
                    }
                }
            }
            if app.show_mode_badges {
                let badge = format!("[{}]", entry.origin.as_str());
                let badge_color = if selected {
                    colors.selection_foreground.with_opacity(0.85)
                } else {
                    colors.highlight
                };
                let badge_width = self.text.draw_text(
                    &mut pm,
                    content_x,
                    baseline,
                    &badge,
                    badge_color,
                    colors.highlight,
                    &[],
                    (bw - pad - content_x).max(0.0),
                );
                content_x += badge_width + (4.0 * scale).max(2.0);
            }
            let max_text_width = (bw - pad - content_x).max(0.0);
            self.text.draw_text(
                &mut pm,
                content_x,
                baseline,
                &entry.text,
                normal_color,
                colors.highlight,
                &row.positions,
                max_text_width,
            );
        }

        // Scroll indicator when the filtered list is longer than the viewport.
        if app.rows.len() > self.rows && self.rows > 0 {
            let track_x = bw - (4.0 * scale).max(2.0) - (scale * 1.5).max(1.0);
            let track_y = list_top;
            let track_h = (row_height * self.rows as f32).min(bh - list_top).max(0.0);
            let visible_fraction = self.rows as f32 / app.rows.len() as f32;
            let thumb_h = (track_h * visible_fraction).max(6.0 * scale).min(track_h);
            let max_scroll = app.rows.len().saturating_sub(self.rows).max(1) as f32;
            let progress = (app.scroll.min(app.rows.len().saturating_sub(self.rows)) as f32
                / max_scroll)
                .clamp(0.0, 1.0);
            let thumb_y = track_y + (track_h - thumb_h) * progress;
            fill_round_rect(
                &mut pm,
                track_x,
                thumb_y,
                (2.0 * scale).max(1.0),
                thumb_h,
                (1.0 * scale).max(0.5),
                sk_color(colors.border),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Dimension;

    #[test]
    fn geometry_uses_percent_width_and_auto_height() {
        let layout = Layout::default();
        let geo = compute_geometry(&layout, 1920.0, 1080.0);
        assert_eq!(geo.logical_w, 960.0);
        assert_eq!(geo.rows, 8);
        let expected = 12.0 * 2.0 + layout.row_height() * 9.0;
        assert!((geo.logical_h - expected).abs() < 0.01);
    }

    #[test]
    fn geometry_respects_fixed_height_and_limits_rows() {
        let layout = Layout {
            width: Dimension::Px(800.0),
            height: Some(Dimension::Px(200.0)),
            ..Layout::default()
        };
        let geo = compute_geometry(&layout, 1920.0, 1080.0);
        assert_eq!(geo.logical_w, 800.0);
        assert_eq!(geo.logical_h, 200.0);
        let header = layout.row_height();
        let fit = ((200.0 - 24.0 - header) / header).floor() as usize;
        assert_eq!(geo.rows, layout.lines.min(fit));
    }

    #[test]
    fn geometry_clamps_to_output() {
        let layout = Layout {
            width: Dimension::Percent(150.0),
            lines: 1000,
            ..Layout::default()
        };
        let geo = compute_geometry(&layout, 1280.0, 720.0);
        assert_eq!(geo.logical_w, 1280.0);
        assert!(geo.logical_h <= 720.0);
        assert!(geo.rows >= 1);
    }

    #[test]
    fn rounded_rect_handles_degenerate_inputs() {
        assert!(rounded_rect_path(0.0, 0.0, 0.0, 10.0, 4.0).is_none());
        let path = rounded_rect_path(1.0, 2.0, 100.0, 40.0, 8.0).unwrap();
        assert!(!path.is_empty());
        let square = rounded_rect_path(0.0, 0.0, 10.0, 10.0, 0.0).unwrap();
        assert!(!square.is_empty());
    }

    fn cached_renderer(colors: &Colors, layout: &Layout) -> Option<Renderer> {
        let font = crate::text::load_font("monospace").ok()?;
        let geo = compute_geometry(layout, 960.0, 1080.0);
        Renderer::new(font, layout, colors, &geo, 1.0, ImageLayout::default()).ok()
    }

    #[test]
    fn cached_panel_background_matches_uncached_render() {
        let app = crate::app::App::new(
            crate::entry::ModeId::Dmenu,
            vec![crate::entry::Entry::simple(
                "alpha",
                crate::entry::ModeId::Dmenu,
            )],
            crate::app::Settings::default(),
        );
        let layout = Layout::default();
        let colors = Colors::default();
        let Some(mut renderer) = cached_renderer(&colors, &layout) else {
            return;
        };

        // First render paints and caches the background.
        renderer.render(&app, None);
        let first = renderer.pixmap.data().to_vec();

        // A second render must reproduce the first byte for byte.
        renderer.render(&app, None);
        assert_eq!(renderer.pixmap.data(), first.as_slice());

        // Rendering with the cache bypassed must match the cached frames.
        renderer.panel_background = None;
        renderer.render(&app, None);
        assert_eq!(renderer.pixmap.data(), first.as_slice());
        assert!(renderer.panel_background.is_some());

        // Changing a panel field must invalidate and repaint identically to a
        // fresh renderer with the new field value.
        renderer.background_opacity = 0.4;
        renderer.render(&app, None);
        let translucent = renderer.pixmap.data().to_vec();
        let layout = Layout {
            background_opacity: 0.4,
            ..Layout::default()
        };
        let Some(mut fresh) = cached_renderer(&colors, &layout) else {
            return;
        };
        fresh.render(&app, None);
        assert_eq!(fresh.pixmap.data(), translucent.as_slice());

        // Transparent corners: opacity 0 must leave the rounded corners clear.
        renderer.background_opacity = 0.0;
        renderer.render(&app, None);
        assert_eq!(&renderer.pixmap.data()[..4], &[0, 0, 0, 0]);
    }

    #[test]
    fn cached_panel_background_handles_border_and_radius_variants() {
        let app = crate::app::App::new(
            crate::entry::ModeId::Dmenu,
            Vec::new(),
            crate::app::Settings::default(),
        );
        let colors = Colors {
            background: crate::config::Color::rgba(0x40, 0x20, 0x10, 0xff),
            border: crate::config::Color::rgba(0xaa, 0xbb, 0xcc, 0xff),
            ..Colors::default()
        };
        for (border_width, border_radius) in [(0.0, 8.0), (2.0, 0.0), (3.0, 12.0)] {
            let layout = Layout {
                border_width,
                border_radius,
                ..Layout::default()
            };
            let Some(mut renderer) = cached_renderer(&colors, &layout) else {
                return;
            };
            renderer.render(&app, None);
            let cached = renderer.pixmap.data().to_vec();
            renderer.panel_background = None;
            renderer.render(&app, None);
            assert_eq!(
                renderer.pixmap.data(),
                cached.as_slice(),
                "border_width={border_width} border_radius={border_radius}"
            );
        }
    }
}
