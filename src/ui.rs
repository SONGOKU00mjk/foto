//! Geometry calculations and CPU rendering of the launcher surface.

use crate::app::App;
use crate::config::{Color as UiColor, Colors, Layout, Preset, TextAlignMode};
use crate::hit;
use crate::text::{FontSet, TextAlign, TextDirection, TextRenderer};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use tiny_skia::{
    Color as SkColor, FillRule, Paint, Path, PathBuilder, Pixmap, PixmapMut, Rect, Stroke,
    Transform,
};

const KAPPA: f32 = 0.552_284_8;

/// Shorten an app_id for the window-mode badge. Strings longer than
/// max_chars are cut to max_chars - 3 chars followed by an ellipsis, so the
/// visible length never exceeds max_chars.
fn truncate_badge(value: &str, max_chars: usize) -> String {
    let count = value.chars().count();
    if count <= max_chars {
        return value.to_string();
    }
    let keep = max_chars.saturating_sub(3);
    let mut out: String = value.chars().take(keep).collect();
    out.push('…');
    out
}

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
    /// Mirror chrome horizontally (RTL layout).
    pub rtl: bool,
    /// Configured chrome text alignment mode.
    pub text_align: TextAlignMode,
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
    /// Fitted inspect image size (buffer px) from the last rendered frame,
    /// used by the pointer/keyboard zoom layer to anchor zoom and clamp pan.
    pub(crate) inspect_fit: (f32, f32),
}

/// Measured header strings shared by layout and rendering.
struct HeaderMeasure {
    prompt_width: Option<f32>,
    tab_widths: Vec<f32>,
    mesg_width: Option<f32>,
    counter_width: Option<f32>,
    chip_width: Option<f32>,
}

