//! Wallpaper action framework: backend auto-detection, adapters, and custom
//! command templates.

use crate::config::{CommandTemplate, HyprpaperMode, WallpaperBackend, WallpaperConfig};
use crate::media::decode;
use crate::util;
use crate::xdg;
use std::fs;
use std::os::unix::fs::FileTypeExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Byte cap for output captured from a wallpaper daemon IPC command.
const CHECKED_OUTPUT_LIMIT: u64 = 1024 * 1024;
/// Upper bound for reading the persisted hyprpaper state file.
const MAX_STATE_BYTES: u64 = 1024 * 1024;

/// Values available to custom command placeholders.
#[derive(Debug, Clone)]
pub struct PlaceholderContext {
    pub path: PathBuf,
    /// All marked/selected canonical paths; `path` is always `paths[0]`.
    pub paths: Vec<PathBuf>,
    pub output: Option<String>,
    pub dimensions: Option<(u32, u32)>,
    pub dimension_error: Option<String>,
}

impl PlaceholderContext {
    fn filename(&self) -> String {
        self.path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.to_string_lossy().into_owned())
    }

    fn dir(&self) -> String {
        self.path
            .parent()
            .map(|parent| parent.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    fn require_output(&self) -> Result<&str, String> {
        self.output.as_deref().ok_or_else(|| {
            "wallpaper placeholder {output} requires a focused Wayland output (or [wallpaper] output)"
                .to_string()
        })
    }

    fn require_dimensions(&self) -> Result<(u32, u32), String> {
        self.dimensions.ok_or_else(|| {
            format!(
                "wallpaper placeholder {{width}}/{{height}} requires readable image dimensions: {}",
                self.dimension_error
                    .as_deref()
                    .unwrap_or("dimensions are unavailable")
            )
        })
    }
}

/// POSIX shell quoting for a single argument.
pub fn shell_quote(value: &str) -> String {
    if value.is_empty() {
        return "''".to_string();
    }
    if value
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c))
    {
        return value.to_string();
    }
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// Placeholder names recognized by both shell and argv expansion, longest
/// first so `{paths}` is not mistaken for `{path}`.
const PLACEHOLDERS: [&str; 9] = [
    "{paths_nul}",
    "{paths}",
    "{raw_path}",
    "{path}",
    "{filename}",
    "{dir}",
    "{output}",
    "{width}",
    "{height}",
];

/// Expand placeholders in a single pass over the original template. Values
/// substituted for one placeholder are never rescanned, so a file name that
/// happens to contain placeholder syntax cannot be re-expanded (which could
/// otherwise break shell quoting or inject raw text).
fn expand_placeholders<F>(template: &str, mut replacement: F) -> Result<String, String>
where
    F: FnMut(&str) -> Result<String, String>,
{
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    'scan: while let Some(brace) = rest.find('{') {
        out.push_str(&rest[..brace]);
        let tail = &rest[brace..];
        for name in PLACEHOLDERS {
            if let Some(after) = tail.strip_prefix(name) {
                out.push_str(&replacement(name)?);
                rest = after;
                continue 'scan;
            }
        }
        // Not a known placeholder: emit the brace and keep scanning after it.
        out.push('{');
        rest = &tail[1..];
    }
    out.push_str(rest);
    Ok(out)
}

fn expand_shell_placeholders(template: &str, ctx: &PlaceholderContext) -> Result<String, String> {
    expand_placeholders(template, |name| {
        match name {
        "{paths_nul}" => Err(
            "placeholder {paths_nul} cannot be represented in a shell command; use {paths} or an argv list"
                .to_string(),
        ),
        "{paths}" => Ok(ctx
            .paths
            .iter()
            .map(|path| shell_quote(&path.to_string_lossy()))
            .collect::<Vec<_>>()
            .join(" ")),
        "{raw_path}" => Ok(ctx.path.to_string_lossy().into_owned()),
        "{path}" => Ok(shell_quote(&ctx.path.to_string_lossy())),
        "{filename}" => Ok(shell_quote(&ctx.filename())),
        "{dir}" => Ok(shell_quote(&ctx.dir())),
        "{output}" => Ok(shell_quote(ctx.require_output()?)),
        "{width}" | "{height}" => {
            let (width, height) = ctx.require_dimensions()?;
            Ok(if name == "{width}" {
                width.to_string()
            } else {
                height.to_string()
            })
        }
        _ => Ok(name.to_string()),
    }
    })
}

fn expand_argv_placeholders(
    args: &[String],
    ctx: &PlaceholderContext,
) -> Result<Vec<String>, String> {
    let mut out = Vec::with_capacity(args.len());
    for arg in args {
        if arg == "{paths}" || arg == "{paths_nul}" {
            out.extend(
                ctx.paths
                    .iter()
                    .map(|path| path.to_string_lossy().into_owned()),
            );
            continue;
        }
        if arg.contains("{paths}") || arg.contains("{paths_nul}") {
            return Err(
                "placeholder {paths}/{paths_nul} must be a whole argv argument".to_string(),
            );
        }
        let raw_path = ctx.path.to_string_lossy().into_owned();
        let value = expand_placeholders(arg, |name| match name {
            "{paths_nul}" | "{paths}" => {
                Err("placeholder {paths}/{paths_nul} must be a whole argv argument".to_string())
            }
            "{raw_path}" | "{path}" => Ok(raw_path.clone()),
            "{filename}" => Ok(ctx.filename()),
            "{dir}" => Ok(ctx.dir()),
            "{output}" => Ok(ctx.require_output()?.to_string()),
            "{width}" | "{height}" => {
                let (width, height) = ctx.require_dimensions()?;
                Ok(if name == "{width}" {
                    width.to_string()
                } else {
                    height.to_string()
                })
            }
            _ => Ok(name.to_string()),
        })?;
        out.push(value);
    }
    Ok(out)
}

/// Expand a shell command template. `{path}`, `{filename}`, `{dir}` and
/// `{output}` are shell-quoted; `{raw_path}`, `{width}`, `{height}` are raw.
pub fn expand_shell_template(template: &str, ctx: &PlaceholderContext) -> Result<String, String> {
    expand_shell_placeholders(template, ctx)
}

/// Expand an argv command template (no shell quoting).
pub fn expand_argv_template(
    args: &[String],
    ctx: &PlaceholderContext,
) -> Result<Vec<String>, String> {
    expand_argv_placeholders(args, ctx)
}

fn build_context(path: &Path, focused_output: Option<&str>) -> Result<PlaceholderContext, String> {
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if !canonical.is_file() {
        return Err(format!(
            "wallpaper image is not a readable file: {}",
            path.display()
        ));
    }
    let dimensions = decode::image_dimensions(&canonical);
    Ok(PlaceholderContext {
        paths: vec![canonical.clone()],
        path: canonical,
        output: focused_output
            .filter(|value| !value.is_empty())
            .map(str::to_string),
        dimensions: dimensions.as_ref().ok().copied(),
        dimension_error: dimensions.err(),
    })
}

