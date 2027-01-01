//! Small shared helpers.

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ExitStatus};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Hard cap for any user-supplied or on-disk file read into memory.
pub const MAX_FILE_BYTES: u64 = 256 * 1024 * 1024;
/// Cap for text config/theme files that are parsed line by line.
pub const MAX_TEXT_BYTES: u64 = 4 * 1024 * 1024;

/// Errors from the bounded regular-file reader.
#[derive(Debug)]
pub enum ReadFileError {
    /// The path exists but is not a regular file (FIFO, socket, device, dir).
    NotRegular,
    /// The file exceeds the caller's byte limit.
    TooLarge {
        limit: u64,
    },
    Io(io::Error),
}

impl ReadFileError {
    /// Human-readable reason, without the path prefix.
    pub fn describe(&self) -> String {
        match self {
            ReadFileError::NotRegular => "not a regular file".to_string(),
            ReadFileError::TooLarge { limit } => format!("exceeds the {limit} byte limit"),
            ReadFileError::Io(err) => err.to_string(),
        }
    }
}

/// Open `path` for reading and verify on the opened handle (not a pre-open
/// path check) that it is a regular file. `O_NONBLOCK` keeps a FIFO from
/// blocking the open; it has no effect on regular files.
pub fn open_regular_file(path: &Path) -> Result<File, ReadFileError> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)
        .map_err(ReadFileError::Io)?;
    let meta = file.metadata().map_err(ReadFileError::Io)?;
    if !meta.is_file() {
        return Err(ReadFileError::NotRegular);
    }
    Ok(file)
}

/// Read a regular file with a hard byte cap applied before allocating. The
/// size check uses the opened handle and the read itself stops at `limit + 1`
/// bytes, so a growing file cannot bypass the cap either.
pub fn read_regular_bounded(path: &Path, limit: u64) -> Result<Vec<u8>, ReadFileError> {
    let file = open_regular_file(path)?;
    let len = file.metadata().map_err(ReadFileError::Io)?.len();
    if len > limit {
        return Err(ReadFileError::TooLarge { limit });
    }
    let mut data = Vec::with_capacity(len.min(limit) as usize);
    let read = file
        .take(limit.saturating_add(1))
        .read_to_end(&mut data)
        .map_err(ReadFileError::Io)?;
    if read as u64 > limit {
        return Err(ReadFileError::TooLarge { limit });
    }
    Ok(data)
}

/// Read a bounded regular file as UTF-8 text.
pub fn read_regular_text_bounded(path: &Path, limit: u64) -> Result<String, ReadFileError> {
    let data = read_regular_bounded(path, limit)?;
    String::from_utf8(data).map_err(|_| {
        ReadFileError::Io(io::Error::new(
            io::ErrorKind::InvalidData,
            "file is not valid UTF-8",
        ))
    })
}

/// True when `path` (following symlinks) is a readable regular file.
pub fn is_readable_regular_file(path: &Path) -> bool {
    match fs::metadata(path) {
        Ok(meta) if meta.is_file() => File::open(path).is_ok(),
        _ => false,
    }
}

/// Canonicalize `path` when it resolves to a readable regular file.
pub fn canonical_readable_file(path: &Path) -> Option<PathBuf> {
    let canonical = fs::canonicalize(path).ok()?;
    if is_readable_regular_file(&canonical) {
        Some(canonical)
    } else {
        None
    }
}

fn temp_counter() -> u64 {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    COUNTER.fetch_add(1, Ordering::Relaxed)
}

fn now_nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

