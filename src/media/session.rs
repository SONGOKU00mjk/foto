//! Runtime media session: coordinates thumbnail requests for the visible
//! viewport and keeps decoded pixmaps for rendering.

use crate::app::App;
use crate::config::{ImagesConfig, Preset};
use crate::media::cache::{ThumbCache, ThumbKey};
use crate::media::decode::{decode_animation_cancellable, decode_file_fit, DecodedImage};
use crate::media::icons::IconLoader;
use crate::media::scheduler::{Priority, ThumbId, ThumbResult, ThumbScheduler};
use crate::ui::MediaView;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tiny_skia::{IntSize, Pixmap};

fn scaled_bucket(base: u32, scale: f32, max: u32) -> u32 {
    let target = (base as f32 * scale.max(0.5)).ceil() as u32;
    let mut bucket = 64u32;
    while bucket < target && bucket < max {
        bucket = bucket.saturating_mul(2);
    }
    bucket.clamp(64, max)
}

fn image_to_pixmap(image: DecodedImage) -> Option<Arc<Pixmap>> {
    let size = IntSize::from_wh(image.width, image.height)?;
    let pixmap = Pixmap::from_vec(image.rgba, size)?;
    Some(Arc::new(pixmap))
}

fn icon_pixmap(cache: &ThumbCache, path: &Path, bucket: u32) -> Option<Arc<Pixmap>> {
    let key = ThumbKey::for_path(path, bucket).ok()?;
    if let Some(image) = cache.load(&key) {
        return image_to_pixmap(image);
    }
    let image = decode_file_fit(path, bucket, bucket).ok()?;
    let _ = cache.store(&key, &image);
    image_to_pixmap(image)
}

struct AnimationFrame {
    pixmap: Arc<Pixmap>,
    delay: Duration,
}

type AnimationResult = (PathBuf, Result<Vec<AnimationFrame>, String>);

struct AnimationJob {
    path: PathBuf,
    bucket: u32,
    cancel: Arc<AtomicBool>,
    result_tx: mpsc::Sender<AnimationResult>,
}

struct AnimationState {
    path: PathBuf,
    frames: Vec<AnimationFrame>,
    index: usize,
    next_due: Instant,
}

impl AnimationState {
    fn new(path: PathBuf, frames: Vec<AnimationFrame>, now: Instant) -> Self {
        let delay = frames[0].delay;
        AnimationState {
            path,
            frames,
            index: 0,
            next_due: now + delay,
        }
    }

    fn current(&self) -> &Arc<Pixmap> {
        &self.frames[self.index].pixmap
    }

    fn advance_if_due(&mut self, now: Instant) -> bool {
        if now < self.next_due {
            return false;
        }
        self.index = (self.index + 1) % self.frames.len();
        self.next_due = now + self.frames[self.index].delay;
        true
    }
}

fn is_animated_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("gif") || ext.eq_ignore_ascii_case("webp"))
}

/// Single persistent animation worker. Jobs are decoded one at a time and a
/// job whose cancel flag is set is skipped or stopped between frames, so a
/// stale selection never keeps decoding (or leaks a thread per preview).
fn animation_worker_loop(jobs: mpsc::Receiver<AnimationJob>) {
    while let Ok(job) = jobs.recv() {
        if job.cancel.load(Ordering::SeqCst) {
            continue;
        }
        let decoded = decode_animation_cancellable(&job.path, job.bucket, job.bucket, || {
            job.cancel.load(Ordering::SeqCst)
        });
        let result = decoded.and_then(|frames| {
            let mut out = Vec::with_capacity(frames.len());
            for (image, delay_ms) in frames {
                if job.cancel.load(Ordering::SeqCst) {
                    return Err("animation decode cancelled".to_string());
                }
                if let Some(pixmap) = image_to_pixmap(image) {
                    out.push(AnimationFrame {
                        pixmap,
                        delay: Duration::from_millis(u64::from(delay_ms.max(10))),
                    });
                }
            }
            if out.is_empty() {
                return Err("animation produced no displayable frames".to_string());
            }
            Ok(out)
        });
        if job.cancel.load(Ordering::SeqCst) {
            continue;
        }
        let _ = job.result_tx.send((job.path, result));
    }
}

/// Debounce before a zoom-triggered higher-resolution decode is requested.
pub const LOD_DEBOUNCE: Duration = Duration::from_millis(200);
/// Highest bucket a LOD decode may request (matches the preview_bucket cap).
pub const LOD_MAX_BUCKET: u32 = 8192;

/// Smallest power-of-two bucket in 64..=8192 that can supply needed_px pixels
/// on the image's longest side.
pub(crate) fn lod_bucket_for(needed_px: u32) -> u32 {
    let mut bucket = 64u32;
    while bucket < needed_px && bucket < LOD_MAX_BUCKET {
        bucket = bucket.saturating_mul(2);
    }
    bucket.clamp(64, LOD_MAX_BUCKET)
}

/// Pure LOD decision: returns the bucket this zoom needs, or None when no
/// re-decode is required (zoom <= 1, already loaded, or capped).
///
/// fit is the fitted display size of the image on the inspect canvas;
/// img_dims is the source image size (longest side bounds the needed
/// pixels); loaded_bucket is the bucket currently supplying the preview;
/// max_bucket is the session preview bucket (config-scaled, <= 8192).
pub(crate) fn lod_target_bucket(
    zoom: f32,
    fit: (f32, f32),
    img_dims: (u32, u32),
    loaded_bucket: u32,
    max_bucket: u32,
) -> Option<u32> {
    if !zoom.is_finite() || zoom <= 1.0 {
        return None;
    }
    let max_bucket = max_bucket.clamp(64, LOD_MAX_BUCKET);
    let source_max = img_dims.0.max(img_dims.1).max(1);
    let displayed = fit.0.max(fit.1) * zoom;
    if !displayed.is_finite() || displayed <= 0.0 {
        return None;
    }
    let needed = (displayed.ceil() as u32).min(source_max).max(1);
    let target = lod_bucket_for(needed).min(max_bucket);
    (target > loaded_bucket).then_some(target)
}

/// Zoom/pan LOD state machine (max one outstanding decode).
#[derive(Debug, Clone, PartialEq, Eq)]
enum LodState {
    Idle,
    Debouncing {
        path: PathBuf,
        bucket: u32,
        due: Instant,
    },
    InFlight {
        path: PathBuf,
        bucket: u32,
    },
}

fn hash_bytes(hash: &mut u64, bytes: &[u8]) {
    for byte in bytes {
        *hash ^= *byte as u64;
        *hash = hash.wrapping_mul(0x100000001b3);
    }
}

pub struct MediaSession {
    pub scheduler: ThumbScheduler,
    pub config: ImagesConfig,
    cache: Arc<ThumbCache>,
    grid_thumbs: HashMap<PathBuf, Arc<Pixmap>>,
    preview_thumb: Option<Arc<Pixmap>>,
    preview_path: Option<PathBuf>,
    icons: HashMap<String, Arc<Pixmap>>,
    icon_tx: Option<mpsc::Sender<String>>,
    icon_rx: Option<mpsc::Receiver<(String, Option<Arc<Pixmap>>)>>,
    icon_requested: HashSet<String>,
    icon_pending: HashSet<String>,
    icon_missing: HashSet<String>,
    animation: Option<AnimationState>,
    animation_loading: Option<PathBuf>,
    animation_rx: Option<mpsc::Receiver<AnimationResult>>,
    animation_tx: Option<mpsc::Sender<AnimationJob>>,
    animation_thread: Option<JoinHandle<()>>,
    animation_cancel: Option<Arc<AtomicBool>>,
    animation_static: HashSet<PathBuf>,
    dimensions: HashMap<PathBuf, (u32, u32)>,
    in_flight: HashSet<ThumbId>,
    failed: HashSet<ThumbId>,
    grid_bucket: u32,
    preview_bucket: u32,
    icon_bucket: u32,
    generation: u64,
    signature: u64,
    lod_state: LodState,
    preview_loaded_bucket: u32,
}

