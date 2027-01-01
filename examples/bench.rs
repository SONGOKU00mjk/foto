//! Reproducible performance harness for foto.
//!
//! This example measures:
//! - cold start to the first committed frame (spawn -> first-frame notification)
//! - active RSS right after the first frame
//! - input-to-photon proxy: filter 10k entries and redraw the visible frame
//! - release binary size
//! - the full frame path without a compositor: `MediaSession::prepare` (cache
//!   hit), `Renderer::render`, damage diff, shm RGBA->ARGB8888 copy and the
//!   `last_frame` snapshot used by `wayland.rs::render_if_ready`
//!
//! All time values are milliseconds; binary size is bytes; RSS is KiB.
//! Set FOTO_BENCH_JSON_OUT=<path> to also write a machine-readable summary.
//!
//! Run with: cargo build --release --bin foto --example bench && ./target/release/examples/bench

use foto::app::{App, Settings};
use foto::config::{Colors, Dimension, ImagesConfig, Layout, Preset};
use foto::entry::{Action, Entry, MediaInfo, ModeId};
use foto::matcher::{CaseMode, MatchMode};
use foto::media::cache::{ThumbCache, ThumbKey};
use foto::media::decode;
use foto::media::scheduler::{ThumbResult, ThumbScheduler};
use foto::media::session::MediaSession;
use foto::shm;
use foto::text::load_font_set;
use foto::ui::{compute_geometry, ImageLayout, Renderer};
use std::fs::File;
use std::io::Read;
use std::os::fd::FromRawFd;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

const RENDER_IMAGES_DEFAULT: usize = 24;
const RENDER_ITERATIONS: usize = 15;