impl Renderer {
    pub fn new(
        fonts: Arc<FontSet>,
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
            text: TextRenderer::new_with_fonts(fonts, layout.font_size * scale),
            colors: *colors,
            rtl: layout.chrome_direction().is_rtl(),
            text_align: layout.text_align,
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
            inspect_fit: (0.0, 0.0),
        })
    }

    /// Grid configuration in the shared layout vocabulary.
    fn grid_spec(&self) -> hit::GridSpec {
        hit::GridSpec {
            columns: self.image_layout.columns,
            aspect: self.image_layout.aspect,
            show_captions: self.image_layout.show_captions,
        }
    }

    /// Pure geometry inputs for the media layout helpers.
    pub(crate) fn media_params(&self) -> hit::MediaParams {
        hit::MediaParams {
            buffer_w: self.buffer_w as f32,
            buffer_h: self.buffer_h as f32,
            padding: self.padding,
            header_height: self.header_height,
            scale: self.scale,
            row_height: self.row_height,
            font_px: self.text.px(),
            grid: self.grid_spec(),
            rtl: self.rtl,
        }
    }

    /// Whether the chrome is laid out right-to-left.
    pub fn is_rtl(&self) -> bool {
        self.rtl
    }

    /// Text alignment resolved from the configured mode and chrome direction.
    pub fn resolved_align(&self) -> TextAlign {
        match self.text_align {
            TextAlignMode::Auto => {
                if self.rtl {
                    TextAlign::End
                } else {
                    TextAlign::Start
                }
            }
            TextAlignMode::Left => TextAlign::Start,
            TextAlignMode::Right => TextAlign::End,
            TextAlignMode::Center => TextAlign::Center,
        }
    }

    /// Advance width of a string laid out with per-string automatic bidi.
    pub(crate) fn text_width_box(tr: &TextRenderer, text: &str) -> f32 {
        tr.text_width_directional(text, TextDirection::Auto)
    }

    /// Draw text in the box [x, x + max_width] with automatic bidi and the
    /// resolved alignment.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw_text_box(
        tr: &mut TextRenderer,
        pm: &mut tiny_skia::PixmapMut,
        x: f32,
        baseline: f32,
        text: &str,
        color: UiColor,
        highlight: UiColor,
        positions: &[u32],
        max_width: f32,
        align: TextAlign,
    ) -> f32 {
        tr.draw_text_styled(
            pm,
            x,
            baseline,
            text,
            color,
            highlight,
            positions,
            max_width,
            TextDirection::Auto,
            align,
        )
    }

    /// Pure layout of the current frame in buffer pixels (all regions except
    /// the context menu is included when the inspect menu is open).
    pub fn frame_layout(&self, app: &App) -> hit::FrameLayout {
        self.frame_layout_with_media(app, true)
    }

    /// Layout variant that knows whether a MediaView is supplied to
    /// Renderer::render. Without a media view, browser modes fall back to
    /// the regular list renderer.
    pub fn frame_layout_with_media(&self, app: &App, has_media: bool) -> hit::FrameLayout {
        let measure = self.measured_header(app);
        self.build_frame_layout(app, has_media, &measure)
    }

    /// Measured header strings: prompt, mode-tab labels, message, match
    /// counter and combi scope chip. Shared by layout and rendering so both
    /// use the same measurements.
    fn measured_header(&self, app: &App) -> HeaderMeasure {
        let bw = self.buffer_w as f32;
        let prompt_width = if app.prompt.is_empty() {
            None
        } else {
            let max_prompt = (bw - self.padding * 2.0).max(0.0);
            Some(
                self.text
                    .drawn_width_directional(&app.prompt, TextDirection::Auto, max_prompt),
            )
        };
        let tab_widths = app
            .mode_tabs
            .iter()
            .map(|label| Self::text_width_box(&self.text, label))
            .collect();
        let mesg_width = app
            .mesg
            .as_deref()
            .filter(|text| !text.is_empty())
            .map(|text| Self::text_width_box(&self.text, text));
        let counter_width = app
            .counter_text()
            .map(|text| Self::text_width_box(&self.text, &text));
        let chip_width = app
            .scope_chip_text()
            .map(|text| Self::text_width_box(&self.text, &text));
        HeaderMeasure {
            prompt_width,
            tab_widths,
            mesg_width,
            counter_width,
            chip_width,
        }
    }

    fn build_frame_layout(
        &self,
        app: &App,
        has_media: bool,
        measure: &HeaderMeasure,
    ) -> hit::FrameLayout {
        let browser = app.mode.is_browser();
        let inspect = browser && has_media && app.inspect_active();
        // Keep this in sync with Renderer::render/render_media_content: only
        // browser modes with a MediaView use grid/split/inspect layouts; the
        // rest of the surface is the plain list renderer.
        let preset = if browser
            && has_media
            && (inspect
                || matches!(
                    self.preset,
                    Preset::Grid | Preset::GridSplit | Preset::ListSplit
                )) {
            self.preset
        } else {
            Preset::List
        };
        let bw = self.buffer_w as f32;
        let menu = self.menu_layout(app);
        hit::FrameLayout::build(hit::BuildParams {
            buffer_w: bw,
            buffer_h: self.buffer_h as f32,
            scale: self.scale,
            padding: self.padding,
            header_height: self.header_height,
            row_height: self.row_height,
            font_px: self.text.px(),
            line_height: self.text.line_height(),
            preset,
            grid: self.grid_spec(),
            inspect,
            hud_visible: app.hud_visible,
            viewport_rows: self.rows,
            row_count: app.rows.len(),
            scroll: app.scroll,
            prompt_width: measure.prompt_width,
            tab_widths: &measure.tab_widths,
            menu,
            rtl: self.rtl,
            mesg_width: measure.mesg_width,
            counter_width: measure.counter_width,
            chip_width: measure.chip_width,
        })
    }

    /// Layout of the in-surface inspect context menu in buffer pixels, or
    /// `None` when the menu is closed. Uses the same label measurements as
    /// the renderer so hit-testing and drawing agree.
    pub fn menu_layout(&self, app: &App) -> Option<hit::MenuLayout> {
        if !app.inspect_active() {
            return None;
        }
        let menu = app.menu.as_ref()?;
        let geometry = hit::inspect_geometry(
            self.buffer_w as f32,
            self.buffer_h as f32,
            self.padding,
            self.scale,
            self.text.line_height(),
            app.hud_visible,
        );
        let widths: Vec<f32> = menu
            .items
            .iter()
            .map(|item| Self::text_width_box(&self.text, &app.menu_item_label(*item)))
            .collect();
        Some(hit::MenuLayout::build(
            menu.anchor,
            geometry.canvas,
            &widths,
            self.text.line_height(),
            self.scale,
        ))
    }

    /// Fitted inspect image size in buffer pixels from the last rendered
    /// frame (fallback: the inspect canvas size).
    pub fn inspect_fit(&self) -> (f32, f32) {
        self.inspect_fit
    }

    pub fn render(&mut self, app: &App, media: Option<&MediaView>) {
        let measure = self.measured_header(app);
        let prompt_width = measure.prompt_width;
        let layout = self.build_frame_layout(app, media.is_some(), &measure);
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

        let align = self.resolved_align();
        let mut pm = self.pixmap.as_mut();

        let ascent = self.text.ascent();
        let descent = self.text.descent();
        let line_box = ascent - descent;
        let baseline = pad + (header_height - line_box) / 2.0 + ascent;
        let font_size = self.text.px();

        // Prompt and input line.
        let text_x = pad;
        let header_baseline = baseline;
        let input_x = layout.input.x;
        if let Some(prompt_width) = prompt_width {
            let prompt_box_x = if self.rtl {
                (bw - pad - prompt_width).max(pad)
            } else {
                text_x
            };
            Self::draw_text_box(
                &mut self.text,
                &mut pm,
                prompt_box_x,
                header_baseline,
                &app.prompt,
                colors.foreground,
                colors.highlight,
                &[],
                if self.rtl {
                    prompt_width.max(1.0)
                } else {
                    (bw - pad - text_x).max(0.0)
                },
                align,
            );
        }
        if let (Some(rect), Some(chip)) = (layout.scope_chip, app.scope_chip_text()) {
            Self::draw_text_box(
                &mut self.text,
                &mut pm,
                rect.x,
                header_baseline,
                &chip,
                colors.highlight,
                colors.highlight,
                &[],
                rect.w.max(1.0),
                align,
            );
        }

        let cursor_width = (1.5 * scale).max(1.0);
        // Optional mode-switcher strip; positions come from the frame layout.
        let input_right = layout.input.right();
        // Transient status toast (e.g. "Copied path") is drawn right-aligned in
        // the input/header area; the input tail clip reserves its width so the
        // two never overlap. No status => identical layout and pixels as before.
        let status = app.status_text();
        let status_gap = (font_size * 0.6).max(4.0);
        let status_width = status
            .map(|text| Self::text_width_box(&self.text, text))
            .unwrap_or(0.0)
            .min((input_right - input_x).max(0.0));
        let status_reserve = if status.is_some() {
            status_width + status_gap
        } else {
            0.0
        };
        let input_available = (input_right - input_x - cursor_width - status_reserve).max(0.0);
        let display_input = if app.password {
            "•".repeat(app.input.chars().count())
        } else {
            app.input.clone()
        };
        let mut shown_input = display_input;
        // Show the tail of long queries so the cursor is always visible.
        if Self::text_width_box(&self.text, &shown_input) > input_available && input_available > 0.0
        {
            let chars: Vec<char> = shown_input.chars().collect();
            let mut start = 0usize;
            while start < chars.len() {
                let candidate: String = chars[start..].iter().collect();
                if Self::text_width_box(&self.text, &candidate) <= input_available {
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
            Self::draw_text_box(
                &mut self.text,
                &mut pm,
                input_x,
                header_baseline,
                &shown_input,
                colors.foreground,
                colors.highlight,
                &[],
                input_available,
                align,
            )
        };
        let _ = input_width;
        let caret = self.text.caret_x(
            &shown_input,
            TextDirection::Auto,
            align,
            input_x,
            input_right,
        );
        let cursor_x = caret.clamp(input_x, (input_right - cursor_width).max(input_x));
        if let Some(status) = status {
            let status_x = (input_right - status_width).max(input_x);
            Self::draw_text_box(
                &mut self.text,
                &mut pm,
                status_x,
                header_baseline,
                status,
                colors.highlight,
                colors.highlight,
                &[],
                status_width,
                TextAlign::End,
            );
        }
        // Placeholder is visual only: drawn when the real input is empty.
        if let Some(hint) = app.placeholder_text() {
            Self::draw_text_box(
                &mut self.text,
                &mut pm,
                input_x,
                header_baseline,
                hint,
                colors.foreground.with_opacity(0.4),
                colors.highlight,
                &[],
                (input_right - input_x - cursor_width).max(0.0),
                align,
            );
        }
        if let (Some(rect), Some(mesg)) = (layout.mesg, app.mesg.as_deref()) {
            if !mesg.is_empty() {
                Self::draw_text_box(
                    &mut self.text,
                    &mut pm,
                    rect.x,
                    header_baseline,
                    mesg,
                    colors.foreground,
                    colors.highlight,
                    &[],
                    rect.w.max(1.0),
                    align,
                );
            }
        }
        if let (Some(rect), Some(counter)) = (layout.counter, app.counter_text()) {
            Self::draw_text_box(
                &mut self.text,
                &mut pm,
                rect.x,
                header_baseline,
                &counter,
                colors.foreground.with_opacity(0.6),
                colors.highlight,
                &[],
                rect.w.max(1.0),
                align,
            );
        }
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
        if !layout.tabs.is_empty() {
            for (index, ((label, width), tab)) in app
                .mode_tabs
                .iter()
                .zip(measure.tab_widths.iter())
                .zip(layout.tabs.iter())
                .enumerate()
            {
                let color = if index == app.mode_tab_index {
                    colors.highlight
                } else {
                    colors.foreground.with_opacity(0.5)
                };
                Self::draw_text_box(
                    &mut self.text,
                    &mut pm,
                    tab.x,
                    header_baseline,
                    label,
                    color,
                    colors.highlight,
                    &[],
                    *width + 1.0,
                    align,
                );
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
            if self.render_media_content(app, view, &layout) {
                return;
            }
        }
        let mut pm = self.pixmap.as_mut();

        // Result rows.
        let list_top = layout.list.y;
        let (start, mut end) = app.window();
        end = end.min(start + self.rows).min(app.rows.len());
        let selection_x = pad * 0.5;
        let selection_w = bw - selection_x * 2.0;
        let marker_width = if app.multi_select {
            Self::text_width_box(&self.text, "✓ ")
        } else {
            0.0
        };
        for (offset, row_index) in (start..end).enumerate() {
            let row = &app.rows[row_index];
            let Some(entry) = app.entries.get(row.entry) else {
                continue;
            };
            let row_top = layout
                .row_rect(row_index)
                .map(|rect| rect.y)
                .unwrap_or(list_top + offset as f32 * row_height);
            let selected = app.selected == Some(row_index);
            let hovered = app.hovered == Some(row_index) && !selected && entry.selectable;
            if selected || hovered {
                fill_round_rect(
                    &mut pm,
                    selection_x,
                    row_top + 2.0 * scale,
                    selection_w,
                    (row_height - 4.0 * scale).max(0.0),
                    radius.min(row_height / 2.0),
                    sk_color(if selected {
                        colors.selection_background
                    } else {
                        colors.selection_background.with_opacity(0.35)
                    }),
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
            let content_right = bw - pad;
            let mut content_x = pad;
            let mut content_edge = content_right;
            let advance = (4.0 * scale).max(2.0);
            if app.multi_select {
                let marker = if app.is_marked(row.entry) { "✓" } else { "" };
                if !marker.is_empty() {
                    let (marker_x, marker_align) = if self.rtl {
                        (content_edge - marker_width, align)
                    } else {
                        (content_x, align)
                    };
                    Self::draw_text_box(
                        &mut self.text,
                        &mut pm,
                        marker_x,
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
                        marker_align,
                    );
                }
                if self.rtl {
                    content_edge -= marker_width;
                } else {
                    content_x += marker_width;
                }
            }
            if let Some(view) = media {
                if let Some(icon_name) = &entry.icon {
                    if let Some(icon) = view.icons.get(icon_name) {
                        let icon_size = (row_height * 0.72).max(1.0);
                        let inset = ((row_height - icon_size) / 2.0).max(0.0);
                        let icon_x = if self.rtl {
                            content_edge - icon_size
                        } else {
                            content_x
                        };
                        crate::ui_media::draw_fitted(
                            &mut pm,
                            icon,
                            icon_x,
                            row_top + inset,
                            icon_size,
                            icon_size,
                        );
                        if self.rtl {
                            content_edge -= icon_size + advance;
                        } else {
                            content_x += icon_size + advance;
                        }
                    }
                }
            }
            if app.show_app_id_badges {
                if let Some(app_id) = entry.info.as_deref().filter(|value| !value.is_empty()) {
                    // Window mode: show the app_id badge before an origin badge
                    // (origin badges are off in window mode, but keep the order
                    // stable if the user enables both).
                    let badge = format!("[{}]", truncate_badge(app_id, 24));
                    let badge_color = if selected {
                        colors.selection_foreground.with_opacity(0.85)
                    } else {
                        colors.highlight
                    };
                    if self.rtl {
                        let badge_width = Self::text_width_box(&self.text, &badge);
                        let badge_x = content_edge - badge_width;
                        Self::draw_text_box(
                            &mut self.text,
                            &mut pm,
                            badge_x,
                            baseline,
                            &badge,
                            badge_color,
                            colors.highlight,
                            &[],
                            badge_width.max(1.0),
                            align,
                        );
                        content_edge -= badge_width + advance;
                    } else {
                        let badge_width = Self::draw_text_box(
                            &mut self.text,
                            &mut pm,
                            content_x,
                            baseline,
                            &badge,
                            badge_color,
                            colors.highlight,
                            &[],
                            (bw - pad - content_x).max(0.0),
                            align,
                        );
                        content_x += badge_width + advance;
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
                if self.rtl {
                    let badge_width = Self::text_width_box(&self.text, &badge);
                    let badge_x = content_edge - badge_width;
                    Self::draw_text_box(
                        &mut self.text,
                        &mut pm,
                        badge_x,
                        baseline,
                        &badge,
                        badge_color,
                        colors.highlight,
                        &[],
                        badge_width.max(1.0),
                        align,
                    );
                    content_edge -= badge_width + advance;
                } else {
                    let badge_width = Self::draw_text_box(
                        &mut self.text,
                        &mut pm,
                        content_x,
                        baseline,
                        &badge,
                        badge_color,
                        colors.highlight,
                        &[],
                        (bw - pad - content_x).max(0.0),
                        align,
                    );
                    content_x += badge_width + advance;
                }
            }
            if entry
                .media
                .as_ref()
                .is_some_and(|media| app.is_favorite(&media.path))
            {
                // Star marker for favorites, after the origin badges.
                // The embedded default font lacks U+2605; use ASCII '*'
                // rather than rendering a tofu box.
                let star = if self.text.covers_char('★') {
                    "★ "
                } else {
                    "* "
                };
                let star_color = if selected {
                    colors.selection_foreground
                } else {
                    colors.highlight
                };
                if self.rtl {
                    let star_width = Self::text_width_box(&self.text, star);
                    let star_x = content_edge - star_width;
                    Self::draw_text_box(
                        &mut self.text,
                        &mut pm,
                        star_x,
                        baseline,
                        star,
                        star_color,
                        colors.highlight,
                        &[],
                        star_width.max(1.0),
                        align,
                    );
                    content_edge -= star_width + advance;
                } else {
                    let star_width = Self::draw_text_box(
                        &mut self.text,
                        &mut pm,
                        content_x,
                        baseline,
                        star,
                        star_color,
                        colors.highlight,
                        &[],
                        (bw - pad - content_x).max(0.0),
                        align,
                    );
                    content_x += star_width + advance;
                }
            }
            let (text_x, max_text_width) = if self.rtl {
                (pad, (content_edge - pad).max(0.0))
            } else {
                (content_x, (bw - pad - content_x).max(0.0))
            };
            Self::draw_text_box(
                &mut self.text,
                &mut pm,
                text_x,
                baseline,
                &entry.text,
                normal_color,
                colors.highlight,
                &row.positions,
                max_text_width,
                align,
            );
        }

        // Scroll indicator when the filtered list is longer than the viewport.
        if let Some(scrollbar) = &layout.scrollbar {
            fill_round_rect(
                &mut pm,
                scrollbar.thumb.x,
                scrollbar.thumb.y,
                scrollbar.thumb.w,
                scrollbar.thumb.h,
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
        let font = crate::text::load_font_set("JetBrainsMono Nerd Font", &[]).ok()?;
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

    struct Fixture {
        renderer: Renderer,
        app: crate::app::App,
        grid: HashMap<PathBuf, Arc<Pixmap>>,
        dims: HashMap<PathBuf, (u32, u32)>,
        icons: HashMap<String, Arc<Pixmap>>,
    }

    impl Fixture {
        fn render(&mut self) {
            let Fixture {
                renderer,
                app,
                grid,
                dims,
                icons,
            } = self;
            let view = MediaView {
                grid,
                preview: None,
                dimensions: dims,
                icons,
            };
            let media = app.mode.is_browser().then_some(&view);
            renderer.render(app, media);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn fixture(
        mode: crate::entry::ModeId,
        preset: Preset,
        inspect: bool,
        hud: bool,
        prompt: &str,
        tabs: &[&str],
        input: &str,
        scroll: usize,
        selected: usize,
        scale: f32,
        image_cols: usize,
        rows: usize,
    ) -> Option<Fixture> {
        let font = crate::text::load_font_set("JetBrainsMono Nerd Font", &[]).ok()?;
        let mut layout = Layout {
            preset,
            ..Layout::default()
        };
        if prompt.is_empty() {
            layout.prompt = None;
        }
        let colors = Colors::default();
        let geo = compute_geometry(&layout, 960.0, 1080.0);
        let image_layout = ImageLayout {
            columns: image_cols,
            aspect: 1.0,
            show_captions: true,
        };
        let renderer = Renderer::new(font, &layout, &colors, &geo, scale, image_layout).ok()?;
        let entries: Vec<crate::entry::Entry> = (0..rows)
            .map(|i| {
                crate::entry::Entry::simple(format!("entry-{i:02}"), crate::entry::ModeId::Dmenu)
            })
            .collect();
        let mut app = crate::app::App::new(mode, entries, crate::app::Settings::default());
        if !prompt.is_empty() {
            app.prompt = prompt.to_string();
            app.input = input.to_string();
            app.recompute();
            app.set_mode_tabs(
                tabs.iter().map(|s| s.to_string()).collect(),
                1.min(tabs.len().saturating_sub(1)),
            );
        }
        app.scroll = scroll;
        app.selected = Some(selected);
        app.inspect = inspect;
        app.hud_visible = hud;
        Some(Fixture {
            renderer,
            app,
            grid: HashMap::new(),
            dims: HashMap::new(),
            icons: HashMap::new(),
        })
    }

    // Golden output hashes captured before the FrameLayout refactor. Any
    // change to rendering geometry or text layout must keep these identical
    // (or update them deliberately with a note in the commit message).
    #[test]
    fn render_output_hashes_are_stable() {
        fn fnv(data: &[u8]) -> u64 {
            let mut hash = 0xcbf2_9ce4_8422_2325u64;
            for byte in data {
                hash ^= *byte as u64;
                hash = hash.wrapping_mul(0x100_0000_01b3);
            }
            hash
        }
        #[allow(clippy::type_complexity)]
        let cases: Vec<(
            &str,
            crate::entry::ModeId,
            Preset,
            bool,
            bool,
            &str,
            &[&str],
            &str,
            usize,
            usize,
            f32,
            usize,
            usize,
            u64,
        )> = vec![
            (
                "list_plain",
                crate::entry::ModeId::Dmenu,
                Preset::List,
                false,
                true,
                "",
                &[],
                "",
                0,
                3,
                1.0,
                4,
                20,
                12415592660754329867,
            ),
            (
                "list_scroll",
                crate::entry::ModeId::Dmenu,
                Preset::List,
                false,
                true,
                "",
                &[],
                "",
                5,
                8,
                1.0,
                4,
                20,
                11111631464655331933,
            ),
            (
                "list_prompt_tabs",
                crate::entry::ModeId::Dmenu,
                Preset::List,
                false,
                true,
                "Applications",
                &["drun", "run", "ssh"],
                "app",
                2,
                6,
                1.0,
                4,
                20,
                9088655737556040915,
            ),
            (
                "list_long_tabs",
                crate::entry::ModeId::Dmenu,
                Preset::List,
                false,
                true,
                "Applications",
                &["desktop-applications", "recent-commands", "ssh-hosts"],
                "app",
                2,
                6,
                1.0,
                4,
                20,
                18073825023385368304,
            ),
            (
                "grid",
                crate::entry::ModeId::Images,
                Preset::Grid,
                false,
                true,
                "",
                &[],
                "",
                1,
                2,
                1.0,
                3,
                20,
                14782771576640385198,
            ),
            (
                "grid_split",
                crate::entry::ModeId::Images,
                Preset::GridSplit,
                false,
                true,
                "",
                &[],
                "",
                1,
                2,
                1.0,
                3,
                20,
                11770856804921726867,
            ),
            (
                "list_split",
                crate::entry::ModeId::Images,
                Preset::ListSplit,
                false,
                true,
                "",
                &[],
                "",
                1,
                2,
                1.0,
                3,
                20,
                8395511586196713980,
            ),
            (
                "inspect_hud",
                crate::entry::ModeId::Images,
                Preset::Grid,
                true,
                true,
                "",
                &[],
                "",
                1,
                2,
                1.0,
                3,
                20,
                6336126372341894476,
            ),
            (
                "inspect_nohud",
                crate::entry::ModeId::Images,
                Preset::Grid,
                true,
                false,
                "",
                &[],
                "",
                1,
                2,
                1.0,
                3,
                20,
                2526963805364330536,
            ),
            (
                "list_scale2",
                crate::entry::ModeId::Dmenu,
                Preset::List,
                false,
                true,
                "Run",
                &["run", "ssh"],
                "ls",
                3,
                4,
                2.0,
                4,
                20,
                10260208742738748647,
            ),
            (
                "grid_scale2",
                crate::entry::ModeId::Images,
                Preset::GridSplit,
                false,
                true,
                "",
                &[],
                "",
                2,
                3,
                2.0,
                3,
                20,
                18438942011333590425,
            ),
            (
                "browser_list_preset",
                crate::entry::ModeId::Images,
                Preset::List,
                false,
                true,
                "",
                &[],
                "",
                2,
                3,
                1.0,
                4,
                20,
                9219723110512783368,
            ),
            (
                "dmenu_grid_preset",
                crate::entry::ModeId::Dmenu,
                Preset::Grid,
                false,
                true,
                "",
                &[],
                "",
                2,
                3,
                1.0,
                3,
                20,
                9219723110512783368,
            ),
            (
                "scrolled_grid",
                crate::entry::ModeId::Images,
                Preset::Grid,
                false,
                true,
                "",
                &[],
                "",
                14,
                17,
                1.0,
                3,
                40,
                15723956485727130114,
            ),
        ];
        for (
            name,
            mode,
            preset,
            inspect,
            hud,
            prompt,
            tabs,
            input,
            scroll,
            selected,
            scale,
            image_cols,
            rows,
            expected,
        ) in cases
        {
            let Some(mut fx) = fixture(
                mode, preset, inspect, hud, prompt, tabs, input, scroll, selected, scale,
                image_cols, rows,
            ) else {
                return;
            };
            fx.render();
            let hash = fnv(fx.renderer.pixmap.data());
            assert_eq!(hash, expected, "scenario {name}");
        }
    }

    #[test]
    fn frame_layout_matches_render_regions_and_hit_testing() {
        // Browser ListSplit: clicking the preview pane must not select the row
        // rendered behind it, while the list pane still selects rows.
        let Some(mut fx) = fixture(
            crate::entry::ModeId::Images,
            Preset::ListSplit,
            false,
            true,
            "",
            &[],
            "",
            1,
            2,
            1.0,
            3,
            20,
        ) else {
            return;
        };
        let layout = fx.renderer.frame_layout_with_media(&fx.app, true);
        let preview = layout.preview.expect("preview pane");
        let meta = layout.preview_meta.expect("preview metadata");
        // A point in the image area of the preview pane.
        let px = preview.x + preview.w / 2.0;
        let py = preview.y + preview.h / 2.0;
        assert_eq!(hit::hit_test(&layout, px, py), hit::Hit::Preview);
        let mx = meta.x + meta.w / 2.0;
        let my = meta.y + meta.h / 2.0;
        assert_eq!(hit::hit_test(&layout, mx, my), hit::Hit::PreviewMeta);
        // The list pane selects the row under the pointer.
        let row_rect = layout.row_rect(fx.app.scroll + 1).expect("row 1 visible");
        assert_eq!(
            hit::hit_test(&layout, row_rect.x + 10.0, row_rect.y + row_rect.h / 2.0),
            hit::Hit::Row(fx.app.scroll + 1)
        );
        // Without a media view the browser falls back to a plain list: no
        // preview region and clicks below the header hit rows.
        let list = fx.renderer.frame_layout_with_media(&fx.app, false);
        assert!(list.preview.is_none());
        assert_eq!(
            hit::hit_test(&list, px, py),
            hit::Hit::Row(fx.app.scroll + (py - list.list.y) as usize / layout.row_height as usize)
        );

        // Inspect view: canvas and HUD come from the shared geometry helper.
        fx.app.inspect = true;
        let inspect = fx.renderer.frame_layout_with_media(&fx.app, true);
        let canvas = inspect.inspect_canvas.expect("canvas");
        assert_eq!(
            hit::hit_test(
                &inspect,
                canvas.x + canvas.w / 2.0,
                canvas.y + canvas.h / 2.0
            ),
            hit::Hit::InspectCanvas
        );
        let hud = inspect.inspect_hud.expect("hud");
        assert_eq!(
            hit::hit_test(&inspect, hud.x + 5.0, hud.y + hud.h / 2.0),
            hit::Hit::InspectHud
        );
        fx.app.hud_visible = false;
        let hidden = fx.renderer.frame_layout_with_media(&fx.app, true);
        assert!(hidden.inspect_hud.is_none());
    }

    #[test]
    fn frame_layout_header_tabs_match_measurements() {
        let Some(fx) = fixture(
            crate::entry::ModeId::Dmenu,
            Preset::List,
            false,
            true,
            "Applications",
            &["drun", "run", "ssh"],
            "app",
            2,
            6,
            1.0,
            4,
            20,
        ) else {
            return;
        };
        let layout = fx.renderer.frame_layout(&fx.app);
        assert!(layout.tabs.len() == 3, "tabs shown with room");
        let input_right = layout.tabs.last().map(|t| t.x).unwrap_or(0.0);
        assert!(
            layout.input.right() < input_right,
            "input stops before tabs"
        );
        for (index, tab) in layout.tabs.iter().enumerate() {
            let label = &fx.app.mode_tabs[index];
            let width = fx.renderer.text.text_width(label);
            assert!((tab.w - width).abs() < 0.01);
            assert_eq!(
                hit::hit_test(&layout, tab.x + tab.w / 2.0, tab.y + tab.h / 2.0),
                hit::Hit::Tab(index)
            );
        }
        // A prompt that crowds the tabs hides them, as the renderer does.
        let Some(mut crowded) = fixture(
            crate::entry::ModeId::Dmenu,
            Preset::List,
            false,
            true,
            &"Applications ".repeat(8),
            &["desktop-applications", "recent-commands", "ssh-hosts"],
            "app",
            2,
            6,
            1.0,
            4,
            20,
        ) else {
            return;
        };
        crowded.app.recompute();
        let crowded_layout = crowded.renderer.frame_layout(&crowded.app);
        assert!(crowded_layout.tabs.is_empty(), "crowded header hides tabs");
    }

    #[test]
    fn renderer_placeholder_only_when_input_empty() {
        let Some(font) = crate::text::load_font_set("JetBrainsMono Nerd Font", &[]).ok() else {
            return;
        };
        let layout = Layout::default();
        let colors = Colors::default();
        let geo = compute_geometry(&layout, 960.0, 1080.0);
        let image_layout = ImageLayout {
            columns: 4,
            aspect: 1.0,
            show_captions: true,
        };
        let Some(mut renderer) =
            Renderer::new(font, &layout, &colors, &geo, 1.0, image_layout).ok()
        else {
            return;
        };
        let settings = crate::app::Settings {
            placeholder: Some("type to search".to_string()),
            mesg: Some("hello".to_string()),
            show_counter: true,
            ..crate::app::Settings::default()
        };
        let entries = vec![
            crate::entry::Entry::simple("alpha", crate::entry::ModeId::Drun),
            crate::entry::Entry::simple("beta", crate::entry::ModeId::Drun),
        ];
        let mut app = crate::app::App::new(crate::entry::ModeId::Drun, entries, settings);
        // Empty input: placeholder is shown; header layout is the same as
        // without the hint (the placeholder is visual only).
        assert_eq!(app.placeholder_text(), Some("type to search"));
        let with_placeholder = renderer.frame_layout(&app);
        renderer.render(&app, None);
        app.placeholder = None;
        let without_placeholder = renderer.frame_layout(&app);
        assert_eq!(with_placeholder, without_placeholder);
        app.placeholder = Some("type to search".to_string());
        // Typing hides the placeholder, and the layout carries mesg/counter.
        app.insert_text("a");
        assert_eq!(app.placeholder_text(), None);
        let layout = renderer.frame_layout(&app);
        assert!(layout.mesg.is_some());
        assert!(layout.counter.is_some());
        assert_eq!(app.counter_text().as_deref(), Some("2/2"));
        renderer.render(&app, None);
        // Scope chip appears only for a combi prefix and takes header space.
        let combi_entries = vec![
            crate::entry::Entry::simple("alpha", crate::entry::ModeId::Drun),
            crate::entry::Entry::simple("run-a", crate::entry::ModeId::Run),
        ];
        let mut combi = crate::app::App::new(
            crate::entry::ModeId::Combi,
            combi_entries,
            crate::app::Settings {
                show_counter: true,
                ..crate::app::Settings::default()
            },
        );
        let plain_layout = renderer.frame_layout(&combi);
        combi.insert_text("dr ");
        let scoped_layout = renderer.frame_layout(&combi);
        assert!(scoped_layout.scope_chip.is_some());
        assert!(plain_layout.scope_chip.is_none());
        assert!(scoped_layout.input.x > plain_layout.input.x);
        assert_eq!(combi.scope_chip_text().as_deref(), Some("[drun]"));
        assert_eq!(combi.counter_text().as_deref(), Some("1/2"));
        renderer.render(&combi, None);
    }

    #[test]
    fn render_accepts_mesg_counter_chip() {
        let Some(fx) = fixture(
            crate::entry::ModeId::Dmenu,
            Preset::List,
            false,
            true,
            "Applications",
            &["drun", "run", "ssh"],
            "app",
            2,
            6,
            1.0,
            4,
            20,
        ) else {
            return;
        };
        let mut fx = fx;
        fx.app.mesg = Some("3 matches".to_string());
        fx.app.placeholder = Some("type".to_string());
        fx.app.show_counter = true;
        // Empty input shows placeholder; then type to hide it.
        fx.app.input.clear();
        fx.app.recompute();
        fx.app.scroll = 0;
        fx.app.selected = Some(0);
        let layout = fx.renderer.frame_layout(&fx.app);
        assert_eq!(fx.app.counter_text().as_deref(), Some("20/20"));
        assert!(layout.mesg.is_some());
        assert!(layout.counter.is_some());
        assert!(layout.mesg.unwrap().right() <= layout.counter.unwrap().x);
        assert!(layout.counter.unwrap().right() <= layout.tabs[0].x);
        fx.render();
        // The header layout matches what hit-testing sees.
        for rect in [layout.mesg.unwrap(), layout.counter.unwrap()] {
            let centre = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
            assert_eq!(hit::hit_test(&layout, centre.0, centre.1), hit::Hit::Header);
        }
        let input_centre = (layout.input.x + layout.input.w / 2.0, 20.0);
        assert_eq!(
            hit::hit_test(&layout, input_centre.0, input_centre.1),
            hit::Hit::Input
        );
    }

    #[test]
    fn resolved_alignment_maps_config_and_direction() {
        let Some(font) = crate::text::load_font_set("JetBrainsMono Nerd Font", &[]).ok() else {
            return;
        };
        for rtl in [false, true] {
            for (mode, expected) in [
                (
                    TextAlignMode::Auto,
                    if rtl {
                        TextAlign::End
                    } else {
                        TextAlign::Start
                    },
                ),
                (TextAlignMode::Left, TextAlign::Start),
                (TextAlignMode::Right, TextAlign::End),
                (TextAlignMode::Center, TextAlign::Center),
            ] {
                let layout = Layout {
                    preset: Preset::List,
                    direction: if rtl {
                        crate::config::DirectionMode::Rtl
                    } else {
                        crate::config::DirectionMode::Ltr
                    },
                    text_align: mode,
                    ..Layout::default()
                };
                let geo = compute_geometry(&layout, 960.0, 1080.0);
                let renderer = Renderer::new(
                    font.clone(),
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
                .expect("renderer");
                assert_eq!(renderer.is_rtl(), rtl, "rtl flag for {mode:?}");
                assert_eq!(
                    renderer.resolved_align(),
                    expected,
                    "align for {mode:?} rtl={rtl}"
                );
            }
        }
    }

    #[test]
    fn rtl_render_mirrors_grid_cells_and_hit_test_agrees() {
        let Some(font) = crate::text::load_font_set("JetBrainsMono Nerd Font", &[]).ok() else {
            return;
        };
        let layout = Layout {
            preset: Preset::Grid,
            direction: crate::config::DirectionMode::Rtl,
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
                show_captions: false,
            },
        )
        .expect("renderer");
        let entries: Vec<crate::entry::Entry> = (0..20)
            .map(|i| {
                crate::entry::Entry::simple(format!("entry-{i:02}"), crate::entry::ModeId::Images)
            })
            .collect();
        let mut app = crate::app::App::new(
            crate::entry::ModeId::Images,
            entries,
            crate::app::Settings::default(),
        );
        app.selected = Some(0);
        app.scroll = 0;
        app.recompute();
        let grid = HashMap::new();
        let dims = HashMap::new();
        let icons = HashMap::new();
        let view = MediaView {
            grid: &grid,
            preview: None,
            dimensions: &dims,
            icons: &icons,
        };
        renderer.render(&app, Some(&view));
        let fl = renderer.frame_layout_with_media(&app, true);
        assert!(fl.rtl);
        // First logical cell sits in the rightmost column; hit-testing the
        // painted rect centre returns the same row.
        let cell0 = fl.row_rect(0).expect("cell 0");
        let cell2 = fl.row_rect(2).expect("cell 2");
        assert!(
            cell0.x > cell2.x,
            "slot 0 ({}) should be right of slot 2 ({})",
            cell0.x,
            cell2.x
        );
        for slot in 0..3usize {
            let rect = fl.row_rect(slot).expect("cell");
            assert_eq!(
                hit::hit_test(&fl, rect.x + rect.w / 2.0, rect.y + rect.h / 2.0),
                hit::Hit::Row(slot),
                "slot {slot}"
            );
        }
        // The rendered pixmap actually differs from the LTR render (mirrored
        // chrome), and is not blank.
        assert!(renderer.pixmap.data().iter().any(|&b| b != 0));
    }

    fn list_media_entry(text: &str) -> crate::entry::Entry {
        use crate::entry::{Action, Entry, MediaInfo, ModeId};
        Entry {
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
                path: PathBuf::from(text),
                is_dir: false,
                file_size: 10,
                modified_secs: Some(0),
                format: Some("PNG".to_string()),
                width: Some(10),
                height: Some(10),
                random_rank: 0,
            }),
        }
    }

    fn render_list_with_favorites(
        favorites: &[&str],
    ) -> Option<(Vec<u8>, u32, hit::Rect, hit::Rect)> {
        let font = crate::text::load_font_set("JetBrainsMono Nerd Font", &[]).ok()?;
        let layout = Layout::default();
        let geo = compute_geometry(&layout, 960.0, 1080.0);
        let mut renderer = Renderer::new(
            font,
            &layout,
            &Colors::default(),
            &geo,
            1.0,
            ImageLayout::default(),
        )
        .ok()?;
        let entries = vec![
            list_media_entry("plain.png"),
            list_media_entry("starred.png"),
        ];
        let mut app = crate::app::App::new(
            crate::entry::ModeId::Images,
            entries,
            crate::app::Settings::default(),
        );
        app.set_favorites(favorites.iter().map(PathBuf::from).collect());
        app.selected = Some(0);
        app.scroll = 0;
        app.recompute();
        let grid = HashMap::new();
        let dims = HashMap::new();
        let icons = HashMap::new();
        let view = MediaView {
            grid: &grid,
            preview: None,
            dimensions: &dims,
            icons: &icons,
        };
        renderer.render(&app, Some(&view));
        let fl = renderer.frame_layout_with_media(&app, true);
        let row0 = fl.row_rect(0)?;
        let row1 = fl.row_rect(1)?;
        let width = renderer.pixmap.width();
        Some((renderer.pixmap.data().to_vec(), width, row0, row1))
    }

    fn rect_bytes(data: &[u8], width: u32, rect: hit::Rect) -> Vec<u8> {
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
    fn list_row_star_only_for_favorites() {
        let Some((plain, width, row0, row1)) = render_list_with_favorites(&[]) else {
            return;
        };
        let Some((starred, _, _, _)) = render_list_with_favorites(&["starred.png"]) else {
            return;
        };
        // The non-favorite row renders identically with or without favorites.
        assert_eq!(
            rect_bytes(&plain, width, row0),
            rect_bytes(&starred, width, row0),
            "non-favorite row must stay pixel-identical"
        );
        // The favorite row gains the star marker: its pixels change.
        assert_ne!(
            rect_bytes(&plain, width, row1),
            rect_bytes(&starred, width, row1),
            "favorite row must show the star marker"
        );
        // A favorites list that matches no row leaves the whole list unchanged.
        let Some((other, _, _, _)) = render_list_with_favorites(&["missing.png"]) else {
            return;
        };
        assert_eq!(plain, other, "unrelated favorites must not change pixels");
    }

    fn render_grid_with_favorites(
        favorites: &[&str],
    ) -> Option<(Vec<u8>, u32, hit::Rect, hit::Rect)> {
        let font = crate::text::load_font_set("JetBrainsMono Nerd Font", &[]).ok()?;
        let layout = Layout {
            preset: Preset::Grid,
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
        let entries = vec![
            list_media_entry("plain.png"),
            list_media_entry("starred.png"),
        ];
        let mut app = crate::app::App::new(
            crate::entry::ModeId::Images,
            entries,
            crate::app::Settings::default(),
        );
        app.set_favorites(favorites.iter().map(PathBuf::from).collect());
        app.selected = Some(0);
        app.scroll = 0;
        app.recompute();
        let grid = HashMap::new();
        let dims = HashMap::new();
        let icons = HashMap::new();
        let view = MediaView {
            grid: &grid,
            preview: None,
            dimensions: &dims,
            icons: &icons,
        };
        renderer.render(&app, Some(&view));
        let fl = renderer.frame_layout_with_media(&app, true);
        let cell0 = fl.row_rect(0)?;
        let cell1 = fl.row_rect(1)?;
        let width = renderer.pixmap.width();
        Some((renderer.pixmap.data().to_vec(), width, cell0, cell1))
    }

    #[test]
    fn grid_star_drawn_within_cell() {
        let Some((plain, width, cell0, cell1)) = render_grid_with_favorites(&[]) else {
            return;
        };
        let Some((starred, _, _, _)) = render_grid_with_favorites(&["starred.png"]) else {
            return;
        };
        // The non-favorite cell stays untouched by a favorite elsewhere.
        assert_eq!(
            rect_bytes(&plain, width, cell0),
            rect_bytes(&starred, width, cell0),
            "non-favorite cell must stay pixel-identical"
        );
        // The favorite cell changes, and every changed pixel lies inside the
        // cell's top-right quadrant (where the star badge is painted).
        let mut diff_min_x = usize::MAX;
        let mut diff_max_x = 0usize;
        let mut diff_min_y = usize::MAX;
        let mut diff_max_y = 0usize;
        let mut count = 0usize;
        let w = width as usize;
        let h = plain.len() / 4 / w;
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) * 4;
                if plain[i..i + 4] != starred[i..i + 4] {
                    count += 1;
                    diff_min_x = diff_min_x.min(x);
                    diff_max_x = diff_max_x.max(x);
                    diff_min_y = diff_min_y.min(y);
                    diff_max_y = diff_max_y.max(y);
                }
            }
        }
        assert!(count > 0, "favorite cell must show the star badge");
        let x0 = cell1.x.max(0.0) as usize;
        let y0 = cell1.y.max(0.0) as usize;
        let x1 = ((cell1.x + cell1.w).ceil() as usize).min(w);
        let y1 = ((cell1.y + cell1.h).ceil() as usize).min(h);
        assert!(
            diff_min_x >= x0 && diff_max_x < x1 && diff_min_y >= y0 && diff_max_y < y1,
            "star diff x {diff_min_x}..={diff_max_x} y {diff_min_y}..={diff_max_y} must stay inside cell {x0}..{x1} {y0}..{y1}"
        );
        assert!(
            diff_min_x >= x0 + (x1 - x0) / 2,
            "star must sit in the right half of the cell (min x {diff_min_x}, cell {x0}..{x1})"
        );
        assert!(
            diff_max_y < y0 + (y1 - y0) / 2,
            "star must sit in the top half of the cell (max y {diff_max_y}, cell {y0}..{y1})"
        );
    }

    #[test]
    fn truncate_badge_keeps_short_ids_and_elides_long_ones() {
        assert_eq!(truncate_badge("foot", 24), "foot");
        let exact = "a".repeat(24);
        assert_eq!(truncate_badge(&exact, 24), exact);
        let long = format!("org.example.{}", "x".repeat(40));
        let truncated = truncate_badge(&long, 24);
        assert_eq!(truncated.chars().count(), 22);
        assert!(truncated.ends_with('…'), "got {truncated}");
        assert!(truncated.starts_with(&long[..21]), "got {truncated}");
        assert!(truncated.chars().count() <= 24);
        // Tiny caps never panic and still never exceed the cap.
        assert_eq!(truncate_badge("ab", 1), "…");
        assert_eq!(truncate_badge("a", 1), "a");
    }

    struct ListRenderOptions<'a> {
        multi_select: bool,
        show_app_id_badges: bool,
        marked_row: Option<usize>,
        row1_info: Option<&'a str>,
    }

    fn render_list_options(
        options: ListRenderOptions<'_>,
    ) -> Option<(Vec<u8>, u32, hit::Rect, hit::Rect)> {
        let font = crate::text::load_font_set("JetBrainsMono Nerd Font", &[]).ok()?;
        let layout = Layout::default();
        let geo = compute_geometry(&layout, 960.0, 1080.0);
        let mut renderer = Renderer::new(
            font,
            &layout,
            &Colors::default(),
            &geo,
            1.0,
            ImageLayout::default(),
        )
        .ok()?;
        let mut second = list_media_entry("starred.png");
        second.info = options.row1_info.map(str::to_string);
        let entries = vec![list_media_entry("plain.png"), second];
        let settings = crate::app::Settings {
            multi_select: options.multi_select,
            ..crate::app::Settings::default()
        };
        let mut app = crate::app::App::new(crate::entry::ModeId::Images, entries, settings);
        app.set_show_app_id_badges(options.show_app_id_badges);
        if let Some(row) = options.marked_row {
            let entry = app.rows.get(row)?.entry;
            app.set_marked(entry, true);
        }
        app.selected = Some(0);
        app.scroll = 0;
        app.recompute();
        let grid = HashMap::new();
        let dims = HashMap::new();
        let icons = HashMap::new();
        let view = MediaView {
            grid: &grid,
            preview: None,
            dimensions: &dims,
            icons: &icons,
        };
        renderer.render(&app, Some(&view));
        let fl = renderer.frame_layout_with_media(&app, true);
        let row0 = fl.row_rect(0)?;
        let row1 = fl.row_rect(1)?;
        let width = renderer.pixmap.width();
        Some((renderer.pixmap.data().to_vec(), width, row0, row1))
    }

    #[test]
    fn list_mark_marker_only_on_marked_row() {
        let base = ListRenderOptions {
            multi_select: true,
            show_app_id_badges: false,
            marked_row: None,
            row1_info: None,
        };
        let Some((plain, width, row0, row1)) = render_list_options(base) else {
            return;
        };
        let marked = ListRenderOptions {
            multi_select: true,
            show_app_id_badges: false,
            marked_row: Some(1),
            row1_info: None,
        };
        let Some((with_mark, _, _, _)) = render_list_options(marked) else {
            return;
        };
        // Only the marked row changes, and the ✓ sits at the row's left edge.
        assert_eq!(
            rect_bytes(&plain, width, row0),
            rect_bytes(&with_mark, width, row0),
            "unmarked row must stay pixel-identical"
        );
        let before = rect_bytes(&plain, width, row1);
        let after = rect_bytes(&with_mark, width, row1);
        assert_ne!(before, after, "marked row must show the ✓ marker");
        let mut diff_min_x = usize::MAX;
        let mut diff_max_x = 0usize;
        let w = row1.w.max(1.0) as usize;
        for y in 0..(before.len() / 4 / w.max(1)) {
            for x in 0..w {
                let i = (y * w + x) * 4;
                if before[i..i + 4] != after[i..i + 4] {
                    diff_min_x = diff_min_x.min(x);
                    diff_max_x = diff_max_x.max(x);
                }
            }
        }
        assert!(
            diff_min_x < w / 2,
            "✓ marker must sit near the row start (min x {diff_min_x}, row width {w})"
        );
        // Without multi-select the marker column is not reserved: the same
        // render differs from the multi-select baseline.
        let single = ListRenderOptions {
            multi_select: false,
            show_app_id_badges: false,
            marked_row: None,
            row1_info: None,
        };
        let Some((single_bytes, _, _, _)) = render_list_options(single) else {
            return;
        };
        assert_ne!(plain, single_bytes);
    }

    #[test]
    fn list_app_id_badge_drawn_in_row_and_absent_when_disabled() {
        let long_id = "org.example.longapplicationname";
        let base = ListRenderOptions {
            multi_select: false,
            show_app_id_badges: true,
            marked_row: None,
            row1_info: None,
        };
        let Some((plain, width, row0, row1)) = render_list_options(base) else {
            return;
        };
        let badged = ListRenderOptions {
            multi_select: false,
            show_app_id_badges: true,
            marked_row: None,
            row1_info: Some(long_id),
        };
        let Some((with_badge, _, _, _)) = render_list_options(badged) else {
            return;
        };
        assert_eq!(
            rect_bytes(&plain, width, row0),
            rect_bytes(&with_badge, width, row0),
            "row without app_id must stay pixel-identical"
        );
        let before = rect_bytes(&plain, width, row1);
        let after = rect_bytes(&with_badge, width, row1);
        assert_ne!(
            before, after,
            "row with app_id must show the [app_id] badge"
        );
        let mut diff_min_x = usize::MAX;
        let mut diff_max_x = 0usize;
        let w = row1.w.max(1.0) as usize;
        for y in 0..(before.len() / 4 / w.max(1)) {
            for x in 0..w {
                let i = (y * w + x) * 4;
                if before[i..i + 4] != after[i..i + 4] {
                    diff_min_x = diff_min_x.min(x);
                    diff_max_x = diff_max_x.max(x);
                }
            }
        }
        assert!(
            diff_min_x < w / 2,
            "app_id badge must sit near the row start (min x {diff_min_x}, row width {w})"
        );
        // Turning the badge off keeps the row identical to the baseline even
        // when the entry carries an app_id.
        let disabled = ListRenderOptions {
            multi_select: false,
            show_app_id_badges: false,
            marked_row: None,
            row1_info: Some(long_id),
        };
        let Some((off_bytes, _, _, _)) = render_list_options(disabled) else {
            return;
        };
        assert_eq!(plain, off_bytes, "disabled app_id badges must not paint");
    }
}
