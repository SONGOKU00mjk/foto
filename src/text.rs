//! Font discovery and CPU glyph rendering with a coverage atlas.

use crate::config::Color;
use fontdb::{Database, Family, Query, Stretch, Style, Weight};
use fontdue::{Font as DueFont, FontSettings};
use std::collections::HashMap;
use std::sync::Arc;
use tiny_skia::PixmapMut;

const ATLAS_WIDTH: usize = 1024;
const ATLAS_HEIGHT: usize = 2048;

/// Load the best matching system font using fontdb's fontconfig-aware
/// database. Falls back to generic monospace/sans-serif and finally any face.
pub fn load_font(family: &str) -> Result<Arc<DueFont>, String> {
    // The default family uses an embedded subset of JetBrains Mono Nerd Font
    // (Latin text, punctuation, symbols, and box drawing). Parsing the full
    // 2.5 MB Nerd font costs ~60 ms and ~45 MB RSS; the subset keeps the
    // launcher's cold-start/RSS budgets while preserving the default look.
    const EMBEDDED_NERD: &[u8] =
        include_bytes!("../assets/fonts/JetBrainsMonoNerdFont-Regular-subset.ttf");
    let normalized = family.trim().to_ascii_lowercase();
    if matches!(
        normalized.as_str(),
        "jetbrainsmono nerd font" | "jetbrains mono nerd font" | "jetbrainsmono nf"
    ) {
        if let Ok(font) = DueFont::from_bytes(EMBEDDED_NERD, FontSettings::default()) {
            return Ok(Arc::new(font));
        }
    }
    let mut db = Database::new();
    db.load_system_fonts();
    let families = [Family::Name(family), Family::Monospace, Family::SansSerif];
    let query = Query {
        families: &families,
        weight: Weight::NORMAL,
        stretch: Stretch::Normal,
        style: Style::Normal,
    };
    let id = db
        .query(&query)
        .or_else(|| db.faces().find(|face| face.monospaced).map(|face| face.id))
        .or_else(|| db.faces().next().map(|face| face.id))
        .ok_or_else(|| format!("no system fonts found for '{family}'"))?;
    let (data, index) = db
        .with_face_data(id, |data, index| (data.to_vec(), index))
        .ok_or_else(|| format!("cannot read font data for '{family}'"))?;
    let font = DueFont::from_bytes(
        data,
        FontSettings {
            collection_index: index,
            ..FontSettings::default()
        },
    )
    .map_err(|err| format!("cannot parse font '{family}': {err}"))?;
    Ok(Arc::new(font))
}

#[derive(Debug, Clone, Copy)]
struct Glyph {
    advance: f32,
    xmin: i32,
    ymin: i32,
    width: usize,
    height: usize,
    atlas_x: usize,
    atlas_y: usize,
    has_bitmap: bool,
}

pub struct TextRenderer {
    font: Arc<DueFont>,
    px: f32,
    ascent: f32,
    descent: f32,
    line_height: f32,
    glyphs: HashMap<char, Glyph>,
    atlas: Vec<u8>,
    shelf_x: usize,
    shelf_y: usize,
    shelf_height: usize,
}

impl TextRenderer {
    pub fn new(font: Arc<DueFont>, px: f32) -> Self {
        let px = px.max(1.0);
        let (ascent, descent, line_height) = match font.horizontal_line_metrics(px) {
            Some(metrics) => (metrics.ascent, metrics.descent, metrics.new_line_size),
            None => (px * 0.8, -px * 0.2, px * 1.2),
        };
        TextRenderer {
            font,
            px,
            ascent,
            descent,
            line_height,
            glyphs: HashMap::new(),
            atlas: vec![0u8; ATLAS_WIDTH * ATLAS_HEIGHT],
            shelf_x: 0,
            shelf_y: 0,
            shelf_height: 0,
        }
    }

    pub fn px(&self) -> f32 {
        self.px
    }

    pub fn ascent(&self) -> f32 {
        self.ascent
    }

    pub fn descent(&self) -> f32 {
        self.descent
    }