fn main() {
    let mut json = JsonSummary::new();
    json.string("schema", "foto-bench-v1");
    json.string("units.time", "ms");
    json.string("units.samples", "ms");
    json.string("units.size", "bytes");
    json.string("units.rss", "kb");

    let bin = binary_path();
    println!("foto benchmark");
    println!("binary: {}", bin.display());
    json.string("binary", &bin.display().to_string());
    println!(
        "environment: os={} arch={} wayland={:?} desktop={:?}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        std::env::var("WAYLAND_DISPLAY").ok(),
        std::env::var("XDG_CURRENT_DESKTOP").ok(),
    );
    json.string("environment.os", std::env::consts::OS);
    json.string("environment.arch", std::env::consts::ARCH);
    match std::fs::metadata(&bin) {
        Ok(meta) => {
            println!(
                "binary size: {:.2} MiB ({} bytes)",
                meta.len() as f64 / (1024.0 * 1024.0),
                meta.len()
            );
            json.num("binary.size_bytes", meta.len() as f64);
        }
        Err(err) => println!("binary size: unavailable ({err})"),
    }

    println!();
    println!("cold start to first frame (target <= 20 ms for drun/run/dmenu):");
    for (label, args) in [
        ("drun", vec!["--show", "drun"]),
        ("run", vec!["--show", "run"]),
        ("dmenu", vec!["--dmenu"]),
    ] {
        match measure_mode(&bin, &args) {
            Ok(result) => {
                let (min, median, max) = summarize(&result.times);
                let p95 = percentile_ms(&result.times, 0.95);
                print!("  {label:6} median={median:7.2} ms  min={min:7.2}  max={max:7.2}");
                if let Some(rss) = result.rss_kb {
                    print!("  rss={:.2} MiB", rss as f64 / 1024.0);
                }
                println!();
                println!("         samples(ms): {}", format_samples(&result.times));
                let prefix = format!("cold_start.{label}");
                json.num(&format!("{prefix}.median_ms"), median);
                json.num(&format!("{prefix}.min_ms"), min);
                json.num(&format!("{prefix}.max_ms"), max);
                json.num(&format!("{prefix}.p95_ms"), p95);
                json.num_array(&format!("{prefix}.samples_ms"), &times_ms(&result.times));
                if let Some(rss) = result.rss_kb {
                    json.num(&format!("{prefix}.rss_kb"), rss as f64);
                }
            }
            Err(err) => println!("  {label:6} measurement failed: {err}"),
        }
    }

    println!();
    println!(
        "idle background RAM: 0 MB by design (single-shot process exits on selection or Escape)"
    );
    println!("active RSS target: <= 25 MiB for drun/run/dmenu (measured after first frame)");

    println!();
    println!("input-to-photon proxy with 10,000 entries (target <= 8 ms):");
    match filter_render_bench() {
        Ok(metrics) => {
            println!(
                "  filter 10k median={:.3} ms min={:.3} max={:.3} p95={:.3}",
                metrics.filter_median, metrics.filter_min, metrics.filter_max, metrics.filter_p95
            );
            println!(
                "  filter+redraw median={:.3} ms min={:.3} max={:.3} p95={:.3}",
                metrics.full_median, metrics.full_min, metrics.full_max, metrics.full_p95
            );
            println!("  full samples(ms): {}", metrics.full_samples);
            println!(
                "  redraw surface: {}x{} logical at scale 1.0, {} rows",
                metrics.logical_w, metrics.logical_h, metrics.rows
            );
            json.num("filter_10k.filter.min_ms", metrics.filter_min);
            json.num("filter_10k.filter.median_ms", metrics.filter_median);
            json.num("filter_10k.filter.max_ms", metrics.filter_max);
            json.num("filter_10k.filter.p95_ms", metrics.filter_p95);
            json.num("filter_10k.filter_redraw.min_ms", metrics.full_min);
            json.num("filter_10k.filter_redraw.median_ms", metrics.full_median);
            json.num("filter_10k.filter_redraw.max_ms", metrics.full_max);
            json.num("filter_10k.filter_redraw.p95_ms", metrics.full_p95);
            json.string("filter_10k.filter_redraw.samples_ms", &metrics.full_samples);
            json.num("filter_10k.surface.logical_w", metrics.logical_w as f64);
            json.num("filter_10k.surface.logical_h", metrics.logical_h as f64);
            json.num("filter_10k.surface.rows", metrics.rows as f64);
        }
        Err(err) => println!("  benchmark failed: {err}"),
    }

    println!();
    if let Ok(dir) = std::env::var("FOTO_BENCH_IMAGES_DIR") {
        println!("images mode cached grid (target <= 35 ms, RSS <= 128 MiB):");
        let args = vec!["images", dir.as_str()];
        match measure_mode(&bin, &args) {
            Ok(result) => {
                let (min, median, max) = summarize(&result.times);
                let p95 = percentile_ms(&result.times, 0.95);
                print!("  images median={median:7.2} ms  min={min:7.2}  max={max:7.2}");
                if let Some(rss) = result.rss_kb {
                    print!("  rss={:.2} MiB", rss as f64 / 1024.0);
                }
                println!();
                println!("         samples(ms): {}", format_samples(&result.times));
                json.num("images_mode.cached_grid.median_ms", median);
                json.num("images_mode.cached_grid.min_ms", min);
                json.num("images_mode.cached_grid.max_ms", max);
                json.num("images_mode.cached_grid.p95_ms", p95);
                json.num_array(
                    "images_mode.cached_grid.samples_ms",
                    &times_ms(&result.times),
                );
                if let Some(rss) = result.rss_kb {
                    json.num("images_mode.cached_grid.rss_kb", rss as f64);
                }
            }
            Err(err) => println!("  images measurement failed: {err}"),
        }
    } else {
        println!("images-mode budgets (cached grid <= 35 ms, RSS <= 128 MiB) are verified in M2.");
        println!("Set FOTO_BENCH_IMAGES_DIR=<folder> (and XDG_CACHE_HOME for a warm cache) to measure images mode here.");
    }

    println!();
    match render_path_bench(&mut json) {
        Ok(()) => {}
        Err(err) => println!("  full render path measurement failed: {err}"),
    }

    if let Ok(out) = std::env::var("FOTO_BENCH_JSON_OUT") {
        let path = PathBuf::from(out);
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        match json.write_to(&path) {
            Ok(()) => println!("\njson summary: {}", path.display()),
            Err(err) => println!("\njson summary failed ({}): {err}", path.display()),
        }
    }
}