/// Write `data` to `path` atomically and privately. A unique sibling temp
/// file is created with `O_CREAT|O_EXCL` and mode 0600 (so an existing file or
/// symlink at the destination/temp name is never followed), written, and
/// renamed over `path`. On failure the temp file is removed.
pub fn write_atomic_private(path: &Path, data: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    if path.file_name().is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "path has no file name",
        ));
    }
    let mut created: Option<(PathBuf, File)> = None;
    for _ in 0..32 {
        let mut name = OsString::from(".foto-tmp-");
        name.push(format!(
            "{}-{}-{}",
            std::process::id(),
            temp_counter(),
            now_nanos()
        ));
        let candidate = parent.join(name);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&candidate)
        {
            Ok(file) => {
                created = Some((candidate, file));
                break;
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }
    let Some((tmp, mut file)) = created else {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "cannot create a unique temporary file",
        ));
    };
    let write = file.write_all(data).and_then(|_| file.sync_all());
    drop(file);
    if let Err(err) = write {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    // Best-effort directory fsync so the rename survives a crash on filesystems
    // that support it; some (e.g. over FUSE) reject fsync on directories.
    if let Ok(dir) = File::open(parent) {
        let _ = dir.sync_all();
    }
    Ok(())
}

/// Captured output of a child process with a shared byte cap.
pub struct CapturedOutput {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub status: ExitStatus,
    /// True when stdout+stderr exceeded the cap; the child was killed and the
    /// captured bytes are incomplete.
    pub overflow: bool,
}

/// Read from one pipe while charging bytes against a shared budget. When the
/// budget would be exceeded, `overflow` is set and the child is killed (when
/// a PID is supplied) so it stops blocking on a full pipe; the caller reports
/// a clear error instead of returning truncated output.
fn read_pipe_bounded<R: Read>(
    mut pipe: R,
    remaining: &AtomicU64,
    overflow: &AtomicBool,
    kill_pid: Option<u32>,
) -> io::Result<Vec<u8>> {
    let mut data = Vec::new();
    let mut buf = [0u8; 16 * 1024];
    loop {
        // Never read more than budget+1 bytes so overflow is detected even if
        // the producer writes in huge chunks.
        let budget = remaining.load(Ordering::SeqCst);
        let want = (budget.min(buf.len() as u64 - 1) + 1) as usize;
        let n = pipe.read(&mut buf[..want])?;
        if n == 0 {
            break;
        }
        loop {
            let current = remaining.load(Ordering::SeqCst);
            if n as u64 > current {
                overflow.store(true, Ordering::SeqCst);
                if let Some(pid) = kill_pid {
                    // SAFETY: PID is our own child process; SIGKILL only stops
                    // it from writing after the output cap tripped.
                    unsafe {
                        libc::kill(pid as i32, libc::SIGKILL);
                    }
                }
                return Ok(data);
            }
            match remaining.compare_exchange(
                current,
                current - n as u64,
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => break,
                Err(actual) => {
                    let _ = actual;
                }
            }
        }
        data.extend_from_slice(&buf[..n]);
    }
    Ok(data)
}

/// Drain a child's stdout and stderr concurrently with a shared total cap.
///
/// Unlike `wait_with_output`, the capture never allocates without bound: once
/// `limit` combined bytes have been read the child is killed with SIGKILL and
/// `overflow` is reported so callers can fail with a clear error. Pipes that
/// were not configured as piped yield empty buffers.
pub fn capture_child_bounded(child: &mut Child, limit: u64) -> io::Result<CapturedOutput> {
    let pid = child.id();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let remaining = AtomicU64::new(limit);
    let overflow = AtomicBool::new(false);
    let (out, err) = std::thread::scope(|scope| {
        let out_handle = scope.spawn(|| match stdout {
            Some(pipe) => read_pipe_bounded(pipe, &remaining, &overflow, Some(pid)),
            None => Ok(Vec::new()),
        });
        let err_handle = scope.spawn(|| match stderr {
            Some(pipe) => read_pipe_bounded(pipe, &remaining, &overflow, Some(pid)),
            None => Ok(Vec::new()),
        });
        (
            out_handle
                .join()
                .unwrap_or_else(|_| Err(io::Error::other("stdout reader panicked"))),
            err_handle
                .join()
                .unwrap_or_else(|_| Err(io::Error::other("stderr reader panicked"))),
        )
    });
    let status = child.wait()?;
    Ok(CapturedOutput {
        stdout: out?,
        stderr: err?,
        status,
        overflow: overflow.load(Ordering::SeqCst),
    })
}