impl MediaSession {
    pub fn new(config: ImagesConfig, scheduler: ThumbScheduler) -> Self {
        let cache = scheduler.cache();
        MediaSession {
            scheduler,
            config,
            cache,
            grid_thumbs: HashMap::new(),
            preview_thumb: None,
            preview_path: None,
            icons: HashMap::new(),
            icon_tx: None,
            icon_rx: None,
            icon_requested: HashSet::new(),
            icon_pending: HashSet::new(),
            icon_missing: HashSet::new(),
            animation: None,
            animation_loading: None,
            animation_rx: None,
            animation_tx: None,
            animation_thread: None,
            animation_cancel: None,
            animation_static: HashSet::new(),
            dimensions: HashMap::new(),
            in_flight: HashSet::new(),
            failed: HashSet::new(),
            grid_bucket: 0,
            preview_bucket: 0,
            icon_bucket: 0,
            generation: 0,
            signature: 0,
            lod_state: LodState::Idle,
            preview_loaded_bucket: 0,
        }
    }

    pub fn view(&self) -> MediaView<'_> {
        MediaView {
            grid: &self.grid_thumbs,
            preview: self
                .animation
                .as_ref()
                .map(|animation| animation.current())
                .or(self.preview_thumb.as_ref()),
            dimensions: &self.dimensions,
            icons: &self.icons,
        }
    }

    fn selected_image_path(app: &App) -> Option<PathBuf> {
        app.selected_entry().and_then(|entry| {
            entry.media.as_ref().and_then(|media| {
                if media.is_dir || media.format.is_none() {
                    None
                } else {
                    Some(media.path.clone())
                }
            })
        })
    }

    /// Prepare thumbnails for the current viewport. Called before each render;
    /// only queues work for entries that are not already available/queued.
    pub fn prepare(&mut self, app: &App, scale: f32, preset: Preset) {
        let grid_bucket = scaled_bucket(self.config.bucket, scale, 4096);
        let preview_bucket = scaled_bucket(self.config.preview_bucket, scale, 8192);
        let icon_bucket = scaled_bucket(48, scale, 512);
        if grid_bucket != self.grid_bucket
            || preview_bucket != self.preview_bucket
            || icon_bucket != self.icon_bucket
        {
            self.grid_bucket = grid_bucket;
            self.preview_bucket = preview_bucket;
            self.icon_bucket = icon_bucket;
            self.grid_thumbs.clear();
            self.preview_thumb = None;
            self.preview_path = None;
            self.preview_loaded_bucket = 0;
            self.reset_lod();
            self.icons.clear();
            self.icon_tx = None;
            self.icon_rx = None;
            self.icon_requested.clear();
            self.icon_pending.clear();
            self.icon_missing.clear();
            self.stop_animation();
            self.dimensions.clear();
            self.in_flight.clear();
            self.failed.clear();
        }
        let inspect = app.inspect_active();
        let selected_path = Self::selected_image_path(app);
        if std::env::var_os("FOTO_DEBUG_MEDIA").is_some() {
            eprintln!(
                "prepare: selected={:?} preview_path={:?} has_preview={} buckets={}/{} inspect={}",
                selected_path,
                self.preview_path,
                self.preview_thumb.is_some(),
                self.grid_bucket,
                self.preview_bucket,
                inspect,
            );
        }
        let selected_media_path = app
            .selected_entry()
            .and_then(|entry| entry.media.as_ref())
            .map(|media| media.path.clone());
        if self.preview_path != selected_path {
            self.preview_thumb = None;
            self.preview_path = None;
            self.preview_loaded_bucket = 0;
            self.reset_lod();
        }

        // Identify the current visible window (plus a small lookahead).
        let (start, end) = app.window();
        let wants_grid = !inspect && matches!(preset, Preset::Grid | Preset::GridSplit);
        let capacity = app.viewport_rows.max(1);
        let lookahead_end = if wants_grid {
            (end + capacity).min(app.rows.len())
        } else {
            end
        };
        let mut signature: u64 = 0xcbf29ce484222325;
        hash_bytes(&mut signature, app.mode.as_str().as_bytes());
        hash_bytes(
            &mut signature,
            &[match preset {
                Preset::List => 0,
                Preset::Grid => 1,
                Preset::ListSplit => 2,
                Preset::GridSplit => 3,
            }],
        );
        hash_bytes(&mut signature, &[inspect as u8]);
        hash_bytes(&mut signature, &grid_bucket.to_le_bytes());
        hash_bytes(&mut signature, &preview_bucket.to_le_bytes());
        if let Some(path) = &selected_media_path {
            hash_bytes(&mut signature, path.to_string_lossy().as_bytes());
        }
        let mut keep: HashSet<PathBuf> = HashSet::new();
        for row_index in start..end {
            if let Some(row) = app.rows.get(row_index) {
                if let Some(entry) = app.entries.get(row.entry) {
                    if let Some(media) = &entry.media {
                        hash_bytes(&mut signature, media.path.to_string_lossy().as_bytes());
                        keep.insert(media.path.clone());
                    }
                }
            }
        }
        if let Some(path) = &selected_media_path {
            keep.insert(path.clone());
        }
        if wants_grid {
            // Keep the lookahead thumbnails in memory. Otherwise pruning would
            // forget them and the next prepare would re-request them forever.
            for row_index in end..lookahead_end {
                if let Some(row) = app.rows.get(row_index) {
                    if let Some(entry) = app.entries.get(row.entry) {
                        if let Some(media) = &entry.media {
                            keep.insert(media.path.clone());
                        }
                    }
                }
            }
        }
        if signature != self.signature {
            self.signature = signature;
            self.generation = self.scheduler.advance_generation();
            // Queued jobs from the previous generation are dropped by workers,
            // so allow those ids to be requested again.
            self.in_flight.clear();
        }
        self.grid_thumbs.retain(|path, _| keep.contains(path));
        self.dimensions.retain(|path, _| keep.contains(path));
        self.failed.retain(|id| keep.contains(&id.path));

        if wants_grid {
            for (row_index, priority) in (start..end)
                .map(|row| (row, Priority::Visible))
                .chain((end..lookahead_end).map(|row| (row, Priority::Lookahead)))
            {
                if let Some(row) = app.rows.get(row_index) {
                    if let Some(entry) = app.entries.get(row.entry) {
                        if let Some(media) = &entry.media {
                            if !media.is_dir && media.format.is_some() {
                                // Lookahead thumbnails are not visible yet; let the
                                // scheduler load them off the main thread so they
                                // never delay the first frame.
                                let sync_cache = matches!(priority, Priority::Visible);
                                self.request(&media.path, grid_bucket, false, priority, sync_cache);
                            }
                        }
                    }
                }
            }
        }

        let wants_preview = inspect || matches!(preset, Preset::GridSplit | Preset::ListSplit);
        if wants_preview {
            if let Some(path) = selected_path.as_ref() {
                // Animated GIF/WebP are decoded by the animation worker, which
                // also supplies their first frame as the preview thumbnail.
                // Files already known to be static (single-frame or failed)
                // keep using the regular preview/thumbnail path.
                if !is_animated_extension(path) || self.animation_static.contains(path) {
                    self.request(path, preview_bucket, true, Priority::Preview, true);
                }
            }
        } else {
            self.preview_thumb = None;
            self.preview_path = None;
            self.preview_loaded_bucket = 0;
            self.reset_lod();
        }
        self.prepare_animation(if wants_preview {
            selected_path.as_deref()
        } else {
            None
        });

        // Icons for visible rows: app icons in drun/dmenu and folder/file icons
        // in the filebrowser. Image entries use thumbnails instead.
        for row_index in start..end {
            if let Some(row) = app.rows.get(row_index) {
                if let Some(entry) = app.entries.get(row.entry) {
                    if let Some(icon) = &entry.icon {
                        self.request_icon(icon);
                    }
                }
            }
        }
    }

    fn request_icon(&mut self, name: &str) {
        if self.icons.contains_key(name)
            || self.icon_requested.contains(name)
            || self.icon_missing.contains(name)
        {
            return;
        }
        self.ensure_icon_worker();
        let Some(tx) = &self.icon_tx else {
            return;
        };
        if tx.send(name.to_string()).is_ok() {
            self.icon_requested.insert(name.to_string());
            self.icon_pending.insert(name.to_string());
        }
    }

    fn ensure_icon_worker(&mut self) {
        if self.icon_tx.is_some() {
            return;
        }
        let (name_tx, name_rx) = mpsc::channel::<String>();
        let (result_tx, result_rx) = mpsc::channel::<(String, Option<Arc<Pixmap>>)>();
        let cache = self.cache.clone();
        let bucket = self.icon_bucket;
        let spawned = std::thread::Builder::new()
            .name("foto-icons".to_string())
            .spawn(move || {
                let mut loader = IconLoader::new();
                while let Ok(name) = name_rx.recv() {
                    let fallback: &[&str] =
                        if name.contains("x-") || name == "folder" || name == "inode-directory" {
                            &["text-x-generic", "application-x-generic", "folder"]
                        } else {
                            &[
                                "application-x-executable",
                                "application-x-generic",
                                "text-x-generic",
                            ]
                        };
                    let path = loader
                        .resolve(&name)
                        .or_else(|| loader.resolve_any(fallback));
                    let result = path.and_then(|path| icon_pixmap(&cache, &path, bucket));
                    if result_tx.send((name, result)).is_err() {
                        break;
                    }
                }
            });
        if spawned.is_ok() {
            self.icon_tx = Some(name_tx);
            self.icon_rx = Some(result_rx);
        }
    }

    /// Pick up icon lookups completed by the background icon worker. Returns
    /// true when at least one new icon became available.
    pub fn poll_icons(&mut self) -> bool {
        let mut results = Vec::new();
        if let Some(rx) = self.icon_rx.as_ref() {
            while let Ok(item) = rx.try_recv() {
                results.push(item);
            }
        }
        let mut changed = false;
        for (name, result) in results {
            self.icon_pending.remove(&name);
            match result {
                Some(pixmap) => {
                    self.icons.insert(name, pixmap);
                    changed = true;
                }
                None => {
                    self.icon_missing.insert(name);
                }
            }
        }
        changed
    }

    /// True while background icon lookups are outstanding; the event loop
    /// uses this to wake up and poll results.
    pub fn has_pending_icons(&self) -> bool {
        !self.icon_pending.is_empty()
    }

    /// True while an animation decode is outstanding; the event loop uses
    /// this to wake up and poll the result.
    pub fn has_pending_animation(&self) -> bool {
        self.animation_loading.is_some()
    }

    /// Start or stop animated playback for the active preview item.
    fn prepare_animation(&mut self, path: Option<&Path>) {
        let Some(path) = path else {
            self.stop_animation();
            return;
        };
        if self.animation.as_ref().is_some_and(|a| a.path == path)
            || self.animation_loading.as_deref() == Some(path)
        {
            return;
        }
        // Stop the previous animation before the static/extension early
        // returns so switching to a still image or a known-static animation
        // never leaves the old animation playing.
        self.stop_animation();
        if self.animation_static.contains(path) || !is_animated_extension(path) {
            return;
        }
        if !self.ensure_animation_worker() {
            self.animation_static.insert(path.to_path_buf());
            return;
        }
        let (result_tx, result_rx) = mpsc::channel::<AnimationResult>();
        let cancel = Arc::new(AtomicBool::new(false));
        let job = AnimationJob {
            path: path.to_path_buf(),
            bucket: self.preview_bucket,
            cancel: cancel.clone(),
            result_tx,
        };
        let Some(tx) = self.animation_tx.as_ref() else {
            return;
        };
        if tx.send(job).is_ok() {
            self.animation_loading = Some(path.to_path_buf());
            self.animation_rx = Some(result_rx);
            self.animation_cancel = Some(cancel);
        } else {
            // The worker is gone; fall back to a static preview.
            self.animation_tx = None;
            self.animation_thread = None;
            self.animation_static.insert(path.to_path_buf());
        }
    }

    fn ensure_animation_worker(&mut self) -> bool {
        if self.animation_tx.is_some() {
            return true;
        }
        let (job_tx, job_rx) = mpsc::channel::<AnimationJob>();
        match std::thread::Builder::new()
            .name("foto-animation".to_string())
            .spawn(move || animation_worker_loop(job_rx))
        {
            Ok(handle) => {
                self.animation_tx = Some(job_tx);
                self.animation_thread = Some(handle);
                true
            }
            Err(_) => false,
        }
    }

    fn stop_animation(&mut self) {
        if let Some(cancel) = self.animation_cancel.take() {
            cancel.store(true, Ordering::SeqCst);
        }
        self.animation = None;
        self.animation_loading = None;
        self.animation_rx = None;
    }

    /// Called from the event loop (and frame callbacks) to pick up decoded
    /// animation frames and advance playback when the next frame is due.
    pub fn poll_animation(&mut self, now: Instant) -> bool {
        let mut results = Vec::new();
        if let Some(rx) = self.animation_rx.as_ref() {
            while let Ok(item) = rx.try_recv() {
                results.push(item);
            }
        }
        let mut changed = false;
        for (path, result) in results {
            if self.animation_loading.as_deref() != Some(path.as_path()) {
                continue;
            }
            self.animation_loading = None;
            self.animation_rx = None;
            self.animation_cancel = None;
            match result {
                Ok(frames) if frames.len() > 1 => {
                    // Keep the first frame as the static preview fallback.
                    let first = frames[0].pixmap.clone();
                    self.preview_thumb = Some(first);
                    self.preview_path = Some(path.clone());
                    self.animation = Some(AnimationState::new(path, frames, now));
                    changed = true;
                }
                Ok(frames) => {
                    // Single-frame GIF/WebP: use that frame as the preview
                    // thumbnail and never retry animation decoding.
                    if let Some(frame) = frames.into_iter().next() {
                        self.preview_thumb = Some(frame.pixmap);
                        self.preview_path = Some(path.clone());
                        changed = true;
                    }
                    self.animation_static.insert(path);
                }
                Err(_) => {
                    // Animation decoding failed: fall back to the regular
                    // preview thumbnail path, lazily because animated
                    // extensions skip it while the animation is fetched.
                    self.animation_static.insert(path.clone());
                    self.request(&path, self.preview_bucket, true, Priority::Preview, true);
                }
            }
        }
        if let Some(animation) = self.animation.as_mut() {
            if animation.advance_if_due(now) {
                changed = true;
            }
        }
        changed
    }

    /// Next instant at which the active animation needs to advance.
    pub fn animation_deadline(&self) -> Option<Instant> {
        self.animation.as_ref().map(|animation| animation.next_due)
    }

    fn load_from_cache(&mut self, id: &ThumbId, preview: bool) -> bool {
        let Ok(key) = ThumbKey::for_path(&id.path, id.bucket) else {
            return false;
        };
        let Some(image) = self.cache.load(&key) else {
            return false;
        };
        self.dimensions
            .insert(id.path.clone(), (image.source_width, image.source_height));
        let Some(pixmap) = image_to_pixmap(image) else {
            return false;
        };
        if preview {
            if id.bucket >= self.preview_bucket && id.bucket >= self.preview_loaded_bucket {
                self.preview_thumb = Some(pixmap);
                self.preview_path = Some(id.path.clone());
                self.preview_loaded_bucket = id.bucket;
            }
        } else if id.bucket == self.grid_bucket {
            self.grid_thumbs.insert(id.path.clone(), pixmap);
        }
        true
    }

    /// Drop any debounce/in-flight LOD tracking. Called when inspect closes,
    /// the selection changes, or the preview is cleared.
    pub fn reset_lod(&mut self) {
        self.lod_state = LodState::Idle;
    }

    /// Next instant at which a debounced LOD request fires, if any.
    pub fn lod_deadline(&self) -> Option<Instant> {
        match &self.lod_state {
            LodState::Debouncing { due, .. } => Some(*due),
            _ => None,
        }
    }

    /// Called once per tick while inspect is active. Computes the bucket the
    /// current zoom needs and drives Idle -> Debouncing -> InFlight. Returns
    /// true when a higher-bucket decode was requested or a cached bucket was
    /// promoted.
    pub fn service_lod(&mut self, app: &App, canvas: (f32, f32), now: Instant) -> bool {
        if !app.inspect_active() {
            self.reset_lod();
            return false;
        }
        let Some(path) = Self::selected_image_path(app) else {
            self.reset_lod();
            return false;
        };
        // Animated previews come from the animation worker; never LOD-decode a
        // GIF/WebP static frame over an active animation.
        if self
            .animation
            .as_ref()
            .is_some_and(|animation| animation.path == path)
            || self.animation_loading.as_deref() == Some(path.as_path())
        {
            self.reset_lod();
            return false;
        }
        let Some(preview) = self.preview_thumb.as_ref() else {
            self.reset_lod();
            return false;
        };
        if self.preview_path.as_deref() != Some(path.as_path()) {
            self.reset_lod();
            return false;
        }
        let dims = self
            .dimensions
            .get(&path)
            .copied()
            .unwrap_or_else(|| (preview.width().max(1), preview.height().max(1)));
        let img_dims = (dims.0.max(1), dims.1.max(1));
        let fit = crate::hit::fit_size((img_dims.0 as f32, img_dims.1 as f32), canvas);
        // LOD may go above the preview bucket: the higher-resolution
        // decode is the whole point of zooming past the base preview. Capped at
        // the same 8192 ceiling as preview_bucket (frozen decision).
        let target = lod_target_bucket(
            app.inspect_zoom(),
            fit,
            img_dims,
            self.preview_loaded_bucket,
            LOD_MAX_BUCKET,
        )
        .filter(|&bucket| {
            // A bucket that already failed is never retried, so stop debouncing
            // instead of waking up every LOD_DEBOUNCE forever.
            !self.failed.contains(&ThumbId {
                path: path.clone(),
                bucket,
            })
        });
        match self.lod_state.clone() {
            LodState::InFlight { .. } => false,
            LodState::Debouncing {
                path: p,
                bucket,
                due,
            } => match target {
                None => {
                    self.lod_state = LodState::Idle;
                    false
                }
                Some(t) if p == path && t == bucket => {
                    if now < due {
                        return false;
                    }
                    self.lod_state = LodState::Idle;
                    self.start_lod_request(&path, t)
                }
                Some(t) => {
                    // Desired bucket changed (or selection changed): restart
                    // the debounce window for the latest target.
                    self.lod_state = LodState::Debouncing {
                        path,
                        bucket: t,
                        due: now + LOD_DEBOUNCE,
                    };
                    false
                }
            },
            LodState::Idle => match target {
                None => false,
                Some(t) => {
                    self.lod_state = LodState::Debouncing {
                        path,
                        bucket: t,
                        due: now + LOD_DEBOUNCE,
                    };
                    false
                }
            },
        }
    }

    fn start_lod_request(&mut self, path: &Path, bucket: u32) -> bool {
        let requested = self.request(path, bucket, true, Priority::Preview, true);
        if !requested {
            return false;
        }
        if self.preview_loaded_bucket >= bucket {
            // The sync cache load promoted the bucket immediately.
            self.lod_state = LodState::Idle;
        } else {
            self.lod_state = LodState::InFlight {
                path: path.to_path_buf(),
                bucket,
            };
        }
        true
    }

    fn request(
        &mut self,
        path: &Path,
        bucket: u32,
        preview: bool,
        priority: Priority,
        sync_cache: bool,
    ) -> bool {
        let id = ThumbId {
            path: path.to_path_buf(),
            bucket,
        };
        if preview {
            if self.preview_path.as_deref() == Some(path)
                && self.preview_thumb.is_some()
                && bucket <= self.preview_loaded_bucket
            {
                return false;
            }
        } else if self.grid_thumbs.contains_key(path) {
            return false;
        }
        if self.failed.contains(&id) || self.in_flight.contains(&id) {
            return false;
        }
        if sync_cache && self.load_from_cache(&id, preview) {
            return true;
        }
        self.in_flight.insert(id.clone());
        self.scheduler.request(
            id,
            if preview { u64::MAX } else { self.generation },
            priority,
        );
        true
    }

    /// Receive a decoded thumbnail. Results for old selections are kept only
    /// for grid thumbnails; the preview is updated only for the selected item.
    pub fn on_result(&mut self, result: ThumbResult, selected_path: Option<&Path>) {
        self.in_flight.remove(&result.id);
        if std::env::var_os("FOTO_DEBUG_MEDIA").is_some() {
            eprintln!(
                "result: {} bucket={} ok={} selected={:?}",
                result.id.path.display(),
                result.id.bucket,
                result.result.is_ok(),
                selected_path.map(|p| p.display().to_string()),
            );
        }
        match result.result {
            Ok(image) => {
                self.dimensions.insert(
                    result.id.path.clone(),
                    (image.source_width, image.source_height),
                );
                if let Some(pixmap) = image_to_pixmap(image) {
                    if result.id.bucket == self.grid_bucket {
                        self.grid_thumbs
                            .insert(result.id.path.clone(), pixmap.clone());
                    }
                    if result.id.bucket >= self.preview_bucket
                        && selected_path == Some(result.id.path.as_path())
                        && result.id.bucket >= self.preview_loaded_bucket
                    {
                        self.preview_thumb = Some(pixmap);
                        self.preview_path = Some(result.id.path.clone());
                        self.preview_loaded_bucket = result.id.bucket;
                    }
                }
                if matches!(
                    &self.lod_state,
                    LodState::InFlight { path, .. } if path == &result.id.path
                ) {
                    self.lod_state = LodState::Idle;
                }
            }
            Err(_) => {
                // Failed decodes show a placeholder and are not retried every
                // frame. The entry is dropped from the set on viewport change.
                if matches!(
                    &self.lod_state,
                    LodState::InFlight { path, .. } if path == &result.id.path
                ) {
                    self.lod_state = LodState::Idle;
                }
                self.failed.insert(result.id);
            }
        }
    }
}