struct StartResult {
    times: Vec<Duration>,
    rss_kb: Option<u64>,
}

fn binary_path() -> PathBuf {
    if let Some(arg) = std::env::args().nth(1) {
        return PathBuf::from(arg);
    }
    let mut path = std::env::current_exe().expect("current executable");
    path.pop(); // examples/bench -> examples
    path.pop(); // examples -> release (or debug)
    path.push("foto");
    path
}

fn measure_mode(bin: &Path, args: &[&str]) -> Result<StartResult, String> {
    // Two warmup runs populate the filesystem cache and any index caches.
    for _ in 0..2 {
        let _ = measure_once(bin, args);
    }
    let mut times = Vec::new();
    let mut rss_kb = None;
    for _ in 0..9 {
        let (duration, rss) = measure_once(bin, args)?;
        if rss_kb.is_none() {
            rss_kb = rss;
        }
        times.push(duration);
    }
    Ok(StartResult { times, rss_kb })
}

fn measure_once(bin: &Path, args: &[&str]) -> Result<(Duration, Option<u64>), String> {
    let mut fds = [0i32; 2];
    // SAFETY: pipe writes two valid file descriptors into the array.
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(format!("pipe failed: {}", std::io::Error::last_os_error()));
    }
    let mut read_file = unsafe { File::from_raw_fd(fds[0]) };
    let write_fd = fds[1];
    let start = Instant::now();
    let mut child = Command::new(bin)
        .args(args)
        .env("FOTO_READY_FD", write_fd.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|err| format!("cannot spawn foto: {err}"))?;
    // The child got its own copy of the write end.
    unsafe { libc::close(write_fd) };
    let mut pollfd = libc::pollfd {
        fd: fds[0],
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: pollfd points to one initialized pollfd structure.
    let ready = unsafe { libc::poll(&mut pollfd, 1, 3000) };
    let elapsed = start.elapsed();
    if ready <= 0 {
        let _ = child.kill();
        let _ = child.wait();
        return Err(if ready == 0 {
            "timed out waiting for the first frame".to_string()
        } else {
            format!("poll failed: {}", std::io::Error::last_os_error())
        });
    }
    let mut byte = [0u8; 1];
    let n = read_file
        .read(&mut byte)
        .map_err(|err| format!("read ready pipe failed: {err}"))?;
    let rss = read_rss_kb(child.id());
    let _ = child.kill();
    let _ = child.wait();
    if n == 0 {
        return Err("foto exited before the first frame".to_string());
    }
    Ok((elapsed, rss))
}

fn read_rss_kb(pid: u32) -> Option<u64> {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            return rest.split_whitespace().next()?.parse().ok();
        }
    }
    None
}

fn summarize(values: &[Duration]) -> (f64, f64, f64) {
    let mut ms = times_ms(values);
    ms.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let min = ms.first().copied().unwrap_or(0.0);
    let max = ms.last().copied().unwrap_or(0.0);
    let median = ms.get(ms.len() / 2).copied().unwrap_or(0.0);
    (min, median, max)
}

fn times_ms(values: &[Duration]) -> Vec<f64> {
    values
        .iter()
        .map(|duration| duration.as_secs_f64() * 1000.0)
        .collect()
}

/// Nearest-rank percentile (p in 0.0..=1.0).
fn percentile_ms(values: &[Duration], p: f64) -> f64 {
    let mut ms = times_ms(values);
    if ms.is_empty() {
        return 0.0;
    }
    ms.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let rank = ((ms.len() as f64 * p.clamp(0.0, 1.0)).ceil() as usize).saturating_sub(1);
    ms[rank.min(ms.len() - 1)]
}