/// Build a placeholder context for several marked paths. The first path drives
/// `{path}`/`{filename}`/`{dir}`/`{width}`/`{height}`; `{paths}` expands to all.
fn build_context_paths(
    paths: &[PathBuf],
    focused_output: Option<&str>,
) -> Result<PlaceholderContext, String> {
    let Some(first) = paths.first() else {
        return Err("no paths to expand placeholders".to_string());
    };
    let mut canonical_paths = Vec::with_capacity(paths.len());
    for path in paths {
        canonical_paths.push(fs::canonicalize(path).unwrap_or_else(|_| path.clone()));
    }
    let first_canonical = &canonical_paths[0];
    if !first_canonical.is_file() {
        return Err(format!(
            "wallpaper image is not a readable file: {}",
            first.display()
        ));
    }
    let dimensions = decode::image_dimensions(first_canonical);
    Ok(PlaceholderContext {
        path: first_canonical.clone(),
        paths: canonical_paths,
        output: focused_output
            .filter(|value| !value.is_empty())
            .map(str::to_string),
        dimensions: dimensions.as_ref().ok().copied(),
        dimension_error: dimensions.err(),
    })
}

/// Run a custom action template for a selected image without consuming it as
/// a wallpaper config change. Used by images-mode custom action slots.
pub fn run_custom_action(
    template: &CommandTemplate,
    path: &Path,
    focused_output: Option<&str>,
) -> Result<(), String> {
    run_custom_action_paths(
        template,
        std::slice::from_ref(&path.to_path_buf()),
        focused_output,
    )
}

/// Run a custom action template for one or more marked images. With marks,
/// `{paths}`/`{paths_nul}` expand to every path in row order.
pub fn run_custom_action_paths(
    template: &CommandTemplate,
    paths: &[PathBuf],
    focused_output: Option<&str>,
) -> Result<(), String> {
    let ctx = build_context_paths(paths, focused_output)?;
    run_custom(template, &ctx)
}

/// Run the configured wallpaper action on a detached worker thread so the UI
/// thread is never blocked (used by slideshow). The thread runs the same
/// apply path; done receives Ok(path) when the action completed or
/// Err(message) when it failed.
pub fn spawn_apply(
    config: WallpaperConfig,
    path: PathBuf,
    focused_output: Option<String>,
    done: std::sync::mpsc::Sender<Result<PathBuf, String>>,
) -> Result<(), String> {
    std::thread::Builder::new()
        .name("foto-slideshow".to_string())
        .spawn(move || {
            let outcome = apply(&config, &path, focused_output.as_deref()).map(|()| path);
            let _ = done.send(outcome);
        })
        .map(|_| ())
        .map_err(|err| format!("cannot start slideshow worker: {err}"))
}

/// Apply the configured wallpaper action to `path`.
///
/// `focused_output` is the name of the focused Wayland output reported by the
/// UI; `[wallpaper] output` overrides it when set.
pub fn apply(
    config: &WallpaperConfig,
    path: &Path,
    focused_output: Option<&str>,
) -> Result<(), String> {
    let ctx = build_context(path, config.output.as_deref().or(focused_output))?;

    if let Some(command) = &config.command {
        return run_custom(command, &ctx);
    }
    let backend = match config.backend {
        WallpaperBackend::Auto => detect_auto()?,
        other => other,
    };
    match backend {
        WallpaperBackend::Awww | WallpaperBackend::Swww => {
            let preferred: &[&str] = if backend == WallpaperBackend::Awww {
                &["awww", "swww"]
            } else {
                &["swww", "awww"]
            };
            let binary = resolve_binary(preferred)
                .map_err(|err| format!("wallpaper backend '{}': {err}", backend.as_str()))?;
            run_checked(&binary.to_string_lossy(), &awww_args(config, &ctx.path))
        }
        WallpaperBackend::Swaybg => {
            let binary = resolve_binary(&["swaybg"])
                .map_err(|err| format!("wallpaper backend 'swaybg': {err}"))?;
            let args = swaybg_args(config, &ctx);
            spawn_and_replace(
                &binary,
                &args,
                "swaybg",
                ctx.output.as_deref(),
                config.wait_ms,
            )
        }
        WallpaperBackend::Wally => {
            let binary = resolve_binary(&["wally"])
                .map_err(|err| format!("wallpaper backend 'wally': {err}"))?;
            let args = wally_args(config, &ctx);
            spawn_and_replace(
                &binary,
                &args,
                "wally",
                ctx.output.as_deref(),
                config.wait_ms,
            )
        }
        WallpaperBackend::Hyprpaper => {
            let binary = resolve_binary(&["hyprctl"]).map_err(|err| {
                format!("wallpaper backend 'hyprpaper': {err} (hyprctl is required)")
            })?;
            apply_hyprpaper(&binary, config, &ctx)
        }
        WallpaperBackend::Wbg => {
            let binary = resolve_binary(&["wbg"])
                .map_err(|err| format!("wallpaper backend 'wbg': {err}"))?;
            let args = wbg_args(config, &ctx)?;
            spawn_and_replace(&binary, &args, "wbg", ctx.output.as_deref(), config.wait_ms)
        }
        WallpaperBackend::Mpvpaper => {
            let binary = resolve_binary(&["mpvpaper"])
                .map_err(|err| format!("wallpaper backend 'mpvpaper': {err}"))?;
            let args = mpvpaper_args(config, &ctx)?;
            spawn_and_replace(
                &binary,
                &args,
                "mpvpaper",
                ctx.output.as_deref(),
                config.wait_ms,
            )
        }
        WallpaperBackend::Auto => unreachable!("auto was resolved above"),
        WallpaperBackend::Custom => Err(
            "wallpaper backend is 'custom' but no [wallpaper] command is configured".to_string(),
        ),
    }
}

fn detect_auto() -> Result<WallpaperBackend, String> {
    let processes = scan_processes();
    let mut names = Vec::new();
    for process in &processes {
        names.extend(program_identity(process).into_iter().map(str::to_string));
    }
    let sockets = find_daemon_sockets();
    detect_backend(&names, &sockets).ok_or_else(|| {
        "no supported wallpaper daemon detected (looked for awww/swww-daemon, hyprpaper, wally, swaybg, wbg, mpvpaper); set [wallpaper] backend explicitly or configure [wallpaper] command".to_string()
    })
}

/// Detect a backend from process names and socket names in priority order.
pub fn detect_backend(process_names: &[String], sockets: &[String]) -> Option<WallpaperBackend> {
    let has_process = |wanted: &str| {
        process_names
            .iter()
            .any(|name| name == wanted || basename(name) == wanted)
    };
    let has_socket = |needle: &str| {
        sockets.iter().any(|socket| {
            let lower = socket.to_ascii_lowercase();
            lower.contains(needle)
        })
    };
    if has_process("awww-daemon") || has_socket("awww") {
        return Some(WallpaperBackend::Awww);
    }
    if has_process("swww-daemon") || has_socket("swww") {
        return Some(WallpaperBackend::Swww);
    }
    if has_process("hyprpaper") {
        return Some(WallpaperBackend::Hyprpaper);
    }
    if has_process("wally") {
        return Some(WallpaperBackend::Wally);
    }
    if has_process("swaybg") {
        return Some(WallpaperBackend::Swaybg);
    }
    if has_process("wbg") {
        return Some(WallpaperBackend::Wbg);
    }
    if has_process("mpvpaper") {
        return Some(WallpaperBackend::Mpvpaper);
    }
    None
}

fn basename(value: &str) -> &str {
    value.rsplit('/').next().unwrap_or(value)
}

