//! Reproducible performance harness for foto.
//!
//! This example measures:
//! - cold start to the first committed frame (spawn -> first-frame notification)
//! - active RSS right after the first frame
//! - input-to-photon proxy: filter 10k entries and redraw the visible frame
//! - release binary size
//!
//! Run with: cargo build --release --bin foto --example bench && ./target/release/examples/bench

use foto::app::{App, Settings};
use foto::config::{Colors, Layout};
use foto::entry::{Action, Entry, ModeId};
use foto::matcher::{CaseMode, MatchMode};
use foto::text::load_font;
use foto::ui::{compute_geometry, Renderer};
use std::fs::File;
use std::io::Read;
use std::os::fd::FromRawFd;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn main() {
    let bin = binary_path();
    println!("foto benchmark");
    println!("binary: {}", bin.display());
    println!(
        "environment: os={} arch={} wayland={:?} desktop={:?}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        std::env::var("WAYLAND_DISPLAY").ok(),
        std::env::var("XDG_CURRENT_DESKTOP").ok(),
    );
    match std::fs::metadata(&bin) {
        Ok(meta) => println!(
            "binary size: {:.2} MiB ({} bytes)",
            meta.len() as f64 / (1024.0 * 1024.0),
            meta.len()
        ),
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
                print!("  {label:6} median={median:7.2} ms  min={min:7.2}  max={max:7.2}");
                if let Some(rss) = result.rss_kb {
                    print!("  rss={:.2} MiB", rss as f64 / 1024.0);
                }
                println!();
                println!("         samples(ms): {}", format_samples(&result.times));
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
                "  filter 10k median={:.3} ms min={:.3} max={:.3}",
                metrics.filter_median, metrics.filter_min, metrics.filter_max
            );
            println!(
                "  filter+redraw median={:.3} ms min={:.3} max={:.3}",
                metrics.full_median, metrics.full_min, metrics.full_max
            );
            println!("  full samples(ms): {}", metrics.full_samples);
            println!(
                "  redraw surface: {}x{} logical at scale 1.0, {} rows",
                metrics.logical_w, metrics.logical_h, metrics.rows
            );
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
                print!("  images median={median:7.2} ms  min={min:7.2}  max={max:7.2}");
                if let Some(rss) = result.rss_kb {
                    print!("  rss={:.2} MiB", rss as f64 / 1024.0);
                }
                println!();
                println!("         samples(ms): {}", format_samples(&result.times));
            }
            Err(err) => println!("  images measurement failed: {err}"),
        }
    } else {
        println!("images-mode budgets (cached grid <= 35 ms, RSS <= 128 MiB) are verified in M2.");
        println!("Set FOTO_BENCH_IMAGES_DIR=<folder> (and XDG_CACHE_HOME for a warm cache) to measure images mode here.");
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
    let mut ms: Vec<f64> = values
        .iter()
        .map(|duration| duration.as_secs_f64() * 1000.0)
        .collect();
    ms.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let min = ms.first().copied().unwrap_or(0.0);
    let max = ms.last().copied().unwrap_or(0.0);
    let median = ms.get(ms.len() / 2).copied().unwrap_or(0.0);
    (min, median, max)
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
    full_min: f64,
    full_median: f64,
    full_max: f64,
    full_samples: String,
    logical_w: f32,
    logical_h: f32,
    rows: usize,
}

fn filter_render_bench() -> Result<FilterMetrics, String> {
    let layout = Layout::default();
    let colors = Colors::default();
    let font = load_font(&layout.font)?;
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
        full_min,
        full_median,
        full_max,
        full_samples: format_samples(&full_times),
        logical_w: geo.logical_w,
        logical_h: geo.logical_h,
        rows: geo.rows,
    })
}