fn format_samples(values: &[Duration]) -> String {
    values
        .iter()
        .map(|duration| format!("{:.2}", duration.as_secs_f64() * 1000.0))
        .collect::<Vec<_>>()
        .join(", ")
}

struct FilterMetrics {
    filter_min: f64,
    filter_median: f64,
    filter_max: f64,
    filter_p95: f64,
    full_min: f64,
    full_median: f64,
    full_max: f64,
    full_p95: f64,
    full_samples: String,
    logical_w: f32,
    logical_h: f32,
    rows: usize,
}

fn filter_render_bench() -> Result<FilterMetrics, String> {
    let layout = Layout::default();
    let colors = Colors::default();
    let font = load_font_set(&layout.font, &layout.font_fallback)?;
    let geo = compute_geometry(&layout, 1920.0, 1080.0);
    let mut renderer = Renderer::new(
        font,
        &layout,
        &colors,
        &geo,
        1.0,
        foto::ui::ImageLayout::default(),
    )?;

    let mut entries = Vec::with_capacity(10_000);
    for index in 0..10_000usize {
        entries.push(Entry {
            text: format!("Firefox Browser Profile {index}"),
            extra: Some(format!("web internet {index}")),
            info: None,
            icon: None,
            selectable: true,
            source_index: index,
            action: Action::Dmenu,
            bias: 0,
            frecency_key: None,
            origin: ModeId::Dmenu,
            media: None,
        });
    }
    let settings = Settings {
        matcher_mode: MatchMode::Fuzzy,
        case_mode: CaseMode::Smart,
        viewport_rows: geo.rows,
        ..Settings::default()
    };
    let mut app = App::new(ModeId::Dmenu, entries, settings);
    app.set_viewport_rows(geo.rows);

    // Warm up the glyph atlas and filter path.
    for _ in 0..3 {
        app.clear_input();
        app.insert_text("fir");
        app.insert_text("e");
        renderer.render(&app, None);
    }

    let mut filter_times = Vec::new();
    let mut full_times = Vec::new();
    for _ in 0..11 {
        app.clear_input();
        app.insert_text("fir");
        let start = Instant::now();
        app.insert_text("e");
        let filter_elapsed = start.elapsed();
        let start = Instant::now();
        renderer.render(&app, None);
        let render_elapsed = start.elapsed();
        filter_times.push(filter_elapsed);
        full_times.push(filter_elapsed + render_elapsed);
    }

    let (filter_min, filter_median, filter_max) = summarize(&filter_times);
    let (full_min, full_median, full_max) = summarize(&full_times);
    Ok(FilterMetrics {
        filter_min,
        filter_median,
        filter_max,
        filter_p95: percentile_ms(&filter_times, 0.95),
        full_min,
        full_median,
        full_max,
        full_p95: percentile_ms(&full_times, 0.95),
        full_samples: format_samples(&full_times),
        logical_w: geo.logical_w,
        logical_h: geo.logical_h,
        rows: geo.rows,
    })
}

fn env_usize(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|value| value.trim().parse::<usize>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(default)
}

/// Build a set of generated PNG fixtures under target/bench-tmp/images.
fn generate_images(dir: &Path, count: usize) -> Result<Vec<PathBuf>, String> {
    std::fs::create_dir_all(dir)
        .map_err(|err| format!("cannot create {}: {err}", dir.display()))?;
    let mut paths = Vec::with_capacity(count);
    for index in 0..count {
        let path = dir.join(format!("bench-{index:03}.png"));
        if !path.is_file() {
            let mut image = image::RgbaImage::new(512, 512);
            for (x, y, pixel) in image.enumerate_pixels_mut() {
                let r = ((x * 7 + index as u32 * 31) % 256) as u8;
                let g = ((y * 5 + index as u32 * 17) % 256) as u8;
                let b = (((x + y) * 3 + index as u32) % 256) as u8;
                *pixel = image::Rgba([r, g, b, 255]);
            }
            image
                .save(&path)
                .map_err(|err| format!("cannot write {}: {err}", path.display()))?;
        }
        paths.push(path);
    }
    Ok(paths)
}