fn find_daemon_sockets() -> Vec<String> {
    // Only inspect the session runtime directory. Socket names under shared
    // world-writable locations like /tmp can be planted by other users and
    // must never influence backend auto-detection.
    let mut roots = Vec::new();
    if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") {
        let runtime = PathBuf::from(runtime);
        if runtime.is_absolute() {
            roots.push(runtime);
        }
    }
    let mut found = Vec::new();
    for root in roots {
        // Refuse a symlinked runtime dir (or one whose canonical path changed
        // identity) so the scan cannot be redirected.
        if let Ok(meta) = fs::symlink_metadata(&root) {
            if !meta.is_dir() {
                continue;
            }
        } else {
            continue;
        }
        let Ok(read) = fs::read_dir(&root) else {
            continue;
        };
        for entry in read.filter_map(Result::ok) {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.contains("awww") && !name.contains("swww") {
                continue;
            }
            let path = entry.path();
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_dir() {
                if let Ok(inner) = fs::read_dir(&path) {
                    for child in inner.filter_map(Result::ok) {
                        // Only real Unix sockets count; plain files or
                        // symlinks with a matching name are ignored.
                        let is_socket = child
                            .file_type()
                            .map(|kind| kind.is_socket())
                            .unwrap_or(false);
                        if is_socket {
                            found.push(child.file_name().to_string_lossy().into_owned());
                        }
                    }
                }
            } else if file_type.is_socket() {
                found.push(name);
            }
        }
    }
    found
}

#[derive(Debug, Clone)]
struct ProcInfo {
    pid: u32,
    comm: String,
    argv: Vec<String>,
    wayland_display: Option<String>,
    runtime_dir: Option<String>,
}

fn read_proc(pid: u32) -> Option<ProcInfo> {
    let comm = fs::read_to_string(format!("/proc/{pid}/comm"))
        .ok()?
        .trim()
        .to_string();
    let raw = fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    if raw.is_empty() {
        return None;
    }
    let argv: Vec<String> = raw
        .split(|byte| *byte == 0)
        .filter(|part| !part.is_empty())
        .map(|part| String::from_utf8_lossy(part).into_owned())
        .collect();
    let env_raw = fs::read(format!("/proc/{pid}/environ")).unwrap_or_default();
    let mut wayland_display = None;
    let mut runtime_dir = None;
    for item in env_raw.split(|byte| *byte == 0) {
        let item = String::from_utf8_lossy(item);
        if let Some(value) = item.strip_prefix("WAYLAND_DISPLAY=") {
            wayland_display = Some(value.to_string());
        } else if let Some(value) = item.strip_prefix("XDG_RUNTIME_DIR=") {
            runtime_dir = Some(value.to_string());
        }
    }
    Some(ProcInfo {
        pid,
        comm,
        argv,
        wayland_display,
        runtime_dir,
    })
}

fn scan_processes() -> Vec<ProcInfo> {
    let Ok(read) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    read.filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().to_string_lossy().parse::<u32>().ok())
        .filter_map(read_proc)
        .collect()
}

fn current_session() -> (Option<String>, Option<String>) {
    let display = std::env::var("WAYLAND_DISPLAY")
        .ok()
        .filter(|value| !value.is_empty());
    let runtime = std::env::var("XDG_RUNTIME_DIR")
        .ok()
        .filter(|value| !value.is_empty());
    (display, runtime)
}

fn same_session(process: &ProcInfo, display: Option<&str>, runtime: Option<&str>) -> bool {
    if let Some(display) = display {
        if process.wayland_display.as_deref() != Some(display) {
            return false;
        }
    }
    if let (Some(runtime), Some(old_runtime)) = (runtime, process.runtime_dir.as_deref()) {
        if runtime != old_runtime {
            return false;
        }
    }
    true
}

/// Names that identify the program a process is actually running: the kernel
/// `comm`, the executable basename in `argv[0]`, and the script basename for
/// `sh`/`bash` interpreter invocations such as `/bin/sh /tmp/fakebin/swaybg`.
/// Arguments like `man swaybg` or `ssh host wbg` are excluded, so both auto
/// detection and spawn-and-replace ignore unrelated processes that merely
/// mention a wallpaper tool in their command line.
fn program_identity(process: &ProcInfo) -> Vec<&str> {
    let executable = process.argv.first().map(|arg| basename(arg));
    let is_shell =
        matches!(process.comm.as_str(), "sh" | "bash") || matches!(executable, Some("sh" | "bash"));
    let mut names = vec![process.comm.as_str()];
    if let Some(executable) = executable {
        names.push(executable);
    }
    if is_shell {
        if let Some(script) = process.argv.get(1) {
            names.push(basename(script));
        }
    }
    names
}

/// True when `process` is an instance of `program` rather than an unrelated
/// process that merely mentions it in its arguments.
fn process_is_program(process: &ProcInfo, program: &str) -> bool {
    program_identity(process).contains(&program)
}

fn parse_output_args(argv: &[String]) -> Option<Vec<String>> {
    let mut index = 0usize;
    while index < argv.len() {
        let arg = &argv[index];
        let value = if arg == "-o" || arg == "--output" {
            let next = argv.get(index + 1)?;
            Some(next.clone())
        } else if let Some(rest) = arg.strip_prefix("--output=") {
            Some(rest.to_string())
        } else if arg.starts_with("-o") && arg.len() > 2 {
            Some(arg[2..].to_string())
        } else {
            None
        };
        if let Some(value) = value {
            return Some(
                value
                    .split(',')
                    .map(|part| part.trim().to_string())
                    .filter(|part| !part.is_empty())
                    .collect(),
            );
        }
        index += 1;
    }
    None
}

fn process_matches_output(program: &str, argv: &[String], target_output: Option<&str>) -> bool {
    let Some(target) = target_output else {
        return true;
    };
    if program == "mpvpaper" {
        return argv
            .iter()
            .any(|arg| arg == "all" || arg.split(',').any(|part| part.trim() == target));
    }
    match parse_output_args(argv) {
        None => true,
        Some(outputs) => outputs
            .iter()
            .any(|output| output == "all" || output == target),
    }
}