/// Split a command line into arguments.
///
/// Supports whitespace separation, double quotes and backslash escapes, which
/// covers desktop `Exec` values and simple `terminal = "foot -e"` configs.
pub fn split_command_line(input: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut in_quotes = false;
    let mut chars = input.chars();

    while let Some(c) = chars.next() {
        if in_quotes {
            match c {
                '\\' => {
                    if let Some(next) = chars.next() {
                        if next == '"' || next == '\\' || next == '`' || next == '$' {
                            current.push(next);
                        } else {
                            current.push('\\');
                            current.push(next);
                        }
                    } else {
                        current.push('\\');
                    }
                }
                '"' => in_quotes = false,
                _ => current.push(c),
            }
        } else {
            match c {
                '\\' => {
                    in_token = true;
                    if let Some(next) = chars.next() {
                        current.push(next);
                    }
                }
                '"' => {
                    in_quotes = true;
                    in_token = true;
                }
                c if c.is_whitespace() => {
                    if in_token {
                        args.push(std::mem::take(&mut current));
                        in_token = false;
                    }
                }
                _ => {
                    current.push(c);
                    in_token = true;
                }
            }
        }
    }
    if in_token {
        args.push(current);
    }
    let _ = in_quotes;
    args
}

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::AtomicUsize;

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn temp_dir(name: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            crate::test_root().join(format!("foto-util-test-{}-{name}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn splits_plain_and_quoted_arguments() {
        assert_eq!(split_command_line("foot --hold"), vec!["foot", "--hold"]);
        assert_eq!(
            split_command_line("app --name \"two words\" --flag"),
            vec!["app", "--name", "two words", "--flag"]
        );
        assert_eq!(split_command_line(""), Vec::<String>::new());
        assert_eq!(split_command_line("a \"\" b"), vec!["a", "", "b"]);
    }

    #[test]
    fn handles_escapes() {
        assert_eq!(
            split_command_line(r#"prog a\ b \"q\""#),
            vec!["prog", "a b", "\"q\""]
        );
    }

    #[test]
    fn bounded_read_enforces_cap_and_regular_files() {
        let dir = temp_dir("bounded");
        let path = dir.join("data.bin");
        fs::write(&path, b"0123456789").unwrap();
        assert_eq!(read_regular_bounded(&path, 10).unwrap(), b"0123456789");
        match read_regular_bounded(&path, 9) {
            Err(ReadFileError::TooLarge { limit: 9 }) => {}
            other => panic!("expected TooLarge, got {other:?}"),
        }
        assert!(matches!(
            read_regular_bounded(&dir, 100),
            Err(ReadFileError::NotRegular)
        ));
        assert!(matches!(
            read_regular_bounded(&dir.join("missing"), 100),
            Err(ReadFileError::Io(_))
        ));
        // A FIFO must be rejected without blocking.
        let fifo = dir.join("pipe");
        let c_path = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        let rc = unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) };
        assert_eq!(rc, 0);
        match read_regular_bounded(&fifo, 100) {
            Err(ReadFileError::NotRegular) => {}
            other => panic!("expected NotRegular for FIFO, got {other:?}"),
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn atomic_private_write_creates_0600_and_replaces_symlink() {
        let dir = temp_dir("atomic");
        let target = dir.join("state.bin");
        write_atomic_private(&target, b"first").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"first");
        let mode = fs::metadata(&target).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        // An existing symlink at the destination must be replaced, not followed.
        let victim = dir.join("victim.bin");
        fs::write(&victim, b"untouched").unwrap();
        let link = dir.join("link.bin");
        std::os::unix::fs::symlink(&victim, &link).unwrap();
        write_atomic_private(&link, b"second").unwrap();
        assert_eq!(fs::read(&victim).unwrap(), b"untouched");
        assert_eq!(fs::read(&link).unwrap(), b"second");
        assert!(!fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        // No temporary siblings are left behind.
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".foto-tmp-")
            })
            .collect();
        assert!(leftovers.is_empty(), "leftover temp files: {leftovers:?}");
        let _ = fs::remove_dir_all(&dir);
    }
}