/// Local mirror of wayland.rs::damage_rects (private in the crate) so the
/// harness can time the same diff-and-group algorithm without a compositor.
fn diff_rects(
    previous: &[u8],
    current: &[u8],
    width: u32,
    height: u32,
) -> Vec<(i32, i32, i32, i32)> {
    let stride = width as usize * 4;
    if previous.len() != current.len() || previous.len() != stride * height as usize {
        return vec![(0, 0, width as i32, height as i32)];
    }
    let mut rects = Vec::new();
    let mut y = 0u32;
    while y < height {
        let row_start = y as usize * stride;
        let row_end = row_start + stride;
        if previous[row_start..row_end] == current[row_start..row_end] {
            y += 1;
            continue;
        }
        let start_y = y;
        let mut min_x = width;
        let mut max_x = 0u32;
        while y < height {
            let row_start = y as usize * stride;
            let row_end = row_start + stride;
            if previous[row_start..row_end] == current[row_start..row_end] {
                break;
            }
            for x in 0..width {
                let idx = row_start + x as usize * 4;
                if previous[idx..idx + 4] != current[idx..idx + 4] {
                    min_x = min_x.min(x);
                    max_x = max_x.max(x);
                }
            }
            y += 1;
        }
        if min_x <= max_x {
            rects.push((
                min_x as i32,
                start_y as i32,
                (max_x - min_x + 1) as i32,
                (y - start_y) as i32,
            ));
        }
    }
    rects
}

fn print_timing(label: &str, times: &[Duration], unit: &str) {
    let (min, median, max) = summarize(times);
    let p95 = percentile_ms(times, 0.95);
    println!(
        "  {label:9} median={median:7.2} ms  p95={p95:7.2} ms  min={min:7.2}  max={max:7.2}  {unit}"
    );
}

fn json_timing(json: &mut JsonSummary, prefix: &str, times: &[Duration]) {
    let (min, median, max) = summarize(times);
    json.num(&format!("{prefix}.median_ms"), median);
    json.num(&format!("{prefix}.min_ms"), min);
    json.num(&format!("{prefix}.max_ms"), max);
    json.num(&format!("{prefix}.p95_ms"), percentile_ms(times, 0.95));
    json.num_array(&format!("{prefix}.samples_ms"), &times_ms(times));
}

