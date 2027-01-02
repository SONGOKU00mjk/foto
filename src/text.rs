//! Font discovery and CPU glyph rendering with a coverage atlas.
//!
//! Text is rasterized by fontdue into a coverage atlas and blitted with
//! straight source-over alpha. The default (core) build renders character by
//! character over the primary face plus any configured fallback faces. With
//! the "rtl" feature, strings that need bidirectional reordering or complex
//! shaping are laid out with unicode-bidi and shaped with rustybuzz; pure-LTR
//! strings stay on the char-by-char path so their output is unchanged.

use crate::config::Color;
use fontdb::{Database, Family, Query, Stretch, Style, Weight};
use fontdue::{Font as DueFont, FontSettings};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tiny_skia::PixmapMut;

#[cfg(feature = "rtl")]
use rustybuzz::{
    shape_with_plan, ttf_parser::Tag, Direction as HbDirection, Face as HbFace, Script as HbScript,
    ShapePlan, UnicodeBuffer,
};
#[cfg(feature = "rtl")]
use std::sync::{Mutex, MutexGuard, Weak};
#[cfg(feature = "rtl")]
use unicode_bidi::{Level, ParagraphBidiInfo, LTR_LEVEL, RTL_LEVEL};
#[cfg(feature = "rtl")]
use unicode_script::{Script as UScript, UnicodeScript};

const ATLAS_WIDTH: usize = 1024;
const ATLAS_HEIGHT: usize = 2048;

/// Cache key face index used for the synthetic tofu box.
const TOFU_FACE: usize = usize::MAX;

/// Maximum number of system fonts loaded lazily to cover missing characters.
#[cfg(feature = "rtl")]
const MAX_DYNAMIC_FACES: usize = 8;

const EMBEDDED_NERD: &[u8] =
    include_bytes!("../assets/fonts/JetBrainsMonoNerdFont-Regular-subset.ttf");

/// Paragraph direction requested for a string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextDirection {
    /// Use the first strong character of the text (Unicode bidi P2/P3).
    Auto,
    /// Force a left-to-right paragraph.
    Ltr,
    /// Force a right-to-left paragraph.
    Rtl,
}

/// Horizontal alignment of the drawn text inside the [x, x + max_width] box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextAlign {
    Start,
    Center,
    End,
}

/// One loaded face: owned bytes (for rustybuzz), collection index and the
/// parsed fontdue font used for metrics/rasterization.
struct FaceEntry {
    font: Arc<DueFont>,
    #[cfg(feature = "rtl")]
    bytes: Arc<[u8]>,
    #[cfg(feature = "rtl")]
    index: u32,
}

impl FaceEntry {
    #[cfg(feature = "rtl")]
    fn new(font: Arc<DueFont>, bytes: Arc<[u8]>, index: u32) -> Self {
        Self { font, bytes, index }
    }

    #[cfg(not(feature = "rtl"))]
    fn new(font: Arc<DueFont>, _bytes: Arc<[u8]>, _index: u32) -> Self {
        Self { font }
    }
}

#[cfg(feature = "rtl")]
#[derive(Default)]
struct SysState {
    db: Option<Database>,
    dynamic: Vec<FaceEntry>,
    loaded_ids: Vec<fontdb::ID>,
    coverage: HashMap<char, Option<usize>>,
}

/// A primary font face followed by configured fallbacks and, under the "rtl"
/// feature, lazily loaded system coverage faces.
pub struct FontSet {
    faces: Vec<FaceEntry>,
    #[cfg(feature = "rtl")]
    sys: Mutex<SysState>,
}

impl FontSet {
    fn new(faces: Vec<FaceEntry>) -> Self {
        Self {
            faces,
            #[cfg(feature = "rtl")]
            sys: Mutex::new(SysState::default()),
        }
    }

    fn from_single(font: Arc<DueFont>, bytes: Arc<[u8]>, index: u32) -> Self {
        Self::new(vec![FaceEntry::new(font, bytes, index)])
    }

    /// Load the primary face and the configured fallback chain. A fallback
    /// entry containing a path separator or ending in .ttf/.otf/.ttc is read
    /// from disk; any other entry is resolved as a font family name. Missing
    /// or unparseable fallback entries are skipped with a warning.
    pub fn load(primary: &str, fallback: &[String]) -> Result<Arc<FontSet>, String> {
        let mut db: Option<Database> = None;
        let primary_entry = load_primary_entry(primary, &mut db)?;
        let mut faces = Vec::with_capacity(1 + fallback.len());
        faces.push(primary_entry);
        for entry in fallback {
            let entry = entry.trim();
            if entry.is_empty() {
                continue;
            }
            let result = if is_font_path(entry) {
                face_from_path(entry)
            } else {
                let db = db.get_or_insert_with(load_system_db);
                fallback_face_from_db(db, entry).map(|face| vec![face])
            };
            match result {
                Ok(loaded) => faces.extend(loaded),
                Err(err) => {
                    eprintln!("foto: warning: skipping fallback font {entry:?}: {err}");
                }
            }
        }
        Ok(Arc::new(FontSet::new(faces)))
    }

    /// The primary face.
    pub fn primary(&self) -> &Arc<DueFont> {
        &self.faces[0].font
    }

    /// Number of faces currently available: primary, configured fallbacks and
    /// (under "rtl") system faces loaded on demand.
    pub fn face_count(&self) -> usize {
        #[cfg(feature = "rtl")]
        let dynamic = self.lock_sys().dynamic.len();
        #[cfg(not(feature = "rtl"))]
        let dynamic = 0usize;
        self.faces.len() + dynamic
    }

    #[cfg(not(feature = "rtl"))]
    fn face_font(&self, index: usize) -> Option<Arc<DueFont>> {
        self.faces.get(index).map(|face| face.font.clone())
    }

    #[cfg(feature = "rtl")]
    fn face_font(&self, index: usize) -> Option<Arc<DueFont>> {
        if let Some(face) = self.faces.get(index) {
            return Some(face.font.clone());
        }
        let sys = self.lock_sys();
        let dynamic_index = index.checked_sub(self.faces.len())?;
        sys.dynamic.get(dynamic_index).map(|face| face.font.clone())
    }

    /// First configured face (primary, then fallbacks in order) covering c.
    fn configured_face_for(&self, c: char) -> Option<(usize, u16)> {
        for (index, face) in self.faces.iter().enumerate() {
            let gid = face.font.lookup_glyph_index(c);
            if gid != 0 {
                return Some((index, gid));
            }
        }
        None
    }