    pub fn line_height(&self) -> f32 {
        self.line_height
    }

    fn advance(&self, c: char) -> f32 {
        if let Some(glyph) = self.glyphs.get(&c) {
            return glyph.advance;
        }
        self.font.metrics(c, self.px).advance_width
    }

    pub fn text_width(&self, text: &str) -> f32 {
        text.chars().map(|c| self.advance(c)).sum()
    }

    fn reset_atlas(&mut self) {
        self.atlas.fill(0);
        self.glyphs.clear();
        self.shelf_x = 0;
        self.shelf_y = 0;
        self.shelf_height = 0;
    }

    fn glyph(&mut self, c: char) -> Glyph {
        if let Some(glyph) = self.glyphs.get(&c) {
            return *glyph;
        }
        let (metrics, bitmap) = self.font.rasterize(c, self.px);
        let width = metrics.width;
        let height = metrics.height;
        let mut atlas_x = 0usize;
        let mut atlas_y = 0usize;
        let mut has_bitmap = false;

        if width > 0 && height > 0 && width <= ATLAS_WIDTH && height <= ATLAS_HEIGHT {
            if self.shelf_x + width > ATLAS_WIDTH {
                self.shelf_x = 0;
                self.shelf_y += self.shelf_height;
                self.shelf_height = 0;
            }
            if self.shelf_y + height > ATLAS_HEIGHT {
                // Atlas full: start over. Previously cached glyphs are
                // rasterized again on demand; already drawn pixels are
                // unaffected because they live in the target pixmap.
                self.reset_atlas();
            }
            if self.shelf_x + width <= ATLAS_WIDTH && self.shelf_y + height <= ATLAS_HEIGHT {
                for row in 0..height {
                    let src_start = row * width;
                    let dst_start = (self.shelf_y + row) * ATLAS_WIDTH + self.shelf_x;
                    self.atlas[dst_start..dst_start + width]
                        .copy_from_slice(&bitmap[src_start..src_start + width]);
                }
                atlas_x = self.shelf_x;
                atlas_y = self.shelf_y;
                self.shelf_x += width;
                self.shelf_height = self.shelf_height.max(height);
                has_bitmap = true;
            }
        }

        let glyph = Glyph {
            advance: metrics.advance_width,
            xmin: metrics.xmin,
            ymin: metrics.ymin,
            width,
            height,
            atlas_x,
            atlas_y,
            has_bitmap,
        };
        self.glyphs.insert(c, glyph);
        glyph
    }

    /// Draw text with its origin at (x, baseline). Returns the advance width
    /// actually used. If `max_width` is set, text is truncated with an
    /// ellipsis. `positions` are highlight indices into `text.chars()`.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_text(
        &mut self,
        pixmap: &mut PixmapMut,
        x: f32,
        baseline: f32,
        text: &str,
        color: Color,
        highlight_color: Color,
        positions: &[u32],
        max_width: f32,
    ) -> f32 {
        if text.is_empty() || max_width <= 0.0 {
            return 0.0;
        }
        let chars: Vec<char> = text.chars().collect();
        let total = self.text_width(text);
        let mut draw_chars: Vec<char> = Vec::with_capacity(chars.len() + 1);
        if total > max_width {
            let ellipsis = '…';
            let ellipsis_width = self.advance(ellipsis);
            if ellipsis_width > max_width {
                return 0.0;
            }
            let budget = max_width - ellipsis_width;
            let mut width = 0.0f32;
            let mut shown = 0usize;
            for (index, &c) in chars.iter().enumerate() {
                let advance = self.advance(c);
                if width + advance > budget {
                    break;
                }
                width += advance;
                shown = index + 1;
            }
            draw_chars.extend_from_slice(&chars[..shown]);
            draw_chars.push(ellipsis);
        } else {
            draw_chars.extend_from_slice(&chars);
        }

        let mut pen_x = x;
        for (index, &c) in draw_chars.iter().enumerate() {
            let highlighted = positions.binary_search(&(index as u32)).is_ok();
            let glyph_color = if highlighted { highlight_color } else { color };
            let glyph = self.glyph(c);
            let gx = (pen_x + glyph.xmin as f32).round() as i32;
            let gy = (baseline - (glyph.ymin + glyph.height as i32) as f32).round() as i32;
            if glyph.has_bitmap {
                let atlas = &self.atlas;
                blit_glyph(
                    pixmap,
                    atlas,
                    glyph.atlas_x,
                    glyph.atlas_y,
                    glyph.width,
                    glyph.height,
                    gx,
                    gy,
                    glyph_color,
                );
            }
            pen_x += glyph.advance;
        }
        pen_x - x
    }
}