fn pid_alive(pid: u32) -> bool {
    // SAFETY: kill(pid, 0) performs only an existence/permission check.
    let result = unsafe { libc::kill(pid as i32, 0) };
    if result == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

fn wait_for_exit(pids: &[u32], timeout: Duration) {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if pids.iter().all(|pid| !pid_alive(*pid)) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Send SIGTERM to older matching processes we spawned in the current Wayland
/// session.
///
/// Only processes that head their own session/process group are targets:
/// `spawn_detached` starts every wallpaper daemon with `setsid()`, so its
/// PID is the session leader (PID == PGID == SID in /proc/<pid>/stat). A
/// user's manually started wallpaper daemon (or a shell script that merely
/// names the program) is left alone. Matching also requires the program
/// identity, target output, and Wayland session checks, and the child we just
/// spawned is excluded by PID.
fn terminate_matching(
    program: &str,
    target_output: Option<&str>,
    exclude_pid: Option<u32>,
) -> Vec<u32> {
    let (display, runtime) = current_session();
    let self_pid = std::process::id();
    let mut killed = Vec::new();
    for process in scan_processes() {
        if process.pid == self_pid || Some(process.pid) == exclude_pid {
            continue;
        }
        if !same_session(&process, display.as_deref(), runtime.as_deref())
            || !process_is_program(&process, program)
            || !process_matches_output(program, &process.argv, target_output)
        {
            continue;
        }
        if !is_own_session_leader(process.pid) {
            continue;
        }
        // SAFETY: SIGTERM is sent only to a process that matched the target
        // program, output, Wayland session, and session-leader checks above.
        if unsafe { libc::kill(process.pid as i32, libc::SIGTERM) } == 0 {
            killed.push(process.pid);
        }
    }
    killed
}

/// True when `pid` is a session leader whose process group it also heads
/// (PID == PGID == SID). `spawn_detached` gives every child its own session
/// via `setsid()`, so this identifies daemons started by foto itself.
fn is_own_session_leader(pid: u32) -> bool {
    let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat")) else {
        return false;
    };
    // /proc/<pid>/stat: "pid (comm) state ppid pgrp session ..."; the comm can
    // contain spaces/parentheses, so skip past the final ')'.
    let Some(rest) = stat.rsplit_once(')').map(|(_, rest)| rest) else {
        return false;
    };
    let fields: Vec<&str> = rest.split_whitespace().collect();
    // fields[0] is state, [1] ppid, [2] pgrp, [3] session.
    let Some(pgrp) = fields.get(2).and_then(|v| v.parse::<u32>().ok()) else {
        return false;
    };
    let Some(session) = fields.get(3).and_then(|v| v.parse::<u32>().ok()) else {
        return false;
    };
    pgrp == pid && session == pid
}

fn spawn_and_replace(
    binary: &Path,
    args: &[String],
    program: &str,
    target_output: Option<&str>,
    wait_ms: u64,
) -> Result<(), String> {
    let new_pid = spawn_detached(binary, args)?;
    if wait_ms > 0 {
        std::thread::sleep(Duration::from_millis(wait_ms));
    }
    let old = terminate_matching(program, target_output, Some(new_pid));
    if !old.is_empty() {
        // Give the old instances a brief grace period to exit so the
        // replacement does not leave duplicate processes behind.
        wait_for_exit(&old, Duration::from_millis(400));
    }
    Ok(())
}

fn spawn_detached(program: &Path, args: &[String]) -> Result<u32, String> {
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: setsid is async-signal-safe and the closure performs no allocation.
    unsafe {
        command.pre_exec(|| {
            let _ = libc::setsid();
            Ok(())
        });
    }
    let child = command
        .spawn()
        .map_err(|err| format!("cannot start '{}': {err}", program.display()))?;
    let pid = child.id();
    // Dropping the handle leaves the detached child running in its own session.
    drop(child);
    Ok(pid)
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path)
        .map(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

/// Resolve a binary in `PATH` to its validated absolute path. Callers spawn the
/// returned absolute path, so the executable validated here is exactly the one
/// executed (no re-resolution by name at spawn time).
fn find_executable_in_path(candidates: &[&str]) -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("PATH") {
        for candidate in candidates {
            for dir in std::env::split_paths(&path) {
                // Empty PATH entries mean the current directory; skipping them
                // keeps bare names from resolving against cwd.
                if dir.as_os_str().is_empty() || !dir.is_absolute() {
                    continue;
                }
                let candidate_path = dir.join(candidate);
                if is_executable(&candidate_path) {
                    if let Ok(canonical) = fs::canonicalize(&candidate_path) {
                        if is_executable(&canonical) {
                            return Some(canonical);
                        }
                    }
                }
            }
        }
    }
    None
}

fn resolve_binary(candidates: &[&str]) -> Result<PathBuf, String> {
    if let Some(path) = find_executable_in_path(candidates) {
        return Ok(path);
    }
    Err(format!(
        "no executable found in PATH (tried: {})",
        candidates.join(", ")
    ))
}

fn run_checked(program: &str, args: &[String]) -> Result<(), String> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("cannot run '{program}': {err}"))?;
    let captured = util::capture_child_bounded(&mut child, CHECKED_OUTPUT_LIMIT)
        .map_err(|err| format!("cannot run '{program}': {err}"))?;
    if captured.overflow {
        return Err(format!(
            "'{program}' output exceeded the {CHECKED_OUTPUT_LIMIT} byte limit"
        ));
    }
    if captured.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&captured.stderr).trim().to_string();
    let stdout = String::from_utf8_lossy(&captured.stdout).trim().to_string();
    let detail = if !stderr.is_empty() { stderr } else { stdout };
    if detail.is_empty() {
        Err(format!("'{program}' failed with {}", captured.status))
    } else {
        Err(format!(
            "'{program}' failed with {}: {detail}",
            captured.status
        ))
    }
}

fn run_custom(template: &CommandTemplate, ctx: &PlaceholderContext) -> Result<(), String> {
    match template {
        CommandTemplate::Shell(template) => {
            let expanded = expand_shell_template(template, ctx)?;
            spawn_detached(Path::new("sh"), &["-c".to_string(), expanded]).map(|_| ())
        }
        CommandTemplate::Args(args) => {
            let expanded = expand_argv_template(args, ctx)?;
            let Some((program, rest)) = expanded.split_first() else {
                return Err("wallpaper.command argv must not be empty".to_string());
            };
            spawn_detached(Path::new(program), rest).map(|_| ())
        }
    }
}

fn push_option(args: &mut Vec<String>, flag: &str, value: Option<&str>) {
    if let Some(value) = value {
        args.push(flag.to_string());
        args.push(value.to_string());
    }
}

fn awww_args(config: &WallpaperConfig, path: &Path) -> Vec<String> {
    let mut args = vec!["img".to_string()];
    push_option(
        &mut args,
        "--transition-type",
        config.transition_type.as_deref(),
    );
    if let Some(step) = config.transition_step {
        args.push("--transition-step".to_string());
        args.push(step.to_string());
    }
    if let Some(fps) = config.transition_fps {
        args.push("--transition-fps".to_string());
        args.push(fps.to_string());
    }
    if let Some(duration) = config.transition_duration {
        args.push("--transition-duration".to_string());
        args.push(duration.to_string());
    }
    push_option(
        &mut args,
        "--transition-bezier",
        config.transition_bezier.as_deref(),
    );
    push_option(&mut args, "--resize-mode", config.resize_mode.as_deref());
    if !config.outputs.is_empty() {
        args.push("--outputs".to_string());
        args.push(config.outputs.join(","));
    }
    args.push(path.to_string_lossy().into_owned());
    args
}

/// Position of `-o OUTPUT` relative to the image and mode options.
#[derive(Debug, Clone, Copy)]
enum OutputOrder {
    /// swaybg accepts the image/mode options first: `-i PATH -m MODE -o OUTPUT`.
    AfterMode,
    /// wally requires the output selector first: `-o OUTPUT -i PATH -m MODE`.
    BeforeImage,
}

/// Build the shared command line for swaybg-compatible single-binary setters:
/// `[-o OUTPUT] -i PATH -m MODE [-<color_flag> COLOR]`.
fn swaybg_style_args(
    config: &WallpaperConfig,
    ctx: &PlaceholderContext,
    color_flag: &str,
    output_order: OutputOrder,
) -> Vec<String> {
    let output = ctx.output.as_deref();
    let mut args = Vec::new();
    if matches!(output_order, OutputOrder::BeforeImage) {
        push_option(&mut args, "-o", output);
    }
    args.push("-i".to_string());
    args.push(ctx.path.to_string_lossy().into_owned());
    args.push("-m".to_string());
    args.push(config.mode.clone());
    if matches!(output_order, OutputOrder::AfterMode) {
        push_option(&mut args, "-o", output);
    }
    push_option(&mut args, color_flag, config.color.as_deref());
    args
}