    #[cfg(feature = "rtl")]
    fn lock_sys(&self) -> MutexGuard<'_, SysState> {
        self.sys.lock().unwrap_or_else(|err| err.into_inner())
    }

    #[cfg(feature = "rtl")]
    fn face_handles(&self, index: usize) -> Option<(Arc<[u8]>, u32, Arc<DueFont>)> {
        if let Some(face) = self.faces.get(index) {
            return Some((face.bytes.clone(), face.index, face.font.clone()));
        }
        let sys = self.lock_sys();
        let dynamic_index = index.checked_sub(self.faces.len())?;
        sys.dynamic
            .get(dynamic_index)
            .map(|face| (face.bytes.clone(), face.index, face.font.clone()))
    }

    #[cfg(feature = "rtl")]
    fn face_covers(&self, index: usize, c: char) -> bool {
        self.face_font(index).is_some_and(|font| font.has_glyph(c))
    }

    /// System coverage fallback: return a face covering c, lazily scanning the
    /// system font database and caching at most MAX_DYNAMIC_FACES faces.
    #[cfg(feature = "rtl")]
    fn ensure_coverage(&self, c: char) -> Option<(usize, u16)> {
        if let Some(found) = self.configured_face_for(c) {
            return Some(found);
        }
        let mut sys = self.lock_sys();
        if let Some(Some(index)) = sys.coverage.get(&c).copied() {
            if let Some(gid) = self.dynamic_gid(&sys, index, c) {
                return Some((index, gid));
            }
        }
        for i in 0..sys.dynamic.len() {
            let gid = sys.dynamic[i].font.lookup_glyph_index(c);
            if gid != 0 {
                let index = self.faces.len() + i;
                sys.coverage.insert(c, Some(index));
                return Some((index, gid));
            }
        }
        if matches!(sys.coverage.get(&c), Some(None)) {
            return None;
        }
        if sys.dynamic.len() >= MAX_DYNAMIC_FACES {
            sys.coverage.insert(c, None);
            return None;
        }
        if sys.db.is_none() {
            let mut db = Database::new();
            db.load_system_fonts();
            sys.db = Some(db);
        }
        let chosen = {
            let db = sys.db.as_ref().expect("system font database initialized");
            scan_for_char(db, &sys.loaded_ids, c)
        };
        let Some(id) = chosen else {
            sys.coverage.insert(c, None);
            return None;
        };
        let data = {
            let db = sys.db.as_ref().expect("system font database initialized");
            db.with_face_data(id, |data, index| (Arc::<[u8]>::from(data), index))
        };
        if let Some((bytes, index)) = data {
            let parsed = DueFont::from_bytes(
                bytes.clone(),
                FontSettings {
                    collection_index: index,
                    ..FontSettings::default()
                },
            );
            if let Ok(font) = parsed {
                sys.dynamic
                    .push(FaceEntry::new(Arc::new(font), bytes, index));
                sys.loaded_ids.push(id);
                let face_index = self.faces.len() + sys.dynamic.len() - 1;
                let gid = sys.dynamic[sys.dynamic.len() - 1]
                    .font
                    .lookup_glyph_index(c);
                if gid != 0 {
                    sys.coverage.insert(c, Some(face_index));
                    return Some((face_index, gid));
                }
            }
        }
        sys.coverage.insert(c, None);
        None
    }

    #[cfg(feature = "rtl")]
    fn dynamic_gid(&self, sys: &SysState, index: usize, c: char) -> Option<u16> {
        let dynamic_index = index.checked_sub(self.faces.len())?;
        let gid = sys.dynamic.get(dynamic_index)?.font.lookup_glyph_index(c);
        (gid != 0).then_some(gid)
    }

    /// Pick one face for a whole script run: the first face covering every
    /// base letter, else the first covering the whole run, else the face
    /// covering the most base letters.
    #[cfg(feature = "rtl")]
    fn face_for_run(&self, run: &str) -> usize {
        let chars: Vec<char> = run.chars().collect();
        let base: Vec<char> = chars
            .iter()
            .copied()
            .filter(|c| !is_neutral_script(*c))
            .collect();
        for &c in &base {
            let _ = self.ensure_coverage(c);
        }
        let total = self.face_count();
        if !base.is_empty() {
            for index in 0..total {
                if base.iter().all(|&c| self.face_covers(index, c)) {
                    return index;
                }
            }
        }
        for &c in &chars {
            let _ = self.ensure_coverage(c);
        }
        let total = self.face_count();
        for index in 0..total {
            if chars.iter().all(|&c| self.face_covers(index, c)) {
                return index;
            }
        }
        let mut best_index = 0usize;
        let mut best_count = 0usize;
        for index in 0..total {
            let count = base.iter().filter(|&&c| self.face_covers(index, c)).count();
            if count > best_count {
                best_count = count;
                best_index = index;
            }
        }
        best_index
    }
}

/// Load a FontSet: primary face plus configured fallbacks.
pub fn load_font_set(primary: &str, fallback: &[String]) -> Result<Arc<FontSet>, String> {
    FontSet::load(primary, fallback)
}

fn is_embedded_alias(family: &str) -> bool {
    let normalized = family.trim().to_ascii_lowercase();
    matches!(
        normalized.as_str(),
        "jetbrainsmono nerd font" | "jetbrains mono nerd font" | "jetbrainsmono nf"
    )
}

fn is_font_path(entry: &str) -> bool {
    if entry.contains('/') || entry.contains('\\') {
        return true;
    }
    let lower = entry.to_ascii_lowercase();
    lower.ends_with(".ttf") || lower.ends_with(".otf") || lower.ends_with(".ttc")
}

fn load_system_db() -> Database {
    let mut db = Database::new();
    db.load_system_fonts();
    db
}

fn embedded_face() -> Result<FaceEntry, String> {
    let bytes: Arc<[u8]> = Arc::from(EMBEDDED_NERD);
    let font = DueFont::from_bytes(bytes.clone(), FontSettings::default())
        .map_err(|err| format!("cannot parse embedded font: {err}"))?;
    Ok(FaceEntry::new(Arc::new(font), bytes, 0))
}

fn load_primary_entry(primary: &str, db: &mut Option<Database>) -> Result<FaceEntry, String> {
    if is_embedded_alias(primary) {
        if let Ok(entry) = embedded_face() {
            return Ok(entry);
        }
    }
    let db = db.get_or_insert_with(load_system_db);
    primary_face_from_db(db, primary)
}

fn primary_face_from_db(db: &Database, family: &str) -> Result<FaceEntry, String> {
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
    let bytes: Arc<[u8]> = Arc::from(data);
    let font = DueFont::from_bytes(
        bytes.clone(),
        FontSettings {
            collection_index: index,
            ..FontSettings::default()
        },
    )
    .map_err(|err| format!("cannot parse font '{family}': {err}"))?;
    Ok(FaceEntry::new(Arc::new(font), bytes, index))
}

fn fallback_face_from_db(db: &Database, family: &str) -> Result<FaceEntry, String> {
    let families = [Family::Name(family)];
    let query = Query {
        families: &families,
        weight: Weight::NORMAL,
        stretch: Stretch::Normal,
        style: Style::Normal,
    };
    let id = db
        .query(&query)
        .or_else(|| {
            db.faces()
                .find(|face| {
                    face.families
                        .iter()
                        .any(|(name, _)| name.eq_ignore_ascii_case(family))
                })
                .map(|face| face.id)
        })
        .ok_or_else(|| format!("font family '{family}' not found"))?;
    let (data, index) = db
        .with_face_data(id, |data, index| (data.to_vec(), index))
        .ok_or_else(|| format!("cannot read font data for '{family}'"))?;
    let bytes: Arc<[u8]> = Arc::from(data);
    let font = DueFont::from_bytes(
        bytes.clone(),
        FontSettings {
            collection_index: index,
            ..FontSettings::default()
        },
    )
    .map_err(|err| format!("cannot parse font '{family}': {err}"))?;
    Ok(FaceEntry::new(Arc::new(font), bytes, index))
}

fn face_from_path(path: &str) -> Result<Vec<FaceEntry>, String> {
    // Fallback font paths come from configuration: read them through the
    // bounded regular-file reader so a FIFO, device, or oversized file cannot
    // hang startup or exhaust memory.
    let data =
        crate::util::read_regular_bounded(std::path::Path::new(path), crate::util::MAX_FILE_BYTES)
            .map_err(|err| format!("cannot read '{path}': {}", err.describe()))?;
    let bytes: Arc<[u8]> = Arc::from(data);
    let try_index = |index: u32| -> Option<FaceEntry> {
        let font = DueFont::from_bytes(
            bytes.clone(),
            FontSettings {
                collection_index: index,
                ..FontSettings::default()
            },
        )
        .ok()?;
        Some(FaceEntry::new(Arc::new(font), bytes.clone(), index))
    };
    if let Some(entry) = try_index(0) {
        return Ok(vec![entry]);
    }
    // Font collections: try the remaining faces detected from the ttcf header.
    if bytes.len() >= 12 && &bytes[..4] == b"ttcf" {
        let count = u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
        for index in 1..count.min(64) {
            if let Some(entry) = try_index(index) {
                return Ok(vec![entry]);
            }
        }
    }
    Err(format!("cannot parse font file '{path}'"))
}

/// Load the best matching system font using fontdb's fontconfig-aware
/// database. Falls back to generic monospace/sans-serif and finally any face.
pub fn load_font(family: &str) -> Result<Arc<DueFont>, String> {
    let mut db: Option<Database> = None;
    let entry = load_primary_entry(family, &mut db)?;
    #[cfg(feature = "rtl")]
    register_font(&entry.font, entry.bytes.clone(), entry.index);
    Ok(entry.font)
}

#[cfg(feature = "rtl")]
struct RegisteredFont {
    ptr: usize,
    font: Weak<DueFont>,
    bytes: Arc<[u8]>,
    index: u32,
}

#[cfg(feature = "rtl")]
static REGISTERED_FONTS: Mutex<Vec<RegisteredFont>> = Mutex::new(Vec::new());