impl Drop for MediaSession {
    fn drop(&mut self) {
        // Cancel any in-flight decode and disconnect the single worker before
        // waiting for it, so no stale thread outlives the session.
        self.stop_animation();
        self.animation_tx = None;
        if let Some(handle) = self.animation_thread.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ImagesConfig;
    use crate::entry::{Action, Entry, MediaInfo, ModeId};
    use crate::media::cache::ThumbCache;
    use std::time::Duration;

    #[test]
    fn scaled_bucket_rounds_up_to_power_of_two() {
        assert_eq!(scaled_bucket(256, 1.0, 4096), 256);
        assert_eq!(scaled_bucket(256, 1.5, 4096), 512);
        assert_eq!(scaled_bucket(1024, 2.0, 8192), 2048);
        assert_eq!(scaled_bucket(4096, 10.0, 4096), 4096);
    }

    #[test]
    fn prepare_requests_and_accepts_thumbnails() {
        let dir = crate::test_root().join(format!("foto-session-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cache = Arc::new(ThumbCache::new(
            dir.join("thumbs"),
            1024 * 1024,
            Duration::from_secs(60),
        ));
        let (tx, rx) = std::sync::mpsc::channel();
        let scheduler = ThumbScheduler::new(
            cache,
            Arc::new(move |result| {
                let _ = tx.send(result);
            }),
            1,
        );
        let mut session = MediaSession::new(ImagesConfig::default(), scheduler);
        let entry = Entry {
            text: "a.png".to_string(),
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
                path: PathBuf::from("/tmp/does-not-exist.png"),
                is_dir: false,
                file_size: 1,
                modified_secs: None,
                format: Some("PNG".to_string()),
                width: None,
                height: None,
                random_rank: 0,
            }),
        };
        let mut app = App::new(ModeId::Images, vec![entry], Default::default());
        app.set_sort(Some(crate::entry::SortMode::Name));
        session.prepare(&app, 1.0, Preset::Grid);
        // Missing source file still produces a result (an error) without panicking.
        let result = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("scheduler result");
        assert!(result.result.is_err());
        session.on_result(result, None);
        session.prepare(&app, 1.0, Preset::Grid);
        // The failed item is not retried endlessly.
        assert!(rx.try_recv().is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn animation_frames_advance_with_delays_and_wrap() {
        let frame = |delay_ms: u64| AnimationFrame {
            pixmap: Arc::new(Pixmap::new(2, 2).unwrap()),
            delay: Duration::from_millis(delay_ms),
        };
        let start = Instant::now();
        let mut state = AnimationState::new(
            PathBuf::from("anim.gif"),
            vec![frame(100), frame(200), frame(50)],
            start,
        );
        assert_eq!(state.index, 0);
        // Not due yet: the frame stays put.
        assert!(!state.advance_if_due(start + Duration::from_millis(99)));
        assert_eq!(state.index, 0);
        assert!(state.advance_if_due(start + Duration::from_millis(100)));
        assert_eq!(state.index, 1);
        assert!(state.advance_if_due(start + Duration::from_millis(300)));
        assert_eq!(state.index, 2);
        assert!(state.advance_if_due(start + Duration::from_millis(350)));
        assert_eq!(state.index, 0);
        // Extension detection drives animation requests.
        assert!(is_animated_extension(Path::new("a.GIF")));
        assert!(is_animated_extension(Path::new("a.webp")));
        assert!(!is_animated_extension(Path::new("a.png")));
    }

    #[test]
    fn lookahead_cache_hits_are_loaded_asynchronously() {
        let dir = crate::test_root().join(format!("foto-session-lookahead-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cache = Arc::new(ThumbCache::new(
            dir.join("thumbs"),
            1024 * 1024,
            Duration::from_secs(60),
        ));
        // Visible row 0 is missing (so it goes to the scheduler), row 1 is a
        // lookahead row whose thumbnail is already in the disk cache.
        let look = dir.join("look.png");
        std::fs::write(&look, b"cached").unwrap();
        let key = ThumbKey::for_path(&look, 512).unwrap();
        cache
            .store(
                &key,
                &crate::media::decode::DecodedImage {
                    width: 2,
                    height: 2,
                    rgba: vec![255; 16],
                    source_width: 2,
                    source_height: 2,
                },
            )
            .unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let scheduler = ThumbScheduler::new(
            cache,
            Arc::new(move |result| {
                let _ = tx.send(result);
            }),
            1,
        );
        let mut session = MediaSession::new(ImagesConfig::default(), scheduler);
        let make_entry = |path: PathBuf, index: usize| Entry {
            text: path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            extra: None,
            info: None,
            icon: None,
            selectable: true,
            source_index: index,
            action: Action::None,
            bias: 0,
            frecency_key: None,
            origin: ModeId::Images,
            media: Some(MediaInfo {
                path,
                is_dir: false,
                file_size: 1,
                modified_secs: None,
                format: Some("PNG".to_string()),
                width: None,
                height: None,
                random_rank: 0,
            }),
        };
        let mut app = App::new(
            ModeId::Images,
            vec![
                make_entry(PathBuf::from("/tmp/foto-missing-visible.png"), 0),
                make_entry(look.clone(), 1),
            ],
            Default::default(),
        );
        app.set_sort(Some(crate::entry::SortMode::Name));
        app.set_viewport_rows(1);
        session.prepare(&app, 1.0, Preset::Grid);
        // The lookahead cache entry must not block the first prepare call.
        assert!(!session.grid_thumbs.contains_key(&look));
        let mut saw_look = false;
        for _ in 0..4 {
            let Ok(result) = rx.recv_timeout(Duration::from_secs(5)) else {
                break;
            };
            if result.id.path == look {
                saw_look = true;
            }
            session.on_result(result, None);
            if saw_look {
                break;
            }
        }
        assert!(
            saw_look,
            "lookahead thumbnail should be requested asynchronously"
        );
        assert!(session.grid_thumbs.contains_key(&look));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn session_with_channel(name: &str) -> (MediaSession, mpsc::Receiver<ThumbResult>, PathBuf) {
        let dir = crate::test_root().join(format!("foto-session-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cache = Arc::new(ThumbCache::new(
            dir.join("thumbs"),
            1024 * 1024,
            Duration::from_secs(60),
        ));
        let (tx, rx) = mpsc::channel();
        let scheduler = ThumbScheduler::new(
            cache,
            Arc::new(move |result| {
                let _ = tx.send(result);
            }),
            1,
        );
        let session = MediaSession::new(ImagesConfig::default(), scheduler);
        (session, rx, dir)
    }

    fn image_entry(path: PathBuf, index: usize, format: &str) -> Entry {
        Entry {
            text: path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
            extra: None,
            info: None,
            icon: None,
            selectable: true,
            source_index: index,
            action: Action::None,
            bias: 0,
            frecency_key: None,
            origin: ModeId::Images,
            media: Some(MediaInfo {
                path,
                is_dir: false,
                file_size: 1,
                modified_secs: None,
                format: Some(format.to_string()),
                width: None,
                height: None,
                random_rank: 0,
            }),
        }
    }

    fn write_gif(path: &Path, colors: &[[u8; 4]]) {
        use image::{ImageBuffer, Rgba};
        let mut encoder = image::codecs::gif::GifEncoder::new(std::fs::File::create(path).unwrap());
        for color in colors {
            let frame: ImageBuffer<Rgba<u8>, Vec<u8>> = ImageBuffer::from_pixel(2, 2, Rgba(*color));
            encoder
                .encode_frame(image::Frame::from_parts(
                    frame,
                    0,
                    0,
                    image::Delay::from_numer_denom_ms(100, 1),
                ))
                .unwrap();
        }
        drop(encoder);
    }

    #[test]
    fn prepare_animation_stops_playback_before_static_early_returns() {
        let (mut session, _rx, dir) = session_with_channel("anim-order");
        let frame = || AnimationFrame {
            pixmap: Arc::new(Pixmap::new(2, 2).unwrap()),
            delay: Duration::from_millis(50),
        };
        let playing = PathBuf::from("playing.gif");
        let static_anim = PathBuf::from("still.gif");
        session.animation_static.insert(static_anim.clone());

        // Requesting the active path keeps it playing.
        session.animation = Some(AnimationState::new(
            playing.clone(),
            vec![frame(), frame()],
            Instant::now(),
        ));
        session.prepare_animation(Some(&playing));
        assert!(session.animation.is_some());

        // A path already known static must stop the previous animation; this
        // used to early-return before stop_animation.
        session.prepare_animation(Some(&static_anim));
        assert!(session.animation.is_none());
        assert!(!session.has_pending_animation());
        assert!(session.animation_tx.is_none());

        // A non-animated extension stops playback and starts no worker.
        session.animation = Some(AnimationState::new(
            playing.clone(),
            vec![frame(), frame()],
            Instant::now(),
        ));
        session.prepare_animation(Some(Path::new("still.png")));
        assert!(session.animation.is_none());
        assert!(!session.has_pending_animation());
        assert!(session.animation_tx.is_none());

        // The same path still loading is left alone.
        session.animation_loading = Some(playing.clone());
        session.animation_rx = Some(std::sync::mpsc::channel::<AnimationResult>().1);
        session.prepare_animation(Some(&playing));
        assert_eq!(
            session.animation_loading.as_deref(),
            Some(playing.as_path())
        );
        session.stop_animation();
        drop(session);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn animated_gif_preview_uses_animation_worker_and_static_falls_back() {
        let (mut session, rx, dir) = session_with_channel("anim-flow");
        let anim = dir.join("anim.gif");
        let still = dir.join("still.gif");
        write_gif(&anim, &[[255, 0, 0, 255], [0, 0, 255, 255]]);
        write_gif(&still, &[[0, 255, 0, 255]]);
        let mut app = App::new(
            ModeId::Images,
            vec![
                image_entry(anim.clone(), 0, "GIF"),
                image_entry(still.clone(), 1, "GIF"),
            ],
            Default::default(),
        );
        app.set_sort(Some(crate::entry::SortMode::Name));
        app.set_viewport_rows(1);
        app.toggle_inspect();
        assert!(app.inspect_active());

        session.prepare(&app, 1.0, Preset::Grid);
        assert!(session.has_pending_animation());
        // Animated previews are not also sent through the thumbnail
        // scheduler, so the file is decoded only once.
        assert!(rx.try_recv().is_err());
        let deadline = Instant::now() + Duration::from_secs(5);
        while session.animation.is_none() && Instant::now() < deadline {
            session.poll_animation(Instant::now());
            std::thread::sleep(Duration::from_millis(5));
        }
        let animation = session.animation.as_ref().expect("animation frames");
        assert_eq!(animation.path, anim);
        assert_eq!(animation.frames.len(), 2);
        assert!(session.preview_thumb.is_some());
        assert!(!session.has_pending_animation());
        assert!(!session.animation_static.contains(&anim));
        assert!(rx.try_recv().is_err());

        // Selecting the single-frame GIF stops the old animation; the
        // animation worker supplies its preview thumbnail.
        assert!(app.select_matching("still.gif", None));
        session.prepare(&app, 1.0, Preset::Grid);
        assert!(session.animation.is_none());
        assert!(session.has_pending_animation());
        let deadline = Instant::now() + Duration::from_secs(5);
        while session.preview_thumb.is_none() && Instant::now() < deadline {
            session.poll_animation(Instant::now());
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(session.animation_static.contains(&still));
        assert!(session.preview_thumb.is_some());
        assert_eq!(session.preview_path.as_deref(), Some(still.as_path()));
        assert!(!session.has_pending_animation());
        assert!(rx.try_recv().is_err());

        // Revisiting a path already known static uses the regular preview path.
        assert!(app.select_matching("anim.gif", None));
        session.prepare(&app, 1.0, Preset::Grid);
        let deadline = Instant::now() + Duration::from_secs(5);
        while session.animation.is_none() && Instant::now() < deadline {
            session.poll_animation(Instant::now());
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(session.animation.is_some());
        assert!(app.select_matching("still.gif", None));
        session.prepare(&app, 1.0, Preset::Grid);
        let result = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("static preview thumbnail");
        assert_eq!(result.id.path, still);
        session.on_result(result, Some(&still));
        assert!(session.preview_thumb.is_some());
        assert!(session.animation.is_none());
        drop(session);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // --- Zoom/pan LOD -----------------------------------------------------

    fn decoded(width: u32, height: u32, source: (u32, u32)) -> DecodedImage {
        DecodedImage {
            width,
            height,
            rgba: vec![255; (width * height * 4) as usize],
            source_width: source.0,
            source_height: source.1,
        }
    }

    fn thumb_result(path: &Path, bucket: u32, result: Result<DecodedImage, String>) -> ThumbResult {
        ThumbResult {
            id: ThumbId {
                path: path.to_path_buf(),
                bucket,
            },
            generation: u64::MAX,
            result,
            from_cache: false,
        }
    }

    /// App in images inspect with the given entries selected on the first row.
    fn lod_app(paths: &[&Path]) -> App {
        let entries = paths
            .iter()
            .enumerate()
            .map(|(index, path)| image_entry(path.to_path_buf(), index, "PNG"))
            .collect();
        let mut app = App::new(ModeId::Images, entries, Default::default());
        app.set_sort(Some(crate::entry::SortMode::Name));
        app.toggle_inspect();
        assert!(app.inspect_active());
        app
    }

    const LOD_CANVAS: (f32, f32) = (400.0, 300.0);

    /// Zoom the inspect view around the canvas centre with notches of 1.25x.
    fn zoom_inspect(app: &mut App, notches: f32) {
        let canvas = crate::hit::Rect::from_xywh(0.0, 0.0, LOD_CANVAS.0, LOD_CANVAS.1);
        let fit = (LOD_CANVAS.0, LOD_CANVAS.1);
        let centre = (canvas.x + canvas.w / 2.0, canvas.y + canvas.h / 2.0);
        app.inspect_wheel(notches, centre, canvas, fit);
        assert!(app.inspect_zoom() > 1.0);
    }

    /// Seed the preview fields directly so LOD tests do not depend on a
    /// decode completing first.
    fn seed_preview(session: &mut MediaSession, path: &Path, loaded_bucket: u32) {
        session.preview_bucket = 256;
        session.preview_thumb = Some(Arc::new(Pixmap::new(2, 2).unwrap()));
        session.preview_path = Some(path.to_path_buf());
        session.preview_loaded_bucket = loaded_bucket;
        session.dimensions.insert(path.to_path_buf(), (4000, 3000));
    }

    #[test]
    fn lod_bucket_for_bounds() {
        assert_eq!(lod_bucket_for(0), 64);
        assert_eq!(lod_bucket_for(1), 64);
        assert_eq!(lod_bucket_for(64), 64);
        assert_eq!(lod_bucket_for(65), 128);
        assert_eq!(lod_bucket_for(512), 512);
        assert_eq!(lod_bucket_for(513), 1024);
        assert_eq!(lod_bucket_for(2048), 2048);
        assert_eq!(lod_bucket_for(2049), 4096);
        assert_eq!(lod_bucket_for(8192), 8192);
        assert_eq!(lod_bucket_for(99999), 8192);
        let mut previous = 0;
        for needed in 0..=9000u32 {
            let bucket = lod_bucket_for(needed);
            assert!(bucket.is_power_of_two(), "{bucket} not a power of two");
            assert!((64..=8192).contains(&bucket));
            assert!(bucket >= needed.min(8192));
            assert!(bucket >= previous);
            previous = bucket;
        }
    }

    #[test]
    fn lod_target_none_at_fit_or_known() {
        let fit = (400.0, 300.0);
        let img = (4000, 3000);
        // At fit or below there is nothing to re-decode.
        assert_eq!(lod_target_bucket(1.0, fit, img, 64, 8192), None);
        assert_eq!(lod_target_bucket(0.5, fit, img, 64, 8192), None);
        assert_eq!(lod_target_bucket(f32::NAN, fit, img, 64, 8192), None);
        // One 1.25x step displays 500 px -> 512 bucket.
        assert_eq!(lod_target_bucket(1.25, fit, img, 64, 8192), Some(512));
        // Documented case: zoom 2, fit 400x300, 800px source -> 1024 bucket
        // (the displayed 800 px needs the next power of two).
        assert_eq!(
            lod_target_bucket(2.0, (400.0, 300.0), (800, 600), 64, 8192),
            Some(1024)
        );
        // Already loaded at or above the target: nothing to do.
        assert_eq!(
            lod_target_bucket(2.0, (400.0, 300.0), (800, 600), 1024, 8192),
            None
        );
        assert_eq!(
            lod_target_bucket(2.0, (400.0, 300.0), (800, 600), 2048, 8192),
            None
        );
        // Capped by max_bucket (the config preview_bucket ceiling).
        assert_eq!(lod_target_bucket(8.0, fit, img, 64, 512), Some(512));
        // Never asks for more pixels than the source has: a 300px source at
        // 8x asks for 300 px -> 512 bucket.
        assert_eq!(
            lod_target_bucket(8.0, (400.0, 300.0), (300, 200), 64, 8192),
            Some(512)
        );
        // The 8192 cap holds even for huge sources/canvases.
        assert_eq!(
            lod_target_bucket(8.0, (1600.0, 1200.0), (10000, 8000), 4096, 100000),
            Some(8192)
        );
        // Degenerate canvas/zoom produce no target.
        assert_eq!(lod_target_bucket(2.0, (0.0, 0.0), img, 64, 8192), None);
    }

    type ThumbFn = Arc<dyn Fn(&ThumbId) -> Result<DecodedImage, String> + Send + Sync>;

    fn lod_session_with_thumb(
        name: &str,
        thumb: ThumbFn,
    ) -> (MediaSession, mpsc::Receiver<ThumbResult>, PathBuf) {
        let dir = crate::test_root().join(format!("foto-lod-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cache = Arc::new(ThumbCache::new(
            dir.join("thumbs"),
            1024 * 1024,
            Duration::from_secs(60),
        ));
        let (tx, rx) = mpsc::channel();
        let scheduler = ThumbScheduler::with_thumb_fn(
            cache,
            Arc::new(move |result| {
                let _ = tx.send(result);
            }),
            1,
            thumb,
        );
        (
            MediaSession::new(ImagesConfig::default(), scheduler),
            rx,
            dir,
        )
    }

    #[test]
    fn lod_debounces_200ms_single_request() {
        use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
        let jobs = Arc::new(AtomicUsize::new(0));
        let jobs_for_thumb = jobs.clone();
        let (mut session, rx, dir) = lod_session_with_thumb(
            "lod-debounce",
            Arc::new(move |_id| {
                jobs_for_thumb.fetch_add(1, AtomicOrdering::SeqCst);
                Ok(decoded(2, 2, (4000, 3000)))
            }),
        );
        let path = dir.join("big.png");
        let mut app = lod_app(&[path.as_path()]);
        seed_preview(&mut session, &path, 64);

        let t0 = Instant::now();
        // Zoom 1.25^4 -> 977 px displayed -> 1024 bucket. First tick only
        // arms the debounce; no decoder job is queued yet.
        zoom_inspect(&mut app, 4.0);
        assert!(!session.service_lod(&app, LOD_CANVAS, t0));
        assert_eq!(jobs.load(AtomicOrdering::SeqCst), 0);
        assert_eq!(session.lod_deadline(), Some(t0 + LOD_DEBOUNCE));

        // Zooming further at t0+100ms changes the target to 4096; the debounce
        // window restarts and still no request is issued.
        zoom_inspect(&mut app, 10.0);
        let t1 = t0 + Duration::from_millis(100);
        assert!(!session.service_lod(&app, LOD_CANVAS, t1));
        assert_eq!(jobs.load(AtomicOrdering::SeqCst), 0);
        assert_eq!(session.lod_deadline(), Some(t1 + LOD_DEBOUNCE));

        // The original deadline is stale now: nothing fires at t0+200.
        let t2 = t0 + Duration::from_millis(199);
        assert!(!session.service_lod(&app, LOD_CANVAS, t2));
        assert_eq!(jobs.load(AtomicOrdering::SeqCst), 0);

        // At the restarted deadline exactly one 4096 request is issued.
        let t3 = t1 + LOD_DEBOUNCE;
        assert!(session.service_lod(&app, LOD_CANVAS, t3));
        assert_eq!(session.lod_deadline(), None);
        let result = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("LOD decode result");
        assert_eq!(result.id.path, path);
        assert_eq!(result.id.bucket, 4096);
        assert_eq!(jobs.load(AtomicOrdering::SeqCst), 1);

        // While InFlight no second request is made, even at a later deadline.
        assert!(!session.service_lod(&app, LOD_CANVAS, t3 + LOD_DEBOUNCE));
        assert_eq!(jobs.load(AtomicOrdering::SeqCst), 1);

        // Delivering the result promotes the bucket and returns to Idle; a
        // follow-up tick now sees the target as already loaded.
        session.on_result(result, Some(&path));
        assert_eq!(session.preview_loaded_bucket, 4096);
        assert!(!session.service_lod(&app, LOD_CANVAS, t3 + LOD_DEBOUNCE));
        assert_eq!(jobs.load(AtomicOrdering::SeqCst), 1);
        drop(session);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lod_promotes_higher_bucket_never_downgrades() {
        let (mut session, _rx, dir) = session_with_channel("lod-promote");
        let path = dir.join("promote.png");
        let mut app = lod_app(&[path.as_path()]);
        seed_preview(&mut session, &path, 64);

        // 512 is accepted and promoted (>= preview_bucket 256).
        session.on_result(
            thumb_result(&path, 512, Ok(decoded(4, 4, (4000, 3000)))),
            Some(&path),
        );
        assert_eq!(session.preview_loaded_bucket, 512);
        assert_eq!(session.preview_thumb.as_ref().unwrap().width(), 4);

        // A larger bucket replaces it.
        session.on_result(
            thumb_result(&path, 2048, Ok(decoded(8, 8, (4000, 3000)))),
            Some(&path),
        );
        assert_eq!(session.preview_loaded_bucket, 2048);
        assert_eq!(session.preview_thumb.as_ref().unwrap().width(), 8);

        // A later lower-bucket result never downgrades the preview.
        session.on_result(
            thumb_result(&path, 512, Ok(decoded(4, 4, (4000, 3000)))),
            Some(&path),
        );
        assert_eq!(session.preview_loaded_bucket, 2048);
        assert_eq!(session.preview_thumb.as_ref().unwrap().width(), 8);

        // A failed in-flight LOD decode returns to Idle and records the bucket
        // as failed, so it is not retried.
        session.lod_state = LodState::InFlight {
            path: path.clone(),
            bucket: 4096,
        };
        session.on_result(
            thumb_result(&path, 4096, Err("decode failed".to_string())),
            Some(&path),
        );
        assert_eq!(session.lod_state, LodState::Idle);
        assert!(session.failed.contains(&ThumbId {
            path: path.clone(),
            bucket: 4096,
        }));

        // Zoom 8x on a 4000px source needs 4096; the failed bucket stops the
        // debounce from ever arming.
        zoom_inspect(&mut app, 10.0);
        assert!(!session.service_lod(&app, LOD_CANVAS, Instant::now()));
        assert_eq!(session.lod_deadline(), None);
        assert_eq!(session.lod_state, LodState::Idle);
        drop(session);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lod_resets_on_selection_change_and_inspect_exit() {
        let (mut session, _rx, dir) = session_with_channel("lod-reset");
        let first = dir.join("a.png");
        let second = dir.join("b.png");
        let mut app = lod_app(&[first.as_path(), second.as_path()]);
        seed_preview(&mut session, &first, 64);
        zoom_inspect(&mut app, 4.0);

        let now = Instant::now();
        assert!(!session.service_lod(&app, LOD_CANVAS, now));
        assert!(session.lod_deadline().is_some());
        assert!(matches!(session.lod_state, LodState::Debouncing { .. }));

        // Moving to another row invalidates the preview; LOD resets and the
        // pending debounce is dropped.
        assert!(app.select_matching("b.png", None));
        assert!(!session.service_lod(&app, LOD_CANVAS, now));
        assert_eq!(session.lod_deadline(), None);
        assert_eq!(session.lod_state, LodState::Idle);

        // Zooming the new image arms a fresh debounce, then leaving inspect
        // drops it again.
        seed_preview(&mut session, &second, 64);
        app.inspect_wheel(
            4.0,
            (LOD_CANVAS.0 / 2.0, LOD_CANVAS.1 / 2.0),
            crate::hit::Rect::from_xywh(0.0, 0.0, LOD_CANVAS.0, LOD_CANVAS.1),
            LOD_CANVAS,
        );
        assert!(!session.service_lod(&app, LOD_CANVAS, now));
        assert!(session.lod_deadline().is_some());
        app.exit_inspect();
        assert!(!app.inspect_active());
        assert!(!session.service_lod(&app, LOD_CANVAS, now));
        assert_eq!(session.lod_deadline(), None);
        assert_eq!(session.lod_state, LodState::Idle);
        drop(session);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lod_skips_animation() {
        let (mut session, _rx, dir) = session_with_channel("lod-anim");
        let path = dir.join("anim.gif");
        let mut app = lod_app(&[path.as_path()]);
        seed_preview(&mut session, &path, 64);
        let frame = AnimationFrame {
            pixmap: Arc::new(Pixmap::new(2, 2).unwrap()),
            delay: Duration::from_millis(100),
        };
        session.animation = Some(AnimationState::new(
            path.clone(),
            vec![frame],
            Instant::now(),
        ));
        zoom_inspect(&mut app, 4.0);
        assert!(!session.service_lod(&app, LOD_CANVAS, Instant::now()));
        assert_eq!(session.lod_state, LodState::Idle);
        assert_eq!(session.lod_deadline(), None);

        // While the animation worker is still loading the path, LOD stays off
        // as well.
        session.animation = None;
        session.animation_loading = Some(path.clone());
        assert!(!session.service_lod(&app, LOD_CANVAS, Instant::now()));
        assert_eq!(session.lod_deadline(), None);
        drop(session);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lod_cache_reuse() {
        use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
        let jobs = Arc::new(AtomicUsize::new(0));
        let jobs_for_thumb = jobs.clone();
        let (mut session, rx, dir) = lod_session_with_thumb(
            "lod-cache",
            Arc::new(move |_id| {
                jobs_for_thumb.fetch_add(1, AtomicOrdering::SeqCst);
                Ok(decoded(2, 2, (4000, 3000)))
            }),
        );
        let path = dir.join("cached.png");
        std::fs::write(&path, b"cached").unwrap();
        // Pre-populate the persistent cache at the bucket zoom 1.25^7 needs
        // (fit 400 px * 4.768 = 1908 px -> 2048 bucket).
        let key = ThumbKey::for_path(&path, 2048).unwrap();
        session
            .scheduler
            .cache()
            .store(&key, &decoded(8, 8, (4000, 3000)))
            .unwrap();
        let mut app = lod_app(&[path.as_path()]);
        seed_preview(&mut session, &path, 64);
        zoom_inspect(&mut app, 7.0);

        let t0 = Instant::now();
        assert!(!session.service_lod(&app, LOD_CANVAS, t0));
        assert_eq!(
            session.lod_state,
            LodState::Debouncing {
                path: path.clone(),
                bucket: 2048,
                due: t0 + LOD_DEBOUNCE,
            }
        );
        // At the deadline the cache hit promotes synchronously: no worker job
        // and no channel result.
        assert!(session.service_lod(&app, LOD_CANVAS, t0 + LOD_DEBOUNCE));
        assert_eq!(jobs.load(AtomicOrdering::SeqCst), 0);
        assert!(rx.try_recv().is_err());
        assert_eq!(session.preview_loaded_bucket, 2048);
        assert_eq!(session.preview_thumb.as_ref().unwrap().width(), 8);
        assert_eq!(session.lod_state, LodState::Idle);
        assert_eq!(session.lod_deadline(), None);
        drop(session);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