fn swaybg_args(config: &WallpaperConfig, ctx: &PlaceholderContext) -> Vec<String> {
    swaybg_style_args(config, ctx, "-c", OutputOrder::AfterMode)
}

fn wally_args(config: &WallpaperConfig, ctx: &PlaceholderContext) -> Vec<String> {
    // wally is a swaybg-compatible single-binary Wayland wallpaper setter:
    //   wally [-o OUTPUT] -i PATH -m MODE [-b COLOR]
    // Like swaybg it stays alive while the image is shown and is replaced by
    // the generic spawn-and-replace path (SIGTERM to older matching instances).
    // In wally, -c replaces the image with a solid colour; -b is the
    // padding/background colour for fit/center modes, so map config.color
    // to -b to keep the wallpaper image.
    swaybg_style_args(config, ctx, "-b", OutputOrder::BeforeImage)
}

fn wbg_args(config: &WallpaperConfig, ctx: &PlaceholderContext) -> Result<Vec<String>, String> {
    let mut args = Vec::new();
    if let Some(output) = &ctx.output {
        args.push("-o".to_string());
        args.push(output.clone());
    }
    args.extend(expand_argv_template(&config.wbg_args, ctx)?);
    args.push(ctx.path.to_string_lossy().into_owned());
    Ok(args)
}

fn mpvpaper_args(
    config: &WallpaperConfig,
    ctx: &PlaceholderContext,
) -> Result<Vec<String>, String> {
    let mut args = expand_argv_template(&config.mpvpaper_args, ctx)?;
    args.push(ctx.output.clone().unwrap_or_else(|| "all".to_string()));
    args.push(ctx.path.to_string_lossy().into_owned());
    Ok(args)
}

fn hyprpaper_reload_args(path: &str) -> Vec<String> {
    vec![
        "hyprpaper".to_string(),
        "reload".to_string(),
        format!(",{path}"),
    ]
}

fn hyprpaper_compat_args(path: &str, output: Option<&str>) -> (Vec<String>, Vec<String>) {
    let preload = vec![
        "hyprpaper".to_string(),
        "preload".to_string(),
        path.to_string(),
    ];
    let wallpaper = vec![
        "hyprpaper".to_string(),
        "wallpaper".to_string(),
        format!("{},{path}", output.unwrap_or("")),
    ];
    (preload, wallpaper)
}

fn hyprpaper_new_wallpaper_args(path: &str) -> Vec<String> {
    // hyprpaper >= 0.8 replaced the reload/preload/unload IPC with a single
    // "wallpaper <monitor>,<path> [fit_mode]" request. An empty monitor
    // applies to all outputs, matching the legacy global reload behaviour.
    vec![
        "hyprpaper".to_string(),
        "wallpaper".to_string(),
        format!(",{path}"),
    ]
}

fn save_hyprpaper_state(path: &str) -> std::path::PathBuf {
    let state_path = xdg::state_home().join("foto").join("hyprpaper-wallpaper");
    let _ = util::write_atomic_private(&state_path, path.as_bytes());
    state_path
}