/// Remember the bytes of a font returned by load_font so TextRenderer::new
/// can still shape with it (TextRenderer::new only receives Arc<DueFont>).
#[cfg(feature = "rtl")]
fn register_font(font: &Arc<DueFont>, bytes: Arc<[u8]>, index: u32) {
    let mut list = REGISTERED_FONTS
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    list.retain(|entry| entry.font.strong_count() > 0);
    list.push(RegisteredFont {
        ptr: Arc::as_ptr(font) as usize,
        font: Arc::downgrade(font),
        bytes,
        index,
    });
}

#[cfg(feature = "rtl")]
fn lookup_registered_font(font: &Arc<DueFont>) -> Option<(Arc<[u8]>, u32)> {
    let mut list = REGISTERED_FONTS
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    list.retain(|entry| entry.font.strong_count() > 0);
    let ptr = Arc::as_ptr(font) as usize;
    list.iter()
        .find(|entry| entry.ptr == ptr)
        .map(|entry| (entry.bytes.clone(), entry.index))
}

/// Whether the first missing-glyph warning has been printed.
static MISSING_GLYPH_WARNED: AtomicBool = AtomicBool::new(false);

fn warn_missing(c: char) {
    if !MISSING_GLYPH_WARNED.swap(true, Ordering::Relaxed) {
        eprintln!(
            "foto: warning: no font covers U+{:04X}; drawing a tofu box",
            c as u32
        );
    }
}

#[cfg(feature = "rtl")]
fn preferred_family_rank(info: &fontdb::FaceInfo) -> usize {
    const PREFERRED: [&str; 5] = [
        "scheherazade",
        "amiri",
        "noto sans arabic",
        "noto naskh arabic",
        "dejavu",
    ];
    let mut best = usize::MAX;
    for (family, _) in &info.families {
        let lower = family.to_ascii_lowercase();
        for (rank, needle) in PREFERRED.iter().enumerate() {
            if lower.contains(needle) && rank < best {
                best = rank;
            }
        }
    }
    best
}