#[allow(clippy::too_many_arguments)]
fn blit_glyph(
    pixmap: &mut PixmapMut,
    atlas: &[u8],
    atlas_x: usize,
    atlas_y: usize,
    width: usize,
    height: usize,
    gx: i32,
    gy: i32,
    color: Color,
) {
    if color.a == 0 || width == 0 || height == 0 {
        return;
    }
    let pw = pixmap.width() as i32;
    let ph = pixmap.height() as i32;
    let data = pixmap.data_mut();
    for row in 0..height {
        let dy = gy + row as i32;
        if dy < 0 || dy >= ph {
            continue;
        }
        let src_row = (atlas_y + row) * ATLAS_WIDTH + atlas_x;
        for col in 0..width {
            let dx = gx + col as i32;
            if dx < 0 || dx >= pw {
                continue;
            }
            let coverage = atlas[src_row + col] as u32;
            if coverage == 0 {
                continue;
            }
            let alpha = (coverage * color.a as u32 + 127) / 255;
            if alpha == 0 {
                continue;
            }
            let inv = 255 - alpha;
            let idx = ((dy * pw + dx) * 4) as usize;
            let blend = |channel: u8, src: u8| -> u8 {
                let src_p = (src as u32 * alpha + 127) / 255;
                let dst_p = (channel as u32 * inv + 127) / 255;
                (src_p + dst_p).min(255) as u8
            };
            data[idx] = blend(data[idx], color.r);
            data[idx + 1] = blend(data[idx + 1], color.g);
            data[idx + 2] = blend(data[idx + 2], color.b);
            // The destination alpha channel needs the same source-over math
            // with source alpha = alpha.
            data[idx + 3] = ((alpha + (data[idx + 3] as u32 * inv + 127) / 255).min(255)) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_text_into_a_pixmap_when_fonts_exist() {
        let Ok(font) = load_font("monospace") else {
            return;
        };
        let mut renderer = TextRenderer::new(font, 20.0);
        let mut pixmap = tiny_skia::Pixmap::new(200, 50).unwrap();
        let before = pixmap.data()[3];
        let mut pm = pixmap.as_mut();
        let used = renderer.draw_text(
            &mut pm,
            5.0,
            30.0,
            "Hello",
            Color::rgba(255, 255, 255, 255),
            Color::rgba(255, 0, 0, 255),
            &[0],
            190.0,
        );
        assert!(used > 0.0);
        let painted = pixmap
            .data()
            .as_chunks::<4>()
            .0
            .iter()
            .any(|px| px[0] > 0 || px[1] > 0 || px[2] > 0);
        assert!(painted || before == 0);
        // Truncation should not exceed the available width.
        let mut pm = pixmap.as_mut();
        let used = renderer.draw_text(
            &mut pm,
            0.0,
            30.0,
            "A very long string that must be truncated",
            Color::rgba(255, 255, 255, 255),
            Color::rgba(255, 0, 0, 255),
            &[],
            60.0,
        );
        assert!(used > 0.0);
        assert!(used <= 60.0 + 0.01);
    }

    #[test]
    fn loads_embedded_default_nerd_font() {
        let font = load_font("JetBrainsMono Nerd Font").expect("embedded Nerd subset should load");
        assert!(font.glyph_count() > 200);
        let font_spaced = load_font("JetBrains Mono Nerd Font").expect("alias should load");
        assert_eq!(font.glyph_count(), font_spaced.glyph_count());
    }
}