/// Full frame path without a compositor: decode/cache-miss of N generated
/// PNGs, then warmed `MediaSession::prepare` + `Renderer::render` + damage
/// diff + RGBA->ARGB8888 shm copy + `last_frame` snapshot, matching the order
/// in wayland.rs::render_if_ready.
fn render_path_bench(json: &mut JsonSummary) -> Result<(), String> {
    println!("full render path without a compositor (prepare + render + damage + shm copy):");
    let count = env_usize("FOTO_BENCH_RENDER_IMAGES", RENDER_IMAGES_DEFAULT);
    let work = PathBuf::from("target/bench-tmp");
    let images_dir = work.join("images");
    let thumbs_dir = work.join("thumbs");
    let paths = generate_images(&images_dir, count)?;
    println!(
        "  fixtures: {count} generated 512x512 PNGs in {} (override with FOTO_BENCH_RENDER_IMAGES)",
        images_dir.display()
    );
    json.num("render_path.images", count as f64);
    json.string(
        "render_path.fixtures_dir",
        &images_dir.display().to_string(),
    );

    let bucket = 512u32;
    let max_bytes = 512 * 1024 * 1024;
    let _ = std::fs::remove_dir_all(&thumbs_dir);
    std::fs::create_dir_all(&thumbs_dir)
        .map_err(|err| format!("cannot create {}: {err}", thumbs_dir.display()))?;
    let cache = Arc::new(ThumbCache::new(
        thumbs_dir.clone(),
        max_bytes,
        Duration::from_secs(24 * 3600),
    ));

    // Cold decode of the fixture set (decode + fit + cache store).
    let mut decode_times = Vec::new();
    let mut store_times = Vec::new();
    for path in &paths {
        let key = ThumbKey::for_path(path, bucket)
            .map_err(|err| format!("cannot hash {}: {err}", path.display()))?;
        let start = Instant::now();
        let decoded = decode::decode_file_fit(path, bucket, bucket)?;
        decode_times.push(start.elapsed());
        let start = Instant::now();
        cache
            .store(&key, &decoded)
            .map_err(|err| format!("cannot store thumbnail: {err}"))?;
        store_times.push(start.elapsed());
    }

    let (tx, _rx) = std::sync::mpsc::channel::<ThumbResult>();
    let emit = Arc::new(move |result: ThumbResult| {
        let _ = tx.send(result);
    });
    let workers = 2;
    let scheduler = ThumbScheduler::new(cache, emit, workers);

    let images_config = ImagesConfig {
        root: Some(images_dir.clone()),
        recursive: true,
        ..ImagesConfig::default()
    };
    let mut session = MediaSession::new(images_config.clone(), scheduler);

    let mut entries = Vec::with_capacity(paths.len());
    for (index, path) in paths.iter().enumerate() {
        entries.push(Entry {
            text: format!("bench-{index:03}.png"),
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
                path: path.clone(),
                is_dir: false,
                file_size: std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0),
                modified_secs: None,
                format: Some("PNG".to_string()),
                width: Some(512),
                height: Some(512),
                random_rank: 0,
            }),
        });
    }

    let layout = Layout {
        preset: Preset::Grid,
        height: Some(Dimension::Px(1080.0)),
        ..Layout::default()
    };
    let colors = Colors::default();
    let font = load_font_set(&layout.font, &layout.font_fallback)?;
    let geo = compute_geometry(&layout, 1920.0, 1080.0);
    let image_layout = ImageLayout {
        columns: images_config.columns,
        aspect: images_config.aspect,
        show_captions: images_config.show_captions,
    };
    let mut renderer = Renderer::new(font, &layout, &colors, &geo, 1.0, image_layout)?;

    let mut app = App::new(ModeId::Images, entries, Settings::default());
    if let Some(capacity) = renderer.media_visible_capacity(&app) {
        app.set_viewport_rows(capacity);
    }
    if let Some(columns) = renderer.media_grid_columns(&app) {
        app.set_grid_columns(columns);
    }

    // Warm up the cache-hit path, glyph atlas and pixmap state.
    let mut last_frame: Option<Vec<u8>> = None;
    for _ in 0..3 {
        session.prepare(&app, 1.0, layout.preset);
        {
            let view = session.view();
            renderer.render(&app, Some(&view));
        }
        last_frame = Some(renderer.pixmap.data().to_vec());
    }

    let mut prepare_times = Vec::new();
    let mut render_times = Vec::new();
    let mut damage_times = Vec::new();
    let mut copy_times = Vec::new();
    let mut snapshot_times = Vec::new();
    let mut total_times = Vec::new();
    let mut shm_buffer: Vec<u8> = Vec::new();

    for _ in 0..RENDER_ITERATIONS {
        let total_start = Instant::now();

        let start = Instant::now();
        session.prepare(&app, 1.0, layout.preset);
        prepare_times.push(start.elapsed());

        let start = Instant::now();
        {
            let view = session.view();
            renderer.render(&app, Some(&view));
        }
        render_times.push(start.elapsed());

        let data = renderer.pixmap.data();
        let start = Instant::now();
        let damage = match &last_frame {
            Some(previous) if previous.len() == data.len() => {
                diff_rects(previous, data, renderer.buffer_w, renderer.buffer_h)
            }
            _ => vec![(0, 0, renderer.buffer_w as i32, renderer.buffer_h as i32)],
        };
        damage_times.push(start.elapsed());
        std::hint::black_box(&damage);

        let start = Instant::now();
        if shm_buffer.len() != data.len() {
            shm_buffer.resize(data.len(), 0);
        }
        shm::rgba_to_argb8888(data, &mut shm_buffer);
        copy_times.push(start.elapsed());
        std::hint::black_box(&shm_buffer);

        let start = Instant::now();
        last_frame = Some(data.to_vec());
        snapshot_times.push(start.elapsed());

        total_times.push(total_start.elapsed());
    }

    let buffer_bytes = renderer.buffer_w as usize * renderer.buffer_h as usize * 4;
    let grid_columns = renderer.media_grid_columns(&app).unwrap_or(0);
    println!(
        "  surface: {}x{} px ({} bytes RGBA), rows={}, grid columns={}, viewport entries={}",
        renderer.buffer_w,
        renderer.buffer_h,
        buffer_bytes,
        geo.rows,
        grid_columns,
        app.viewport_rows
    );
    print_timing("prepare", &prepare_times, "cache-hit MediaSession::prepare");
    print_timing("render", &render_times, "Renderer::render full frame");
    print_timing("damage", &damage_times, "row diff -> damage rects");
    print_timing("copy", &copy_times, "RGBA -> ARGB8888 shm copy");
    print_timing("snapshot", &snapshot_times, "last_frame to_vec clone");
    print_timing("total", &total_times, "prepare+render+damage+copy+snapshot");
    println!("  total samples(ms): {}", format_samples(&total_times));
    print_timing("decode", &decode_times, "cold PNG decode+fit");
    print_timing("store", &store_times, "thumbnail cache store");

    json.num("render_path.surface.width_px", renderer.buffer_w as f64);
    json.num("render_path.surface.height_px", renderer.buffer_h as f64);
    json.num("render_path.surface.bytes", buffer_bytes as f64);
    json.num("render_path.rows", geo.rows as f64);
    json.num("render_path.viewport_entries", app.viewport_rows as f64);
    json.num("render_path.iterations", RENDER_ITERATIONS as f64);
    json_timing(json, "render_path.prepare", &prepare_times);
    json_timing(json, "render_path.render", &render_times);
    json_timing(json, "render_path.damage", &damage_times);
    json_timing(json, "render_path.copy", &copy_times);
    json_timing(json, "render_path.snapshot", &snapshot_times);
    json_timing(json, "render_path.total", &total_times);
    json_timing(json, "render_path.decode_cold", &decode_times);
    json_timing(json, "render_path.cache_store", &store_times);
    Ok(())
}