#[cfg(feature = "rtl")]
fn scan_for_char(db: &Database, loaded: &[fontdb::ID], c: char) -> Option<fontdb::ID> {
    let mut first: Option<fontdb::ID> = None;
    let mut best: Option<(usize, fontdb::ID)> = None;
    for info in db.faces() {
        if loaded.contains(&info.id) {
            continue;
        }
        let covers = db
            .with_face_data(info.id, |data, index| {
                rustybuzz::ttf_parser::Face::parse(data, index)
                    .ok()
                    .and_then(|face| face.glyph_index(c))
                    .is_some()
            })
            .unwrap_or(false);
        if !covers {
            continue;
        }
        if first.is_none() {
            first = Some(info.id);
        }
        let rank = preferred_family_rank(info);
        if best.is_none_or(|(best_rank, _)| rank < best_rank) {
            best = Some((rank, info.id));
        }
        if best.is_some_and(|(rank, _)| rank == 0) {
            break;
        }
    }
    best.map(|(_, id)| id).or(first)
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

#[cfg(feature = "rtl")]
#[derive(Clone, Copy)]
struct PlacedGlyph {
    face: usize,
    gid: u16,
    x_offset: f32,
    y_offset: f32,
    advance: f32,
    char_index: usize,
}

#[cfg(feature = "rtl")]
struct ShapedLayout {
    glyphs: Vec<PlacedGlyph>,
    width: f32,
}

#[cfg(feature = "rtl")]
impl ShapedLayout {
    fn empty() -> Self {
        Self {
            glyphs: Vec::new(),
            width: 0.0,
        }
    }
}

#[cfg(feature = "rtl")]
impl TextDirection {
    fn bidi_level(self) -> Option<Level> {
        match self {
            TextDirection::Auto => None,
            TextDirection::Ltr => Some(LTR_LEVEL),
            TextDirection::Rtl => Some(RTL_LEVEL),
        }
    }
}

pub struct TextRenderer {
    fonts: Arc<FontSet>,
    px: f32,
    ascent: f32,
    descent: f32,
    line_height: f32,
    glyphs: HashMap<(usize, u16), Glyph>,
    atlas: Vec<u8>,
    shelf_x: usize,
    shelf_y: usize,
    shelf_height: usize,
    #[cfg(feature = "rtl")]
    plans: Mutex<HashMap<(usize, u32, bool), ShapePlan>>,
}

impl TextRenderer {
    /// Wrap a single font in a one-face FontSet. Under "rtl" the font bytes
    /// registered by load_font are recovered so shaping still works.
    pub fn new(font: Arc<DueFont>, px: f32) -> Self {
        let empty: Arc<[u8]> = Arc::from(Vec::new());
        #[cfg(feature = "rtl")]
        let (bytes, index) = lookup_registered_font(&font).unwrap_or((empty, 0));
        #[cfg(not(feature = "rtl"))]
        let (bytes, index) = (empty, 0u32);
        let fonts = Arc::new(FontSet::from_single(font, bytes, index));
        Self::new_with_fonts(fonts, px)
    }

    /// Build a renderer over a FontSet (primary + fallbacks + system coverage).
    pub fn new_with_fonts(fonts: Arc<FontSet>, px: f32) -> Self {
        let px = px.max(1.0);
        let (ascent, descent, line_height) = match fonts.primary().horizontal_line_metrics(px) {
            Some(metrics) => (metrics.ascent, metrics.descent, metrics.new_line_size),
            None => (px * 0.8, -px * 0.2, px * 1.2),
        };
        TextRenderer {
            fonts,
            px,
            ascent,
            descent,
            line_height,
            glyphs: HashMap::new(),
            atlas: vec![0u8; ATLAS_WIDTH * ATLAS_HEIGHT],
            shelf_x: 0,
            shelf_y: 0,
            shelf_height: 0,
            #[cfg(feature = "rtl")]
            plans: Mutex::new(HashMap::new()),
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

    fn resolve_char(&self, c: char) -> Option<(usize, u16)> {
        #[cfg(feature = "rtl")]
        {
            self.fonts.ensure_coverage(c)
        }
        #[cfg(not(feature = "rtl"))]
        {
            self.fonts.configured_face_for(c)
        }
    }

    fn advance_for(&self, face: usize, gid: u16) -> f32 {
        if let Some(glyph) = self.glyphs.get(&(face, gid)) {
            return glyph.advance;
        }
        match self.fonts.face_font(face) {
            Some(font) => font.metrics_indexed(gid, self.px).advance_width,
            None => self.tofu_advance(),
        }
    }

    fn char_advance(&self, c: char) -> f32 {
        match self.resolve_char(c) {
            Some((face, gid)) => self.advance_for(face, gid),
            None => self.tofu_advance(),
        }
    }

    fn text_width_plain(&self, text: &str) -> f32 {
        text.chars().map(|c| self.char_advance(c)).sum()
    }

    /// Width that [`TextRenderer::draw_text`] actually uses for `text` in a
    /// box of `max_width`: the full advance width, or the truncated width
    /// including the trailing ellipsis when the text does not fit.
    pub fn drawn_width(&self, text: &str, max_width: f32) -> f32 {
        self.drawn_width_directional(text, TextDirection::Ltr, max_width)
    }

    /// Width that `draw_text_styled` uses for `text` in a box of `max_width`
    /// with an explicit paragraph direction.
    pub fn drawn_width_directional(
        &self,
        text: &str,
        direction: TextDirection,
        max_width: f32,
    ) -> f32 {
        if text.is_empty() || max_width <= 0.0 {
            return 0.0;
        }
        #[cfg(feature = "rtl")]
        {
            let bidi = ParagraphBidiInfo::new(text, direction.bidi_level());
            if bidi.is_pure_ltr && !bidi.paragraph_level.is_rtl() && self.primary_covers_all(text) {
                self.drawn_width_plain(text, max_width)
            } else {
                self.layout_rtl(text, direction, max_width).1
            }
        }
        #[cfg(not(feature = "rtl"))]
        {
            let _ = direction;
            self.drawn_width_plain(text, max_width)
        }
    }

    fn drawn_width_plain(&self, text: &str, max_width: f32) -> f32 {
        let total = self.text_width_plain(text);
        if total <= max_width {
            return total;
        }
        let ellipsis_width = self.char_advance('…');
        if ellipsis_width > max_width {
            return 0.0;
        }
        let budget = max_width - ellipsis_width;
        let mut width = 0.0f32;
        for c in text.chars() {
            let advance = self.char_advance(c);
            if width + advance > budget {
                break;
            }
            width += advance;
        }
        width + ellipsis_width
    }

    /// Width of text. Under "rtl" strings that need bidi/shaping use the shaped
    /// width (Auto direction); pure-LTR strings keep summing per-char advances.
    pub fn text_width(&self, text: &str) -> f32 {
        #[cfg(feature = "rtl")]
        let width = self.text_width_directional(text, TextDirection::Auto);
        #[cfg(not(feature = "rtl"))]
        let width = self.text_width_plain(text);
        width
    }

    /// Whether the text engine can draw `c` (primary font or a configured
    /// fallback). Callers use this to pick a glyph the current font set
    /// actually covers instead of rendering tofu.
    pub fn covers_char(&self, c: char) -> bool {
        self.resolve_char(c).is_some()
    }

    /// Width of text laid out with an explicit paragraph direction.
    pub fn text_width_directional(&self, text: &str, direction: TextDirection) -> f32 {
        #[cfg(feature = "rtl")]
        let width = {
            let bidi = ParagraphBidiInfo::new(text, direction.bidi_level());
            if text.is_empty()
                || (bidi.is_pure_ltr
                    && !bidi.paragraph_level.is_rtl()
                    && self.primary_covers_all(text))
            {
                self.text_width_plain(text)
            } else {
                self.layout_shaped(text, direction).width
            }
        };
        #[cfg(not(feature = "rtl"))]
        let width = {
            // Core build: bidi/shaping stay dormant; Rtl behaves like Ltr.
            let _ = direction;
            self.text_width_plain(text)
        };
        width
    }

    fn reset_atlas(&mut self) {
        self.atlas.fill(0);
        self.glyphs.clear();
        self.shelf_x = 0;
        self.shelf_y = 0;
        self.shelf_height = 0;
    }

    fn pack_bitmap(&mut self, width: usize, height: usize, bitmap: &[u8]) -> (usize, usize, bool) {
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
        (atlas_x, atlas_y, has_bitmap)
    }

    fn glyph_for(&mut self, face: usize, gid: u16) -> Glyph {
        let key = (face, gid);
        if let Some(glyph) = self.glyphs.get(&key) {
            return *glyph;
        }
        let Some(font) = self.fonts.face_font(face) else {
            return self.tofu_glyph();
        };
        let (metrics, bitmap) = font.rasterize_indexed(gid, self.px);
        let (atlas_x, atlas_y, has_bitmap) =
            self.pack_bitmap(metrics.width, metrics.height, &bitmap);
        let glyph = Glyph {
            advance: metrics.advance_width,
            xmin: metrics.xmin,
            ymin: metrics.ymin,
            width: metrics.width,
            height: metrics.height,
            atlas_x,
            atlas_y,
            has_bitmap,
        };
        self.glyphs.insert(key, glyph);
        glyph
    }

    fn tofu_dims(px: f32) -> (usize, usize, f32) {
        let width = (px * 0.6).round().max(1.0) as usize;
        let height = (px * 0.75).round().max(1.0) as usize;
        let advance = width as f32 + px * 0.1;
        (width, height, advance)
    }

    fn tofu_advance(&self) -> f32 {
        Self::tofu_dims(self.px).2
    }

    /// A hollow box used when no loaded face covers a character.
    fn tofu_glyph(&mut self) -> Glyph {
        let key = (TOFU_FACE, 0u16);
        if let Some(glyph) = self.glyphs.get(&key) {
            return *glyph;
        }
        let (width, height, advance) = Self::tofu_dims(self.px);
        let mut bitmap = vec![0u8; width * height];
        let border = ((self.px / 12.0).round().max(1.0) as usize)
            .min((width.min(height) / 2).max(1))
            .max(1);
        for (y, row) in bitmap.chunks_mut(width).enumerate() {
            for (x, px) in row.iter_mut().enumerate() {
                let edge = x < border || y < border || x + border >= width || y + border >= height;
                if edge {
                    *px = 255;
                }
            }
        }
        let (atlas_x, atlas_y, has_bitmap) = self.pack_bitmap(width, height, &bitmap);
        let glyph = Glyph {
            advance,
            xmin: 0,
            ymin: 0,
            width,
            height,
            atlas_x,
            atlas_y,
            has_bitmap,
        };
        self.glyphs.insert(key, glyph);
        glyph
    }

    fn char_glyph(&mut self, c: char) -> Glyph {
        match self.resolve_char(c) {
            Some((face, gid)) => self.glyph_for(face, gid),
            None => {
                warn_missing(c);
                self.tofu_glyph()
            }
        }
    }

    /// Character-by-character renderer: the core build path and the pure-LTR
    /// fast path of the "rtl" build. Draws inside [x, x + max_width].
    #[allow(clippy::too_many_arguments)]
    fn draw_unshaped(
        &mut self,
        pixmap: &mut PixmapMut,
        x: f32,
        baseline: f32,
        text: &str,
        color: Color,
        highlight_color: Color,
        positions: &[u32],
        max_width: f32,
        align: TextAlign,
    ) -> f32 {
        let chars: Vec<char> = text.chars().collect();
        let total = self.text_width_plain(text);
        let mut draw_chars: Vec<char> = Vec::with_capacity(chars.len() + 1);
        let used = if total > max_width {
            let ellipsis = '…';
            let ellipsis_width = self.char_advance(ellipsis);
            if ellipsis_width > max_width {
                return 0.0;
            }
            let budget = max_width - ellipsis_width;
            let mut width = 0.0f32;
            let mut shown = 0usize;
            for (index, &c) in chars.iter().enumerate() {
                let advance = self.char_advance(c);
                if width + advance > budget {
                    break;
                }
                width += advance;
                shown = index + 1;
            }
            draw_chars.extend_from_slice(&chars[..shown]);
            draw_chars.push(ellipsis);
            width + ellipsis_width
        } else {
            draw_chars.extend_from_slice(&chars);
            total
        };
        let start_x = match align {
            TextAlign::Start => x,
            TextAlign::Center => x + (max_width - used).max(0.0) / 2.0,
            TextAlign::End => x + (max_width - used).max(0.0),
        };
        let mut pen_x = start_x;
        for (index, &c) in draw_chars.iter().enumerate() {
            let highlighted = positions.binary_search(&(index as u32)).is_ok();
            let glyph_color = if highlighted { highlight_color } else { color };
            let glyph = self.char_glyph(c);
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
        used
    }

    /// Draw text within the box [x, x + max_width] with direction/alignment.
    /// `positions` are highlight indices into text.chars() of the original
    /// logical text (before truncation).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_text_styled(
        &mut self,
        pixmap: &mut PixmapMut,
        x: f32,
        baseline: f32,
        text: &str,
        color: Color,
        highlight_color: Color,
        positions: &[u32],
        max_width: f32,
        direction: TextDirection,
        align: TextAlign,
    ) -> f32 {
        if text.is_empty() || max_width <= 0.0 {
            return 0.0;
        }
        #[cfg(feature = "rtl")]
        let used = self.draw_text_styled_rtl(
            pixmap,
            x,
            baseline,
            text,
            color,
            highlight_color,
            positions,
            max_width,
            direction,
            align,
        );
        #[cfg(not(feature = "rtl"))]
        let used = {
            // Core build: bidi/shaping stay dormant; Rtl renders like Ltr.
            let _ = direction;
            self.draw_unshaped(
                pixmap,
                x,
                baseline,
                text,
                color,
                highlight_color,
                positions,
                max_width,
                align,
            )
        };
        used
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
        self.draw_text_styled(
            pixmap,
            x,
            baseline,
            text,
            color,
            highlight_color,
            positions,
            max_width,
            TextDirection::Ltr,
            TextAlign::Start,
        )
    }

    /// Whether the paragraph's base direction is right-to-left. Always false
    /// in the core build where bidi stays dormant.
    pub fn paragraph_is_rtl(&self, text: &str, direction: TextDirection) -> bool {
        #[cfg(feature = "rtl")]
        {
            ParagraphBidiInfo::new(text, direction.bidi_level())
                .paragraph_level
                .is_rtl()
        }
        #[cfg(not(feature = "rtl"))]
        {
            let _ = (text, direction);
            false
        }
    }

    /// Caret position (x, buffer px) at the logical end of `text` in a box
    /// `[box_x, box_right]` aligned with `align`. Under `rtl` the paragraph's
    /// base direction decides which edge is the logical end, so an ASCII
    /// string in RTL chrome gets the caret at the box's right edge while an
    /// Arabic paragraph gets it at the left edge of its run.
    pub fn caret_x(
        &self,
        text: &str,
        direction: TextDirection,
        align: TextAlign,
        box_x: f32,
        box_right: f32,
    ) -> f32 {
        let width = self.text_width_directional(text, direction);
        let para_rtl = self.paragraph_is_rtl(text, direction);
        match align {
            TextAlign::Start => {
                if para_rtl {
                    box_x
                } else {
                    box_x + width
                }
            }
            TextAlign::End => {
                if para_rtl {
                    box_right - width
                } else {
                    box_right
                }
            }
            TextAlign::Center => {
                let left = box_x + ((box_right - box_x) - width).max(0.0) / 2.0;
                if para_rtl {
                    left
                } else {
                    left + width
                }
            }
        }
    }
}

#[cfg(feature = "rtl")]
impl TextRenderer {
    /// Whether the primary face alone covers every character of text. Pure-LTR
    /// strings satisfying this keep the unchanged char-by-char fast path; any
    /// other string goes through bidi + shaping.
    fn primary_covers_all(&self, text: &str) -> bool {
        let primary = self.fonts.primary();
        text.chars().all(|c| primary.has_glyph(c))
    }

    /// Lay out arbitrary text with bidi visual runs and rustybuzz shaping.
    fn layout_shaped(&self, text: &str, direction: TextDirection) -> ShapedLayout {
        if text.is_empty() {
            return ShapedLayout::empty();
        }
        let bidi = ParagraphBidiInfo::new(text, direction.bidi_level());
        let (_, runs) = bidi.visual_runs(0..text.len());
        let char_starts: Vec<(usize, usize)> = text
            .char_indices()
            .enumerate()
            .map(|(char_index, (byte, _))| (byte, char_index))
            .collect();
        let mut glyphs = Vec::new();
        let mut pen = 0.0f32;
        for run in runs {
            if run.is_empty() {
                continue;
            }
            let run_rtl = bidi
                .levels
                .get(run.start)
                .is_some_and(|level| level.is_rtl());
            let run_text = &text[run.clone()];
            let mut subruns = split_script_runs(run_text, run.start);
            if run_rtl {
                // Within an RTL level run the script sub-runs are stored in
                // logical order; visual order reverses them.
                subruns.reverse();
            }
            for (abs_start, sub, script_tag) in subruns {
                if sub.is_empty() {
                    continue;
                }
                for glyph in self.shape_subrun(sub, abs_start, script_tag, run_rtl, &char_starts) {
                    pen += glyph.advance;
                    glyphs.push(glyph);
                }
            }
        }
        ShapedLayout { glyphs, width: pen }
    }

    /// Shape one script sub-run with one face. Rustybuzz output for RTL is
    /// already in visual order with positive advances.
    fn shape_subrun(
        &self,
        sub: &str,
        abs_start: usize,
        script_tag: u32,
        rtl: bool,
        char_starts: &[(usize, usize)],
    ) -> Vec<PlacedGlyph> {
        let face_index = self.fonts.face_for_run(sub);
        let Some((bytes, collection_index, _font)) = self.fonts.face_handles(face_index) else {
            return self.unshaped_run(sub, abs_start, rtl, face_index, char_starts);
        };
        if bytes.is_empty() {
            return self.unshaped_run(sub, abs_start, rtl, face_index, char_starts);
        }
        let Some(mut face) = HbFace::from_slice(&bytes, collection_index) else {
            return self.unshaped_run(sub, abs_start, rtl, face_index, char_starts);
        };
        let ppem = self.px.round().clamp(1.0, f32::from(u16::MAX)) as u16;
        face.set_pixels_per_em(Some((ppem, ppem)));
        let hb_dir = if rtl {
            HbDirection::RightToLeft
        } else {
            HbDirection::LeftToRight
        };
        let hb_script = HbScript::from_iso15924_tag(Tag::from_bytes(&script_tag.to_be_bytes()))
            .unwrap_or(rustybuzz::script::UNKNOWN);
        let plan_key = (face_index, script_tag, rtl);
        let output = {
            let mut plans = self.plans.lock().unwrap_or_else(|err| err.into_inner());
            plans
                .entry(plan_key)
                .or_insert_with(|| ShapePlan::new(&face, hb_dir, Some(hb_script), None, &[]));
            let plan = plans.get(&plan_key).expect("shape plan cached");
            let mut buffer = UnicodeBuffer::new();
            buffer.push_str(sub);
            buffer.set_direction(hb_dir);
            buffer.set_script(hb_script);
            shape_with_plan(&face, plan, buffer)
        };
        let infos = output.glyph_infos();
        let positions = output.glyph_positions();
        let scale = self.px / face.units_per_em() as f32;
        let tofu_advance = self.tofu_advance();
        let mut glyphs = Vec::with_capacity(infos.len());
        for (info, pos) in infos.iter().zip(positions.iter()) {
            let gid = info.glyph_id as u16;
            let cluster = info.cluster as usize;
            let abs_byte = abs_start + cluster;
            let char_index = char_index_at(char_starts, abs_byte);
            let mut advance = pos.x_advance as f32 * scale;
            if gid == 0 {
                if let Some(c) = sub.get(cluster..).and_then(|rest| rest.chars().next()) {
                    warn_missing(c);
                }
                advance = advance.max(tofu_advance);
            }
            glyphs.push(PlacedGlyph {
                face: face_index,
                gid,
                x_offset: pos.x_offset as f32 * scale,
                y_offset: pos.y_offset as f32 * scale,
                advance,
                char_index,
            });
        }
        glyphs
    }

    /// Fallback when a run cannot be shaped with rustybuzz (for example the
    /// primary font bytes were unavailable): draw characters with metrics.
    fn unshaped_run(
        &self,
        sub: &str,
        abs_start: usize,
        rtl: bool,
        fallback_face: usize,
        char_starts: &[(usize, usize)],
    ) -> Vec<PlacedGlyph> {
        let mut items: Vec<PlacedGlyph> = sub
            .char_indices()
            .map(|(byte, c)| {
                let (face, gid) = match self.resolve_char(c) {
                    Some(found) => found,
                    None => {
                        warn_missing(c);
                        (fallback_face, 0)
                    }
                };
                PlacedGlyph {
                    face,
                    gid,
                    x_offset: 0.0,
                    y_offset: 0.0,
                    advance: self.char_advance(c),
                    char_index: char_index_at(char_starts, abs_start + byte),
                }
            })
            .collect();
        if rtl {
            items.reverse();
        }
        items
    }

    /// Face, glyph id and advance for the truncation ellipsis.
    fn ellipsis_glyph(&self) -> (usize, u16, f32) {
        match self.resolve_char('…') {
            Some((face, gid)) => (face, gid, self.advance_for(face, gid)),
            None => {
                warn_missing('…');
                (0, 0, self.tofu_advance())
            }
        }
    }

    /// Lay out a string inside max_width, truncating from the logical end with
    /// an ellipsis at the visual trailing edge (right for LTR, left for RTL).
    fn layout_rtl(
        &self,
        text: &str,
        direction: TextDirection,
        max_width: f32,
    ) -> (Vec<PlacedGlyph>, f32) {
        let full = self.layout_shaped(text, direction);
        if full.width <= max_width {
            return (full.glyphs, full.width);
        }
        let (ellipsis_face, ellipsis_gid, ellipsis_advance) = self.ellipsis_glyph();
        if ellipsis_advance > max_width {
            return (Vec::new(), 0.0);
        }
        let para_rtl = ParagraphBidiInfo::new(text, direction.bidi_level())
            .paragraph_level
            .is_rtl();
        let chars: Vec<(usize, char)> = text.char_indices().collect();
        let byte_end = |k: usize| -> usize {
            if k == 0 {
                0
            } else {
                let (start, c) = chars[k - 1];
                start + c.len_utf8()
            }
        };
        // Binary search the largest logical prefix that fits with the ellipsis.
        let mut lo = 0usize;
        let mut hi = chars.len();
        let mut best = ShapedLayout::empty();
        while lo + 1 < hi {
            let mid = lo + (hi - lo) / 2;
            let layout = self.layout_shaped(&text[..byte_end(mid)], direction);
            if layout.width + ellipsis_advance <= max_width {
                lo = mid;
                best = layout;
            } else {
                hi = mid;
            }
        }
        // Defensive adjustment in case prefix widths are not strictly monotonic.
        let mut k = lo;
        let mut prefix = if k == 0 { ShapedLayout::empty() } else { best };
        while k > 0 && prefix.width + ellipsis_advance > max_width {
            k -= 1;
            prefix = if k == 0 {
                ShapedLayout::empty()
            } else {
                self.layout_shaped(&text[..byte_end(k)], direction)
            };
        }
        while k + 1 < chars.len() {
            let next = self.layout_shaped(&text[..byte_end(k + 1)], direction);
            if next.width + ellipsis_advance <= max_width {
                k += 1;
                prefix = next;
            } else {
                break;
            }
        }
        let ellipsis = PlacedGlyph {
            face: ellipsis_face,
            gid: ellipsis_gid,
            x_offset: 0.0,
            y_offset: 0.0,
            advance: ellipsis_advance,
            char_index: usize::MAX,
        };
        let mut items = Vec::with_capacity(prefix.glyphs.len() + 1);
        if para_rtl {
            items.push(ellipsis);
            items.extend(prefix.glyphs);
        } else {
            items.extend(prefix.glyphs);
            items.push(ellipsis);
        }
        let used = prefix.width + ellipsis_advance;
        (items, used)
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_text_styled_rtl(
        &mut self,
        pixmap: &mut PixmapMut,
        x: f32,
        baseline: f32,
        text: &str,
        color: Color,
        highlight_color: Color,
        positions: &[u32],
        max_width: f32,
        direction: TextDirection,
        align: TextAlign,
    ) -> f32 {
        let bidi = ParagraphBidiInfo::new(text, direction.bidi_level());
        let para_rtl = bidi.paragraph_level.is_rtl();
        if bidi.is_pure_ltr && !para_rtl && self.primary_covers_all(text) {
            // Pure-LTR strings render through the unchanged char-by-char path.
            return self.draw_unshaped(
                pixmap,
                x,
                baseline,
                text,
                color,
                highlight_color,
                positions,
                max_width,
                align,
            );
        }
        let (items, used) = self.layout_rtl(text, direction, max_width);
        if used <= 0.0 || items.is_empty() {
            return 0.0;
        }
        let start_x = match align {
            TextAlign::Start => x,
            TextAlign::Center => x + (max_width - used).max(0.0) / 2.0,
            TextAlign::End => x + (max_width - used).max(0.0),
        };
        let mut pen = start_x;
        for glyph_item in &items {
            let highlighted = glyph_item.char_index != usize::MAX
                && positions
                    .binary_search(&(glyph_item.char_index as u32))
                    .is_ok();
            let glyph_color = if highlighted { highlight_color } else { color };
            let glyph = if glyph_item.gid == 0 {
                self.tofu_glyph()
            } else {
                self.glyph_for(glyph_item.face, glyph_item.gid)
            };
            let gx = (pen + glyph_item.x_offset + glyph.xmin as f32).round() as i32;
            let gy = (baseline - glyph_item.y_offset - (glyph.ymin + glyph.height as i32) as f32)
                .round() as i32;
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
            pen += glyph_item.advance;
        }
        used
    }
}

#[cfg(feature = "rtl")]
fn is_neutral_script(c: char) -> bool {
    is_neutral_script_value(c.script())
}

#[cfg(feature = "rtl")]
fn is_neutral_script_value(script: UScript) -> bool {
    script == UScript::Common || script == UScript::Inherited || script == UScript::Unknown
}

/// Split a level run into script sub-runs. Common/Inherited characters join
/// the previous real script when adjacent, else the next, else Latin.
#[cfg(feature = "rtl")]
fn split_script_runs(text: &str, base: usize) -> Vec<(usize, &str, u32)> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    if chars.is_empty() {
        return Vec::new();
    }
    let mut effective: Vec<UScript> = chars.iter().map(|(_, c)| c.script()).collect();
    let mut previous: Option<UScript> = None;
    for (i, (_, c)) in chars.iter().enumerate() {
        if is_neutral_script(*c) {
            if let Some(prev) = previous {
                effective[i] = prev;
            }
        } else {
            previous = Some(c.script());
        }
    }
    let mut next: Option<UScript> = None;
    for i in (0..chars.len()).rev() {
        let (_, c) = chars[i];
        if is_neutral_script(c) {
            if is_neutral_script_value(effective[i]) {
                if let Some(following) = next {
                    effective[i] = following;
                }
            }
        } else {
            next = Some(c.script());
        }
    }
    for (i, (_, c)) in chars.iter().enumerate() {
        if is_neutral_script(*c) && is_neutral_script_value(effective[i]) {
            effective[i] = UScript::Latin;
        }
    }
    let mut runs = Vec::new();
    let mut start = 0usize;
    for i in 1..=chars.len() {
        if i == chars.len() || effective[i] != effective[start] {
            let byte_start = chars[start].0;
            let byte_end = if i < chars.len() {
                chars[i].0
            } else {
                text.len()
            };
            runs.push((
                base + byte_start,
                &text[byte_start..byte_end],
                effective[start].as_iso15924_tag(),
            ));
            start = i;
        }
    }
    runs
}

#[cfg(feature = "rtl")]
fn char_index_at(starts: &[(usize, usize)], byte: usize) -> usize {
    let pos = starts.partition_point(|&(start, _)| start <= byte);
    starts
        .get(pos.saturating_sub(1))
        .map(|&(_, index)| index)
        .unwrap_or(0)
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
            data[idx + 3] = ((alpha + (data[idx + 3] as u32 * inv + 127) / 255).min(255)) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_font_path() -> String {
        format!(
            "{}/tests/fixtures/fonts/ScheherazadeNew-Regular.ttf",
            env!("CARGO_MANIFEST_DIR")
        )
    }

    fn fixture_available() -> bool {
        std::path::Path::new(&fixture_font_path()).is_file()
    }

    fn white() -> Color {
        Color::rgba(255, 255, 255, 255)
    }

    fn red() -> Color {
        Color::rgba(255, 0, 0, 255)
    }

    fn painted(pixmap: &tiny_skia::Pixmap) -> bool {
        pixmap
            .data()
            .as_chunks::<4>()
            .0
            .iter()
            .any(|px| px[0] > 0 || px[1] > 0 || px[2] > 0)
    }

    #[cfg(feature = "rtl")]
    fn red_pixels(pixmap: &tiny_skia::Pixmap) -> usize {
        pixmap
            .data()
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[0] > 0 && px[1] == 0 && px[2] == 0 && px[3] > 0)
            .count()
    }

    fn leftmost_painted_col(pixmap: &tiny_skia::Pixmap) -> Option<u32> {
        let width = pixmap.width();
        for (index, px) in pixmap.data().as_chunks::<4>().0.iter().enumerate() {
            if px[0] > 0 || px[1] > 0 || px[2] > 0 {
                return Some(index as u32 % width);
            }
        }
        None
    }

    #[test]
    fn renders_text_into_a_pixmap_when_fonts_exist() {
        let Ok(font) = load_font("JetBrainsMono Nerd Font") else {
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

    #[test]
    fn font_set_loads_fallback_path_and_skips_missing_entries() {
        if !fixture_available() {
            return;
        }
        let fonts = FontSet::load(
            "JetBrainsMono Nerd Font",
            &[
                fixture_font_path(),
                "/definitely/missing/font.ttf".to_string(),
                "No Such Family Name".to_string(),
            ],
        )
        .expect("primary loads");
        assert_eq!(fonts.face_count(), 2);
        assert!(fonts.primary().has_glyph('A'));
        assert!(fonts.face_font(1).expect("fallback face").has_glyph('م'));
        let loaded = load_font_set("JetBrainsMono Nerd Font", &[fixture_font_path()])
            .expect("load_font_set");
        assert_eq!(loaded.face_count(), 2);
    }

    #[test]
    fn covers_char_reports_primary_and_fallback_coverage() {
        let fonts = FontSet::load("JetBrainsMono Nerd Font", &[]).expect("embedded");
        let renderer = TextRenderer::new_with_fonts(fonts, 20.0);
        // 'A' is in the embedded primary. An Arabic letter is not covered by
        // the embedded font; under rtl the coverage scan may find a system
        // font (this host ships Scheherazade New), so only assert the miss
        // when system fallback scanning is compiled out.
        assert!(renderer.covers_char('A'));
        #[cfg(not(feature = "rtl"))]
        assert!(!renderer.covers_char('م'));
        if fixture_available() {
            let fonts =
                FontSet::load("JetBrainsMono Nerd Font", &[fixture_font_path()]).expect("fallback");
            let renderer = TextRenderer::new_with_fonts(fonts, 20.0);
            assert!(renderer.covers_char('م'));
        }
    }

    #[test]
    fn latin_text_width_is_unchanged() {
        let fonts = FontSet::load("JetBrainsMono Nerd Font", &[]).expect("embedded");
        let renderer = TextRenderer::new_with_fonts(fonts, 20.0);
        let expected: f32 = "Hello"
            .chars()
            .map(|c| renderer.fonts.primary().metrics(c, 20.0).advance_width)
            .sum();
        assert!(expected > 0.0);
        assert_eq!(renderer.text_width("Hello"), expected);
    }

    #[test]
    fn pure_ltr_styled_matches_draw_text_pixels() {
        let fonts = FontSet::load("JetBrainsMono Nerd Font", &[]).expect("embedded");
        let mut renderer = TextRenderer::new_with_fonts(fonts, 20.0);
        let mut old_pixmap = tiny_skia::Pixmap::new(200, 50).unwrap();
        let mut new_pixmap = tiny_skia::Pixmap::new(200, 50).unwrap();
        let old_used = renderer.draw_text(
            &mut old_pixmap.as_mut(),
            5.0,
            30.0,
            "Hello",
            white(),
            red(),
            &[0],
            190.0,
        );
        let new_used = renderer.draw_text_styled(
            &mut new_pixmap.as_mut(),
            5.0,
            30.0,
            "Hello",
            white(),
            red(),
            &[0],
            190.0,
            TextDirection::Ltr,
            TextAlign::Start,
        );
        assert_eq!(old_used, new_used);
        assert!(old_used > 0.0);
        assert!(painted(&new_pixmap));
        assert_eq!(old_pixmap.data(), new_pixmap.data());
    }

    #[test]
    fn styled_alignment_shifts_text_within_box() {
        let fonts = FontSet::load("JetBrainsMono Nerd Font", &[]).expect("embedded");
        let mut renderer = TextRenderer::new_with_fonts(fonts, 20.0);
        let mut start = tiny_skia::Pixmap::new(300, 50).unwrap();
        let mut center = tiny_skia::Pixmap::new(300, 50).unwrap();
        let mut end = tiny_skia::Pixmap::new(300, 50).unwrap();
        let used_start = renderer.draw_text_styled(
            &mut start.as_mut(),
            10.0,
            30.0,
            "Hi",
            white(),
            red(),
            &[],
            200.0,
            TextDirection::Ltr,
            TextAlign::Start,
        );
        let used_center = renderer.draw_text_styled(
            &mut center.as_mut(),
            10.0,
            30.0,
            "Hi",
            white(),
            red(),
            &[],
            200.0,
            TextDirection::Ltr,
            TextAlign::Center,
        );
        let used_end = renderer.draw_text_styled(
            &mut end.as_mut(),
            10.0,
            30.0,
            "Hi",
            white(),
            red(),
            &[],
            200.0,
            TextDirection::Ltr,
            TextAlign::End,
        );
        assert_eq!(used_start, used_center);
        assert_eq!(used_start, used_end);
        let start_left = leftmost_painted_col(&start).expect("start painted");
        let center_left = leftmost_painted_col(&center).expect("center painted");
        let end_left = leftmost_painted_col(&end).expect("end painted");
        assert!(
            center_left > start_left,
            "center {center_left} should be right of start {start_left}"
        );
        assert!(
            end_left > center_left,
            "end {end_left} should be right of center {center_left}"
        );
    }

    #[test]
    fn fallback_face_renders_arabic_without_shaping_or_panic() {
        if !fixture_available() {
            return;
        }
        let fonts = FontSet::load("JetBrainsMono Nerd Font", &[fixture_font_path()]).expect("load");
        assert!(
            !fonts.primary().has_glyph('م'),
            "embedded subset should not cover Arabic"
        );
        assert!(fonts.face_font(1).expect("fallback face").has_glyph('م'));
        let mut renderer = TextRenderer::new_with_fonts(fonts, 32.0);
        let mut pixmap = tiny_skia::Pixmap::new(260, 80).unwrap();
        let used = renderer.draw_text(
            &mut pixmap.as_mut(),
            10.0,
            50.0,
            "مرحبا",
            white(),
            red(),
            &[],
            240.0,
        );
        assert!(used > 0.0);
        assert!(painted(&pixmap));
    }

    #[test]
    fn missing_glyph_draws_tofu_without_panicking() {
        let fonts = FontSet::load("JetBrainsMono Nerd Font", &[]).expect("embedded");
        let mut renderer = TextRenderer::new_with_fonts(fonts, 24.0);
        let mut pixmap = tiny_skia::Pixmap::new(160, 60).unwrap();
        let used = renderer.draw_text_styled(
            &mut pixmap.as_mut(),
            5.0,
            40.0,
            "A\u{13000}B",
            white(),
            red(),
            &[],
            150.0,
            TextDirection::Ltr,
            TextAlign::Start,
        );
        assert!(used > 0.0);
        assert!(painted(&pixmap));
    }

    #[cfg(feature = "rtl")]
    #[test]
    fn rtl_mixed_text_bidi_visual_order() {
        if !fixture_available() {
            return;
        }
        let fonts = FontSet::load("JetBrainsMono Nerd Font", &[fixture_font_path()]).expect("load");
        let mut renderer = TextRenderer::new_with_fonts(fonts, 32.0);
        let layout = renderer.layout_shaped("abc مرحبا def", TextDirection::Auto);
        let indices: Vec<usize> = layout.glyphs.iter().map(|g| g.char_index).collect();
        assert!(layout.width > 0.0);
        assert_eq!(
            &indices[..4],
            &[0, 1, 2, 3],
            "leading Latin run stays leftmost and logical: {indices:?}"
        );
        assert_eq!(
            &indices[indices.len() - 4..],
            &[9, 10, 11, 12],
            "trailing Latin run is rightmost and logical: {indices:?}"
        );
        let arabic: Vec<usize> = indices
            .iter()
            .copied()
            .filter(|&index| (4..=8).contains(&index))
            .collect();
        assert!(
            !arabic.is_empty(),
            "Arabic clusters must be covered: {indices:?}"
        );
        assert!(indices.iter().all(|&index| index <= 12));
        let mut pixmap = tiny_skia::Pixmap::new(420, 80).unwrap();
        let used = renderer.draw_text_styled(
            &mut pixmap.as_mut(),
            10.0,
            50.0,
            "abc مرحبا def",
            white(),
            red(),
            &[],
            400.0,
            TextDirection::Auto,
            TextAlign::Start,
        );
        assert!(used > 0.0);
        assert!(painted(&pixmap));
    }

    #[cfg(feature = "rtl")]
    #[test]
    fn rtl_arabic_shaping_uses_fallback_face_and_joining_forms() {
        if !fixture_available() {
            return;
        }
        let fonts = FontSet::load("JetBrainsMono Nerd Font", &[fixture_font_path()]).expect("load");
        let fallback = fonts.face_font(1).expect("fallback face");
        let mut renderer = TextRenderer::new_with_fonts(fonts, 32.0);
        let text = "مرحبا";
        let layout = renderer.layout_shaped(text, TextDirection::Auto);
        assert!(!layout.glyphs.is_empty());
        assert!(
            layout.glyphs.iter().all(|g| g.face == 1),
            "Arabic must stay on the fallback face: {:?}",
            layout.glyphs.iter().map(|g| g.face).collect::<Vec<_>>()
        );
        let chars: Vec<char> = text.chars().collect();
        let mut altered = false;
        for glyph in &layout.glyphs {
            if let Some(c) = chars.get(glyph.char_index) {
                if glyph.gid != fallback.lookup_glyph_index(*c) {
                    altered = true;
                }
            }
        }
        assert!(
            altered,
            "shaping must pick joining forms distinct from isolated glyphs"
        );
        assert!(layout.glyphs.len() <= text.chars().count());
        let mut pixmap = tiny_skia::Pixmap::new(260, 80).unwrap();
        let used = renderer.draw_text_styled(
            &mut pixmap.as_mut(),
            10.0,
            50.0,
            text,
            white(),
            red(),
            &[],
            240.0,
            TextDirection::Auto,
            TextAlign::Start,
        );
        assert!(used > 0.0);
        assert!(painted(&pixmap));
    }

    #[cfg(feature = "rtl")]
    #[test]
    fn rtl_highlight_maps_to_original_char_indices() {
        if !fixture_available() {
            return;
        }
        let fonts = FontSet::load("JetBrainsMono Nerd Font", &[fixture_font_path()]).expect("load");
        let mut renderer = TextRenderer::new_with_fonts(fonts, 32.0);
        let mut plain = tiny_skia::Pixmap::new(260, 80).unwrap();
        let mut marked = tiny_skia::Pixmap::new(260, 80).unwrap();
        renderer.draw_text_styled(
            &mut plain.as_mut(),
            10.0,
            50.0,
            "مرحبا",
            white(),
            red(),
            &[],
            240.0,
            TextDirection::Auto,
            TextAlign::Start,
        );
        renderer.draw_text_styled(
            &mut marked.as_mut(),
            10.0,
            50.0,
            "مرحبا",
            white(),
            red(),
            &[0],
            240.0,
            TextDirection::Auto,
            TextAlign::Start,
        );
        assert_eq!(red_pixels(&plain), 0, "no highlight without positions");
        assert!(
            red_pixels(&marked) > 0,
            "highlighting char 0 must color a glyph"
        );
    }

    #[cfg(feature = "rtl")]
    #[test]
    fn rtl_truncation_keeps_ellipsis_at_visual_trailing_edge() {
        if !fixture_available() {
            return;
        }
        let fonts = FontSet::load("JetBrainsMono Nerd Font", &[fixture_font_path()]).expect("load");
        let mut renderer = TextRenderer::new_with_fonts(fonts, 32.0);
        let text = "مرحبا بكم في البرنامج";
        let full = renderer.text_width_directional(text, TextDirection::Auto);
        assert!(full > 0.0);
        let max_width = full * 0.55;
        let (items, used) = renderer.layout_rtl(text, TextDirection::Auto, max_width);
        assert!(used > 0.0);
        assert!(
            used <= max_width + 0.001,
            "truncated width {used} exceeds {max_width}"
        );
        assert_eq!(
            items.first().map(|g| g.char_index),
            Some(usize::MAX),
            "ellipsis must be leftmost for RTL: {:?}",
            items.iter().map(|g| g.char_index).collect::<Vec<_>>()
        );
        assert!(items.iter().filter(|g| g.char_index != usize::MAX).count() > 0);
        let mut pixmap = tiny_skia::Pixmap::new(600, 80).unwrap();
        let drawn = renderer.draw_text_styled(
            &mut pixmap.as_mut(),
            20.0,
            50.0,
            text,
            white(),
            red(),
            &[],
            max_width,
            TextDirection::Auto,
            TextAlign::Start,
        );
        assert!(drawn > 0.0);
        assert!(drawn <= max_width + 0.001);
        assert!(painted(&pixmap));
        // LTR paragraphs keep the ellipsis at the right edge.
        let ltr_text = "hello world this is a long english sentence";
        let (_, ltr_full) = renderer.layout_rtl(ltr_text, TextDirection::Ltr, f32::INFINITY);
        assert!(ltr_full > 0.0);
        let (ltr_items, ltr_used) =
            renderer.layout_rtl(ltr_text, TextDirection::Ltr, ltr_full * 0.6);
        assert!(ltr_used <= ltr_full * 0.6 + 0.001);
        assert_eq!(ltr_items.last().map(|g| g.char_index), Some(usize::MAX));
    }

    #[cfg(feature = "rtl")]
    #[test]
    fn rtl_missing_glyph_in_shaped_text_draws_tofu() {
        if !fixture_available() {
            return;
        }
        let fonts = FontSet::load("JetBrainsMono Nerd Font", &[fixture_font_path()]).expect("load");
        let mut renderer = TextRenderer::new_with_fonts(fonts, 32.0);
        let text = "مرحبا \u{10FFFD}";
        let layout = renderer.layout_shaped(text, TextDirection::Auto);
        assert!(
            layout.glyphs.iter().any(|g| g.gid == 0),
            "uncovered codepoint should shape to glyph 0 (tofu): {:?}",
            layout.glyphs.iter().map(|g| g.gid).collect::<Vec<_>>()
        );
        let mut pixmap = tiny_skia::Pixmap::new(360, 80).unwrap();
        let used = renderer.draw_text_styled(
            &mut pixmap.as_mut(),
            10.0,
            50.0,
            text,
            white(),
            red(),
            &[],
            340.0,
            TextDirection::Auto,
            TextAlign::Start,
        );
        assert!(used > 0.0);
        assert!(painted(&pixmap));
    }

    #[test]
    fn caret_x_follows_alignment_box_and_paragraph_direction() {
        let font = load_font("JetBrainsMono Nerd Font").expect("embedded");
        let renderer = TextRenderer::new(font, 20.0);
        let width = renderer.text_width_directional("Hi", TextDirection::Auto);
        assert!(width > 0.0);
        let (box_x, box_right) = (10.0, 210.0);
        // ASCII paragraph: logical end is the right edge of the run in Start.
        assert_eq!(
            renderer.caret_x(
                "Hi",
                TextDirection::Auto,
                TextAlign::Start,
                box_x,
                box_right
            ),
            box_x + width
        );
        assert_eq!(
            renderer.caret_x("Hi", TextDirection::Auto, TextAlign::End, box_x, box_right),
            box_right
        );
        assert!(
            (renderer.caret_x(
                "Hi",
                TextDirection::Auto,
                TextAlign::Center,
                box_x,
                box_right
            ) - (box_x + ((box_right - box_x) - width) / 2.0 + width))
                .abs()
                < 0.01
        );
        // Empty text aligns at the box edge chosen by alignment.
        assert_eq!(
            renderer.caret_x("", TextDirection::Auto, TextAlign::Start, box_x, box_right),
            box_x
        );
        assert_eq!(
            renderer.caret_x("", TextDirection::Auto, TextAlign::End, box_x, box_right),
            box_right
        );
        assert_eq!(
            renderer.caret_x("", TextDirection::Auto, TextAlign::Center, box_x, box_right),
            110.0
        );
    }

    #[cfg(feature = "rtl")]
    #[test]
    fn caret_x_uses_paragraph_base_direction_for_rtl_text() {
        if !fixture_available() {
            return;
        }
        let fonts = FontSet::load("JetBrainsMono Nerd Font", &[fixture_font_path()]).expect("load");
        let renderer = TextRenderer::new_with_fonts(fonts, 20.0);
        let text = "مرحبا";
        assert!(renderer.paragraph_is_rtl(text, TextDirection::Auto));
        assert!(!renderer.paragraph_is_rtl("ascii only", TextDirection::Auto));
        let width = renderer.text_width_directional(text, TextDirection::Auto);
        let (box_x, box_right) = (10.0, 210.0);
        // RTL paragraph in an RTL-aligned (End) box: logical end is the
        // left edge of the run, which End puts at box_right - width.
        let end = renderer.caret_x(text, TextDirection::Auto, TextAlign::End, box_x, box_right);
        assert!((end - (box_right - width)).abs() < 0.01, "end {end}");
        // Start alignment: run begins at box_x, logical end stays box_x.
        let start = renderer.caret_x(
            text,
            TextDirection::Auto,
            TextAlign::Start,
            box_x,
            box_right,
        );
        assert!((start - box_x).abs() < 0.01, "start {start}");
    }
}