fn apply_hyprpaper(
    hyprctl: &Path,
    config: &WallpaperConfig,
    ctx: &PlaceholderContext,
) -> Result<(), String> {
    let path = ctx.path.to_string_lossy().into_owned();
    match config.hyprpaper_mode {
        HyprpaperMode::Reload => {
            // Older hyprpaper: "reload ,<path>". hyprpaper >= 0.8 rejects that
            // request ("invalid hyprpaper request"), so retry with the new
            // wallpaper command before reporting an error.
            let hyprctl_text = hyprctl.to_string_lossy();
            if run_checked(&hyprctl_text, &hyprpaper_reload_args(&path)).is_ok() {
                return Ok(());
            }
            let modern = hyprpaper_new_wallpaper_args(&path);
            run_checked(&hyprctl_text, &modern).map_err(|modern_err| {
                format!(
                    "hyprpaper failed with both the legacy reload request and the hyprpaper >= 0.8 wallpaper request: {modern_err}"
                )
            })
        }
        HyprpaperMode::Compat => {
            let (preload, wallpaper) = hyprpaper_compat_args(&path, ctx.output.as_deref());
            let hyprctl_text = hyprctl.to_string_lossy();
            if run_checked(&hyprctl_text, &preload).is_err() {
                // hyprpaper >= 0.8 removed preload/unload; use its wallpaper
                // request directly and skip the legacy unload step.
                let modern = hyprpaper_new_wallpaper_args(&path);
                return match run_checked(&hyprctl_text, &modern) {
                    Ok(()) => {
                        save_hyprpaper_state(&path);
                        Ok(())
                    }
                    Err(modern_err) => Err(format!(
                        "hyprpaper failed with both legacy preload/wallpaper and the hyprpaper >= 0.8 wallpaper request: {modern_err}"
                    )),
                };
            }
            run_checked(&hyprctl_text, &wallpaper)?;
            let state_path = xdg::state_home().join("foto").join("hyprpaper-wallpaper");
            if let Ok(previous) = util::read_regular_text_bounded(&state_path, MAX_STATE_BYTES) {
                let previous = previous.trim();
                if !previous.is_empty() && previous != path {
                    let unload = vec![
                        "hyprpaper".to_string(),
                        "unload".to_string(),
                        previous.to_string(),
                    ];
                    let _ = run_checked(&hyprctl_text, &unload);
                }
            }
            save_hyprpaper_state(&path);
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context(path: &str, output: Option<&str>) -> PlaceholderContext {
        PlaceholderContext {
            path: PathBuf::from(path),
            paths: vec![PathBuf::from(path)],
            output: output.map(str::to_string),
            dimensions: Some((3840, 2160)),
            dimension_error: None,
        }
    }

    #[test]
    fn shell_and_argv_paths_placeholders_expand_marked_paths() {
        let mut ctx = context("/tmp/a b.png", None);
        ctx.paths = vec![PathBuf::from("/tmp/a b.png"), PathBuf::from("/tmp/c'd.png")];
        // Shell `{paths}` quotes every path and joins with spaces.
        let shell = expand_shell_template("prog {paths}", &ctx).unwrap();
        assert_eq!(shell, "prog '/tmp/a b.png' '/tmp/c'\\''d.png'");
        // Single path: `{paths}` equals `{path}`.
        let single = context("/tmp/a b.png", None);
        assert_eq!(
            expand_shell_template("prog {paths}", &single).unwrap(),
            expand_shell_template("prog {path}", &single).unwrap()
        );
        // `{paths_nul}` in a shell template is an error, command not run.
        let err = expand_shell_template("prog {paths_nul}", &ctx).unwrap_err();
        assert!(
            err.contains("placeholder {paths_nul} cannot be represented in a shell command"),
            "{err}"
        );
        // Argv whole-argument `{paths}` and `{paths_nul}` become one arg per path.
        for placeholder in ["{paths}", "{paths_nul}"] {
            let args = expand_argv_template(
                &[
                    "prog".to_string(),
                    placeholder.to_string(),
                    "--flag".to_string(),
                ],
                &ctx,
            )
            .unwrap();
            assert_eq!(args, vec!["prog", "/tmp/a b.png", "/tmp/c'd.png", "--flag"]);
        }
        // Embedded placeholders are rejected in argv form.
        for placeholder in ["x{paths}", "x{paths_nul}"] {
            let err = expand_argv_template(&["prog".to_string(), placeholder.to_string()], &ctx)
                .unwrap_err();
            assert!(err.contains("must be a whole argv argument"), "{err}");
        }
    }

    #[test]
    fn build_context_paths_validates_first_path_and_keeps_all_paths() {
        let root = crate::test_root().join(format!("foto-wallpaper-paths-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let first = root.join("one.png");
        let second = root.join("two.png");
        fs::write(&first, b"not really a png").unwrap();
        fs::write(&second, b"not really a png").unwrap();

        let err = build_context_paths(&[], Some("DP-1")).unwrap_err();
        assert_eq!(err, "no paths to expand placeholders");

        let ctx = build_context_paths(&[first.clone(), second.clone()], Some("DP-1")).unwrap();
        assert_eq!(ctx.path, fs::canonicalize(&first).unwrap());
        assert_eq!(ctx.paths.len(), 2);
        assert_eq!(ctx.paths[1], fs::canonicalize(&second).unwrap());
        assert_eq!(ctx.output.as_deref(), Some("DP-1"));

        let missing = root.join("missing.png");
        let err = build_context_paths(std::slice::from_ref(&missing), None).unwrap_err();
        assert!(
            err.contains("wallpaper image is not a readable file"),
            "{err}"
        );
        // Later paths are carried as-is when they cannot be canonicalized; only
        // the first path (which drives {path}/{width}/{height}) must be readable.
        let ctx = build_context_paths(&[first.clone(), missing.clone()], None).unwrap();
        assert_eq!(ctx.paths.len(), 2);
        assert_eq!(ctx.paths[0], fs::canonicalize(&first).unwrap());
        assert_eq!(ctx.paths[1], missing);

        // A non-file first path is rejected, but later non-files are only carried as paths.
        let dir = root.join("dir");
        fs::create_dir_all(&dir).unwrap();
        let err = build_context_paths(&[dir], None).unwrap_err();
        assert!(
            err.contains("wallpaper image is not a readable file"),
            "{err}"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn run_custom_action_paths_expands_argv_placeholder_to_every_path() {
        let root = crate::test_root().join(format!("foto-custom-paths-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let first = root.join("a b.png");
        let second = root.join("c.png");
        let log = root.join("args.log");
        fs::write(&first, b"x").unwrap();
        fs::write(&second, b"x").unwrap();
        let template = CommandTemplate::Args(vec![
            "sh".to_string(),
            "-c".to_string(),
            "shift; printf '%s\\n' \"$@\" > \"$0\"".to_string(),
            log.to_string_lossy().into_owned(),
            "sh".to_string(),
            "{paths_nul}".to_string(),
        ]);
        run_custom_action_paths(&template, &[first.clone(), second.clone()], None).unwrap();
        // run_custom spawns detached; wait briefly for the child to write.
        let mut text = String::new();
        for _ in 0..200 {
            if let Ok(read) = fs::read_to_string(&log) {
                if read.lines().count() >= 2 {
                    text = read;
                    break;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines,
            vec![
                fs::canonicalize(&first).unwrap().to_string_lossy().as_ref(),
                fs::canonicalize(&second)
                    .unwrap()
                    .to_string_lossy()
                    .as_ref(),
            ]
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn shell_expansion_never_rescans_substituted_values() {
        // Security regression (HIGH-1): a marked file name that contains
        // placeholder syntax must stay inside its shell quotes and must not be
        // re-expanded into the raw path. Previously `{paths}` expanded first
        // and a later `{raw_path}` pass replaced the text inside the quoted
        // expansion, allowing shell injection from an attacker-controlled name.
        let mut ctx = context("/tmp/ok.png", None);
        ctx.paths = vec![
            PathBuf::from("/tmp/evil{raw_path}'; touch /tmp/pwned; '").with_extension("png"),
            PathBuf::from("/tmp/second.png"),
        ];
        let expanded = expand_shell_template("prog {paths}", &ctx).unwrap();
        // `{raw_path}` is preserved literally inside the single quotes (not
        // re-expanded to ctx.path), and the embedded quote is escaped, so the
        // whole file name stays one harmless shell word.
        assert_eq!(
            expanded,
            "prog '/tmp/evil{raw_path}'\\''; touch /tmp/pwned; '\\''.png' /tmp/second.png"
        );
        assert!(!expanded.contains("/tmp/ok.png"), "{expanded}");

        // A raw file name containing `{path}` must stay raw and not be
        // re-quoted/rescanned either.
        let mut ctx = context("/tmp/a{path}.png", None);
        ctx.paths = vec![PathBuf::from("/tmp/a{path}.png")];
        let expanded = expand_shell_template("prog {raw_path}", &ctx).unwrap();
        assert_eq!(expanded, "prog /tmp/a{path}.png");

        // Unknown braces are preserved verbatim.
        let ctx = context("/tmp/a.png", None);
        assert_eq!(
            expand_shell_template("prog {unknown} {path}", &ctx).unwrap(),
            "prog {unknown} /tmp/a.png"
        );
    }

    #[test]
    fn shell_quote_escapes_special_characters() {
        assert_eq!(shell_quote("plain-1_2.png"), "plain-1_2.png");
        assert_eq!(shell_quote("a b"), "'a b'");
        assert_eq!(shell_quote("pic's.png"), "'pic'\\''s.png'");
        assert_eq!(shell_quote(""), "''");
    }

    #[test]
    fn shell_template_quotes_paths_and_expands_all_placeholders() {
        let ctx = context("/tmp/my dir/pic's.png", Some("DP-1"));
        let expanded = expand_shell_template(
            "foo {path} {raw_path} {filename} {dir} {output} {width} {height}",
            &ctx,
        )
        .unwrap();
        assert_eq!(
            expanded,
            "foo '/tmp/my dir/pic'\\''s.png' /tmp/my dir/pic's.png 'pic'\\''s.png' '/tmp/my dir' DP-1 3840 2160"
        );
    }

    #[test]
    fn missing_output_or_dimensions_are_clear_errors() {
        let mut ctx = context("/tmp/a.png", None);
        let err = expand_shell_template("wall {output}", &ctx).unwrap_err();
        assert!(err.contains("focused Wayland output"), "{err}");
        ctx.output = Some("DP-1".to_string());
        ctx.dimensions = None;
        ctx.dimension_error = Some("header unreadable".to_string());
        let err = expand_shell_template("wall {width}x{height}", &ctx).unwrap_err();
        assert!(err.contains("readable image dimensions"), "{err}");
        assert!(err.contains("header unreadable"), "{err}");
        let err = expand_argv_template(&["prog".to_string(), "{width}".to_string()], &ctx);
        assert!(err.is_err());
        ctx.output = None;
        let err = expand_argv_template(&["prog".to_string(), "{output}".to_string()], &ctx);
        assert!(err.is_err());
    }

    #[test]
    fn argv_template_preserves_spaces_without_shell_quoting() {
        let ctx = context("/tmp/my dir/pic's.png", Some("DP-1"));
        let args = expand_argv_template(
            &[
                "prog".to_string(),
                "{path}".to_string(),
                "{raw_path}".to_string(),
                "{filename}".to_string(),
                "{dir}".to_string(),
                "{output}".to_string(),
                "{width}:{height}".to_string(),
            ],
            &ctx,
        )
        .unwrap();
        assert_eq!(
            args,
            vec![
                "prog",
                "/tmp/my dir/pic's.png",
                "/tmp/my dir/pic's.png",
                "pic's.png",
                "/tmp/my dir",
                "DP-1",
                "3840:2160",
            ]
        );
    }

    #[test]
    fn awww_args_map_every_configured_option() {
        let config = WallpaperConfig {
            transition_type: Some("grow".to_string()),
            transition_step: Some(90),
            transition_fps: Some(60),
            transition_duration: Some(0.5),
            transition_bezier: Some(".43,1.19,1,.4".to_string()),
            resize_mode: Some("crop".to_string()),
            outputs: vec!["DP-1".to_string(), "HDMI-A-1".to_string()],
            ..WallpaperConfig::default()
        };
        let args = awww_args(&config, Path::new("/tmp/wall.png"));
        assert_eq!(
            args,
            vec![
                "img",
                "--transition-type",
                "grow",
                "--transition-step",
                "90",
                "--transition-fps",
                "60",
                "--transition-duration",
                "0.5",
                "--transition-bezier",
                ".43,1.19,1,.4",
                "--resize-mode",
                "crop",
                "--outputs",
                "DP-1,HDMI-A-1",
                "/tmp/wall.png",
            ]
        );
        // With no options, only the image path is passed.
        let minimal = awww_args(&WallpaperConfig::default(), Path::new("/tmp/wall.png"));
        assert_eq!(minimal, vec!["img", "/tmp/wall.png"]);
    }

    #[test]
    fn swaybg_wbg_and_mpvpaper_args_include_output_and_options() {
        let ctx = context("/tmp/my wall.png", Some("DP-1"));
        let config = WallpaperConfig {
            mode: "fit".to_string(),
            color: Some("112233".to_string()),
            wbg_args: vec!["--foo".to_string(), "{output}".to_string()],
            mpvpaper_args: vec!["-o".to_string(), "fps=30".to_string()],
            ..WallpaperConfig::default()
        };
        assert_eq!(
            swaybg_args(&config, &ctx),
            vec![
                "-i",
                "/tmp/my wall.png",
                "-m",
                "fit",
                "-o",
                "DP-1",
                "-c",
                "112233",
            ]
        );
        assert_eq!(
            wally_args(&config, &ctx),
            vec![
                "-o",
                "DP-1",
                "-i",
                "/tmp/my wall.png",
                "-m",
                "fit",
                "-b",
                "112233",
            ]
        );
        assert_eq!(
            wbg_args(&config, &ctx).unwrap(),
            vec!["-o", "DP-1", "--foo", "DP-1", "/tmp/my wall.png"]
        );
        assert_eq!(
            mpvpaper_args(&config, &ctx).unwrap(),
            vec!["-o", "fps=30", "DP-1", "/tmp/my wall.png"]
        );
        // With no focused output, wally/mpvpaper omit output targeting.
        let no_output = context("/tmp/w.png", None);
        assert_eq!(
            wally_args(&config, &no_output),
            vec!["-i", "/tmp/w.png", "-m", "fit", "-b", "112233"]
        );
        assert_eq!(
            mpvpaper_args(&config, &no_output).unwrap(),
            vec!["-o", "fps=30", "all", "/tmp/w.png"]
        );
        let wbg_no_output = WallpaperConfig::default();
        assert_eq!(
            wbg_args(&wbg_no_output, &no_output).unwrap(),
            vec!["/tmp/w.png"]
        );
        // Without an output or colour, both setters share the same minimal
        // `-i PATH -m MODE` shape.
        let minimal = WallpaperConfig::default();
        assert_eq!(
            swaybg_args(&minimal, &no_output),
            vec!["-i", "/tmp/w.png", "-m", "fill"]
        );
        assert_eq!(
            wally_args(&minimal, &no_output),
            vec!["-i", "/tmp/w.png", "-m", "fill"]
        );
    }

    #[test]
    fn hyprpaper_reload_and_compat_args() {
        assert_eq!(
            hyprpaper_reload_args("/tmp/w.png"),
            vec!["hyprpaper", "reload", ",/tmp/w.png"]
        );
        let (preload, wallpaper) = hyprpaper_compat_args("/tmp/w.png", Some("DP-1"));
        assert_eq!(preload, vec!["hyprpaper", "preload", "/tmp/w.png"]);
        assert_eq!(wallpaper, vec!["hyprpaper", "wallpaper", "DP-1,/tmp/w.png"]);
        let (_, all_outputs) = hyprpaper_compat_args("/tmp/w.png", None);
        assert_eq!(all_outputs, vec!["hyprpaper", "wallpaper", ",/tmp/w.png"]);
    }

    #[test]
    fn detection_prefers_prd_priority_order() {
        let owned = |items: &[&str]| {
            items
                .iter()
                .map(|item| (*item).to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            detect_backend(&owned(&["awww-daemon", "swaybg"]), &[]),
            Some(WallpaperBackend::Awww)
        );
        assert_eq!(
            detect_backend(&owned(&["swww-daemon"]), &[]),
            Some(WallpaperBackend::Swww)
        );
        assert_eq!(
            detect_backend(&owned(&["hyprpaper", "swaybg"]), &[]),
            Some(WallpaperBackend::Hyprpaper)
        );
        assert_eq!(
            detect_backend(&owned(&["wally", "swaybg"]), &[]),
            Some(WallpaperBackend::Wally)
        );
        assert_eq!(
            detect_backend(&owned(&["hyprpaper", "wally"]), &[]),
            Some(WallpaperBackend::Hyprpaper)
        );
        assert_eq!(
            detect_backend(&owned(&["swaybg", "wbg"]), &[]),
            Some(WallpaperBackend::Swaybg)
        );
        assert_eq!(
            detect_backend(&owned(&["wbg", "mpvpaper"]), &[]),
            Some(WallpaperBackend::Wbg)
        );
        assert_eq!(
            detect_backend(&owned(&["mpvpaper"]), &[]),
            Some(WallpaperBackend::Mpvpaper)
        );
        // Sockets count when the daemon process is not visible.
        assert_eq!(
            detect_backend(&owned(&["foto"]), &owned(&["swww.sock"])),
            Some(WallpaperBackend::Swww)
        );
        assert_eq!(detect_backend(&owned(&["foto", "bash"]), &[]), None);
    }

    #[test]
    fn output_argument_matching_is_conservative() {
        let owned = |items: &[&str]| {
            items
                .iter()
                .map(|item| (*item).to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            parse_output_args(&owned(&["swaybg", "-i", "x", "-o", "DP-1"])),
            Some(vec!["DP-1".to_string()])
        );
        assert_eq!(
            parse_output_args(&owned(&["wbg", "--output=HDMI-A-1,DP-1", "x"])),
            Some(vec!["HDMI-A-1".to_string(), "DP-1".to_string()])
        );
        let no_output = owned(&["swaybg", "-i", "x", "-m", "fill"]);
        let hdmi = owned(&["swaybg", "-i", "x", "-o", "HDMI-A-1"]);
        let dp1 = owned(&["swaybg", "-i", "x", "-o", "DP-1"]);
        assert!(process_matches_output("swaybg", &no_output, Some("DP-1")));
        assert!(!process_matches_output("swaybg", &hdmi, Some("DP-1")));
        assert!(process_matches_output("swaybg", &dp1, Some("DP-1")));
        assert!(process_matches_output(
            "mpvpaper",
            &owned(&["mpvpaper", "all", "x"]),
            Some("DP-1")
        ));
        assert!(!process_matches_output(
            "mpvpaper",
            &owned(&["mpvpaper", "HDMI-A-1", "x"]),
            Some("DP-1")
        ));
        // No target output means any instance of the program matches.
        assert!(process_matches_output("swaybg", &hdmi, None));
    }

    #[test]
    fn process_identity_matches_scripts_and_binaries() {
        let process = ProcInfo {
            pid: 42,
            comm: "sh".to_string(),
            argv: vec![
                "/bin/sh".to_string(),
                "/tmp/fakebin/swaybg".to_string(),
                "-i".to_string(),
            ],
            wayland_display: Some("wayland-0".to_string()),
            runtime_dir: Some("/run/user/1000".to_string()),
        };
        assert!(process_is_program(&process, "swaybg"));
        assert!(!process_is_program(&process, "wbg"));
        assert!(same_session(
            &process,
            Some("wayland-0"),
            Some("/run/user/1000")
        ));
        assert!(!same_session(
            &process,
            Some("wayland-1"),
            Some("/run/user/1000")
        ));
    }

    #[test]
    fn process_identity_ignores_program_names_in_arguments() {
        let proc = |pid: u32, comm: &str, argv: &[&str]| ProcInfo {
            pid,
            comm: comm.to_string(),
            argv: argv.iter().map(|arg| (*arg).to_string()).collect(),
            wayland_display: Some("wayland-0".to_string()),
            runtime_dir: Some("/run/user/1000".to_string()),
        };
        // A program that merely names a wallpaper tool must never match it.
        let man = proc(43, "man", &["man", "swaybg"]);
        assert!(!process_is_program(&man, "swaybg"));
        assert!(!program_identity(&man).contains(&"swaybg"));
        let ssh = proc(44, "ssh", &["ssh", "host", "wbg"]);
        assert!(!process_is_program(&ssh, "wbg"));
        assert!(!program_identity(&ssh).contains(&"wbg"));
        let shell_c = proc(45, "sh", &["sh", "-c", "swaybg -i wall.png"]);
        assert!(!process_is_program(&shell_c, "swaybg"));
        // Real binaries match by comm or by argv[0] basename.
        let swaybg = proc(46, "swaybg", &["swaybg", "-i", "wall.png"]);
        assert!(process_is_program(&swaybg, "swaybg"));
        let wbg = proc(47, "wbg", &["/usr/bin/wbg", "-o", "DP-1", "wall.png"]);
        assert!(process_is_program(&wbg, "wbg"));
        // A shell running a script matches the script's basename in argv[1].
        let bash_script = proc(
            48,
            "bash",
            &["bash", "/tmp/fakebin/wally", "-i", "wall.png"],
        );
        assert!(process_is_program(&bash_script, "wally"));
        assert!(!process_is_program(&bash_script, "swaybg"));
    }

    #[test]
    fn resolve_binary_reports_missing_executables() {
        let err = resolve_binary(&["definitely-not-a-foto-wallpaper-binary-xyz"]).unwrap_err();
        assert!(err.contains("no executable found in PATH"), "{err}");
    }

    #[test]
    fn apply_reports_missing_dimensions_and_output() {
        let dir = crate::test_root().join(format!("foto-wallpaper-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let bad = dir.join("bad.png");
        fs::write(&bad, b"not an image").unwrap();
        let good = dir.join("good.svg");
        fs::write(
            &good,
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"32\" height=\"18\"></svg>",
        )
        .unwrap();

        let dims_config = WallpaperConfig {
            command: Some(CommandTemplate::Shell("true {width}".to_string())),
            ..WallpaperConfig::default()
        };
        let err = apply(&dims_config, &bad, Some("DP-1")).unwrap_err();
        assert!(err.contains("readable image dimensions"), "{err}");

        let output_config = WallpaperConfig {
            command: Some(CommandTemplate::Shell("true {output}".to_string())),
            ..WallpaperConfig::default()
        };
        let err = apply(&output_config, &good, None).unwrap_err();
        assert!(err.contains("focused Wayland output"), "{err}");

        let err = apply(&output_config, &dir.join("missing.png"), None).unwrap_err();
        assert!(err.contains("not a readable file"), "{err}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn hyprpaper_new_ipc_wallpaper_args_apply_to_all_outputs() {
        assert_eq!(
            hyprpaper_new_wallpaper_args("/tmp/w.png"),
            vec!["hyprpaper", "wallpaper", ",/tmp/w.png"]
        );
    }

    #[test]
    fn hyprpaper_reload_falls_back_to_new_ipc() {
        use std::os::unix::fs::PermissionsExt;
        let dir =
            crate::test_root().join(format!("foto-hyprpaper-fallback-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let log = dir.join("calls.log");
        let script = dir.join("hyprctl");
        fs::write(
            &script,
            format!(
                "#!/bin/sh\necho \"$*\" >> '{}'\nif [ \"$2\" = reload ]; then echo 'error: invalid hyprpaper request' >&2; exit 1; fi\nexit 0\n",
                log.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        let config = WallpaperConfig {
            backend: WallpaperBackend::Hyprpaper,
            hyprpaper_mode: HyprpaperMode::Reload,
            ..WallpaperConfig::default()
        };
        apply_hyprpaper(&script, &config, &context("/tmp/w.png", Some("DP-1"))).unwrap();
        let calls = fs::read_to_string(&log).unwrap();
        let lines: Vec<&str> = calls.lines().collect();
        assert_eq!(lines.len(), 2, "calls: {calls}");
        assert_eq!(lines[0], "hyprpaper reload ,/tmp/w.png");
        assert_eq!(lines[1], "hyprpaper wallpaper ,/tmp/w.png");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn slideshow_wallpaper_spawn_apply() {
        use std::sync::mpsc;
        use std::time::{Duration, Instant};
        let dir = crate::test_root().join(format!("foto-slideshow-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let image = dir.join("slide.png");
        // Minimal 1x1 RGB PNG.
        fs::write(
            &image,
            [
                0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
                0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
                0x00, 0x90, 0x77, 0x53, 0xde, 0x00, 0x00, 0x00, 0x0c, 0x49, 0x44, 0x41, 0x54, 0x78,
                0x9c, 0x63, 0xf8, 0xcf, 0xc0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0xc9, 0xfe, 0x92,
                0xef, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
            ],
        )
        .unwrap();

        // Success: the custom command exits 0 and done receives the path.
        let config = WallpaperConfig {
            command: Some(CommandTemplate::Shell("true".to_string())),
            ..WallpaperConfig::default()
        };
        let (tx, rx) = mpsc::channel();
        let started = Instant::now();
        spawn_apply(config, image.clone(), Some("DP-1".to_string()), tx).unwrap();
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "spawn_apply must not block the UI thread"
        );
        let outcome = rx
            .recv_timeout(Duration::from_secs(10))
            .expect("worker result");
        assert_eq!(outcome, Ok(image.clone()));

        // Failure: a missing image fails in apply and surfaces an Err message.
        let missing = dir.join("missing.png");
        let (tx, rx) = mpsc::channel();
        spawn_apply(WallpaperConfig::default(), missing.clone(), None, tx).unwrap();
        let outcome = rx
            .recv_timeout(Duration::from_secs(10))
            .expect("worker result");
        let err = outcome.expect_err("missing image must fail");
        assert!(!err.is_empty(), "error message should explain the failure");

        let _ = fs::remove_dir_all(&dir);
    }
}