struct JsonSummary {
    fields: Vec<(String, String)>,
}

impl JsonSummary {
    fn new() -> Self {
        JsonSummary { fields: Vec::new() }
    }

    fn raw(&mut self, key: &str, raw: &str) {
        self.fields.push((key.to_string(), raw.to_string()));
    }

    fn num(&mut self, key: &str, value: f64) {
        let raw = if value.is_finite() {
            format!("{value:.6}")
        } else {
            "null".to_string()
        };
        self.raw(key, &raw);
    }

    fn string(&mut self, key: &str, value: &str) {
        self.raw(key, &format!("\"{}\"", json_escape(value)));
    }

    fn num_array(&mut self, key: &str, values: &[f64]) {
        let items = values
            .iter()
            .map(|value| {
                if value.is_finite() {
                    format!("{value:.4}")
                } else {
                    "null".to_string()
                }
            })
            .collect::<Vec<_>>()
            .join(", ");
        self.raw(key, &format!("[{items}]"));
    }

    fn to_json(&self) -> String {
        let mut out = String::from("{\n");
        for (index, (key, value)) in self.fields.iter().enumerate() {
            out.push_str(&format!("  \"{}\": {value}", json_escape(key)));
            if index + 1 < self.fields.len() {
                out.push(',');
            }
            out.push('\n');
        }
        out.push_str("}\n");
        out
    }

    fn write_to(&self, path: &Path) -> std::io::Result<()> {
        std::fs::write(path, self.to_json())
    }
}

fn json_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}
