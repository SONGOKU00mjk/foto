//! `dmenu` stdin parsing and streaming ingestion.

use crate::entry::{Action, Entry, ModeId};
use std::io::{self, BufRead, BufReader, Read};
use std::thread::JoinHandle;

const BATCH_LINES: usize = 256;
const BUFFER_BYTES: usize = 64 * 1024;
/// Maximum length of a single stdin row (including its newline).
pub const MAX_LINE_BYTES: usize = 1024 * 1024;
/// Maximum total stdin bytes consumed for one dmenu session.
pub const MAX_TOTAL_BYTES: u64 = 64 * 1024 * 1024;

/// Read one newline-terminated row, enforcing the per-line and total byte
/// caps. Returns `Ok(0)` at EOF. On overflow an error is returned instead of
/// silently truncating a row; callers abort the stream.
fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    line: &mut Vec<u8>,
    total: &mut u64,
) -> io::Result<usize> {
    line.clear();
    let mut count = 0usize;
    loop {
        let buffered = reader.fill_buf()?;
        if buffered.is_empty() {
            break;
        }
        let (take, done) = match buffered.iter().position(|&byte| byte == b'\n') {
            Some(pos) => (pos + 1, true),
            None => (buffered.len(), false),
        };
        if count.saturating_add(take) > MAX_LINE_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("stdin row exceeds the {MAX_LINE_BYTES} byte line limit"),
            ));
        }
        if total.saturating_add(take as u64) > MAX_TOTAL_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("stdin exceeds the {MAX_TOTAL_BYTES} byte input limit"),
            ));
        }
        line.extend_from_slice(&buffered[..take]);
        reader.consume(take);
        count += take;
        *total += take as u64;
        if done {
            break;
        }
    }
    Ok(count)
}

/// One batch of stdin rows plus any Rofi-style control headers seen while
/// reading it.
///
/// A header line opens with NUL and carries `key\x1fvalue` tokens. Supported
/// keys are `prompt` (sets [`DmenuBatch::prompt`]) and `no-custom` with value
/// `true` (sets [`DmenuBatch::no_custom`]); other headers are ignored and header
/// lines never become rows.
#[derive(Debug, Default)]
pub struct DmenuBatch {
    pub entries: Vec<Entry>,
    pub prompt: Option<String>,
    pub no_custom: bool,
}

/// Parse one dmenu input line (without its trailing newline).
///
/// Format: display text, optionally followed by NUL-separated metadata
/// records of the form `key\x1fvalue`. Supported keys are `icon`, `info`,
/// `meta` and `nonselectable`.
pub fn parse_line(line: &[u8], source_index: usize) -> Entry {
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    let (display, metadata) = match line.iter().position(|&b| b == 0) {
        Some(pos) => (&line[..pos], &line[pos + 1..]),
        None => (line, &[][..]),
    };

    let mut icon = None;
    let mut info = None;
    let mut meta: Option<String> = None;
    let mut selectable = true;

    for token in metadata.split(|&b| b == 0) {
        if token.is_empty() {
            continue;
        }
        let Some(sep) = token.iter().position(|&b| b == 0x1f) else {
            continue;
        };
        let key = &token[..sep];
        let value = String::from_utf8_lossy(&token[sep + 1..]).into_owned();
        match key {
            b"icon" => icon = Some(value),
            b"info" => info = Some(value),
            b"meta" => match &mut meta {
                Some(existing) => {
                    if !existing.is_empty() {
                        existing.push(' ');
                    }
                    existing.push_str(&value);
                }
                None => meta = Some(value),
            },
            b"nonselectable" if value.trim() == "true" => {
                selectable = false;
            }
            _ => {}
        }
    }

    Entry {
        text: String::from_utf8_lossy(display).into_owned(),
        extra: meta,
        info,
        icon,
        selectable,
        source_index,
        action: Action::Dmenu,
        bias: 0,
        frecency_key: None,
        origin: ModeId::Dmenu,
        media: None,
    }
}

/// Fold the control headers of one NUL-prefixed line into `batch`.
fn parse_header_line(line: &[u8], batch: &mut DmenuBatch) {
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    for token in line[1..].split(|&byte| byte == 0) {
        if token.is_empty() {
            continue;
        }
        let Some(separator) = token.iter().position(|&byte| byte == 0x1f) else {
            continue;
        };
        let key = &token[..separator];
        let value = String::from_utf8_lossy(&token[separator + 1..]);
        let value = value.trim_end_matches('\r');
        match key {
            b"prompt" => batch.prompt = Some(value.to_string()),
            b"no-custom" if value.trim() == "true" => batch.no_custom = true,
            _ => {}
        }
    }
}

/// Route one input line to either the header state or the next row.
fn push_line(line: &[u8], next_index: &mut usize, batch: &mut DmenuBatch) {
    if line.first() == Some(&0) {
        parse_header_line(line, batch);
    } else {
        batch.entries.push(parse_line(line, *next_index));
        *next_index += 1;
    }
}

/// Read newline-delimited entries from `reader`, emitting batches as data
/// becomes available. Each line is emitted before EOF, so large or slow
/// streams show a first screen immediately. NUL-prefixed control headers are
/// folded into the surrounding batch instead of becoming rows.
pub fn read_stream<R: Read, F: FnMut(DmenuBatch)>(reader: R, mut emit: F) -> io::Result<()> {
    let mut reader = BufReader::with_capacity(BUFFER_BYTES, reader);
    let mut next_index = 0usize;
    let mut total = 0u64;
    loop {
        let mut line = Vec::new();
        let n = read_bounded_line(&mut reader, &mut line, &mut total)?;
        if n == 0 {
            break;
        }
        let mut batch = DmenuBatch::default();
        push_line(&line, &mut next_index, &mut batch);
        // If more data is already buffered, collect it into this batch. If not,
        // emit now so interactive producers see their first screen promptly.
        while batch.entries.len() < BATCH_LINES && !reader.buffer().is_empty() {
            let mut line = Vec::new();
            let n = read_bounded_line(&mut reader, &mut line, &mut total)?;
            if n == 0 {
                break;
            }
            push_line(&line, &mut next_index, &mut batch);
        }
        // A header-only batch still delivers its prompt/no-custom controls; a
        // batch carrying nothing at all is not worth waking the UI for.
        if !batch.entries.is_empty() || batch.prompt.is_some() || batch.no_custom {
            emit(batch);
        }
    }
    Ok(())
}

/// Spawn a background stdin reader. The closure is called from that thread.
pub fn spawn_stdin_reader<F>(mut emit: F) -> JoinHandle<()>
where
    F: FnMut(DmenuBatch) + Send + 'static,
{
    std::thread::spawn(move || {
        let stdin = io::stdin();
        let lock = stdin.lock();
        if let Err(err) = read_stream(lock, &mut emit) {
            eprintln!("foto: reading stdin failed: {err}");
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn parses_plain_line() {
        let e = parse_line(b"Firefox\n", 7);
        assert_eq!(e.text, "Firefox");
        assert_eq!(e.source_index, 7);
        assert!(e.selectable);
        assert!(e.icon.is_none());
        assert_eq!(e.action, Action::Dmenu);
    }

    #[test]
    fn parses_rofi_metadata() {
        let line = b"Launch Firefox\0icon\x1ffirefox\0info\x1fsecret\0meta\x1fweb browser\0meta\x1finternet\0nonselectable\x1ftrue";
        let e = parse_line(line, 0);
        assert_eq!(e.text, "Launch Firefox");
        assert_eq!(e.icon.as_deref(), Some("firefox"));
        assert_eq!(e.info.as_deref(), Some("secret"));
        assert_eq!(e.extra.as_deref(), Some("web browser internet"));
        assert!(!e.selectable);
    }

    #[test]
    fn nonselectable_false_stays_selectable() {
        let e = parse_line(b"x\0nonselectable\x1ffalse", 0);
        assert!(e.selectable);
    }

    #[test]
    fn handles_crlf_and_unknown_metadata() {
        let e = parse_line(b"item\r\n", 0);
        assert_eq!(e.text, "item");
        let e = parse_line(b"item\0unknown\x1fvalue\0meta\x1fsearch", 0);
        assert_eq!(e.text, "item");
        assert_eq!(e.extra.as_deref(), Some("search"));
    }

    #[test]
    fn streams_all_lines_and_keeps_source_order() {
        let input = b"alpha\nbeta\0icon\x1fbeta-icon\ngamma";
        let mut collected = Vec::new();
        read_stream(Cursor::new(input), |batch| collected.extend(batch.entries)).unwrap();
        assert_eq!(collected.len(), 3);
        assert_eq!(collected[0].text, "alpha");
        assert_eq!(collected[1].text, "beta");
        assert_eq!(collected[1].icon.as_deref(), Some("beta-icon"));
        assert_eq!(collected[2].text, "gamma");
        assert_eq!(collected[0].source_index, 0);
        assert_eq!(collected[1].source_index, 1);
        assert_eq!(collected[2].source_index, 2);
    }

    #[test]
    fn parses_nul_prefixed_headers_without_emitting_rows() {
        let input = b"\0prompt\x1fPick\n\0no-custom\x1ftrue\nalpha\n\0unknown\x1fignored\nbeta\n";
        let mut batches = Vec::new();
        read_stream(Cursor::new(input), |batch| batches.push(batch)).unwrap();
        // The whole input is buffered at once, so headers and rows share a batch.
        assert_eq!(batches.len(), 1);
        let batch = &batches[0];
        assert_eq!(batch.prompt.as_deref(), Some("Pick"));
        assert!(batch.no_custom);
        let names: Vec<&str> = batch.entries.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(names, vec!["alpha", "beta"]);
        assert_eq!(batch.entries[0].source_index, 0);
        assert_eq!(batch.entries[1].source_index, 1);
    }

    #[test]
    fn header_only_stream_emits_controls_without_rows() {
        let input = b"\0prompt\x1fPick\r\n\0no-custom\x1ftrue\n";
        let mut batches = Vec::new();
        read_stream(Cursor::new(input), |batch| batches.push(batch)).unwrap();
        assert_eq!(batches.len(), 1);
        assert!(batches[0].entries.is_empty());
        assert_eq!(batches[0].prompt.as_deref(), Some("Pick"));
        assert!(batches[0].no_custom);
    }

    #[test]
    fn unknown_header_only_stream_emits_nothing() {
        let mut batches = Vec::new();
        read_stream(Cursor::new(b"\0unknown\x1fvalue\n"), |batch| {
            batches.push(batch)
        })
        .unwrap();
        assert!(batches.is_empty());
    }

    #[test]
    fn emits_before_eof_for_an_open_stream() {
        // A custom reader that provides one line, then blocks until a flag is
        // set by the emit callback. If read_stream waits for EOF, this hangs.
        struct Gated {
            data: Vec<u8>,
            pos: usize,
            released: std::sync::Arc<std::sync::atomic::AtomicBool>,
        }
        impl Read for Gated {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if self.pos >= self.data.len() {
                    while !self.released.load(std::sync::atomic::Ordering::SeqCst) {
                        std::thread::yield_now();
                    }
                    return Ok(0);
                }
                let n = (self.data.len() - self.pos).min(buf.len());
                buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
                self.pos += n;
                Ok(n)
            }
        }
        let released = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let reader = Gated {
            data: b"first\n".to_vec(),
            pos: 0,
            released: released.clone(),
        };
        let mut emitted = Vec::new();
        read_stream(reader, |batch| {
            emitted.push(batch.entries[0].text.clone());
            released.store(true, std::sync::atomic::Ordering::SeqCst);
        })
        .unwrap();
        // The first line was emitted before the reader returned EOF, and when
        // release happened the callback was not called again for EOF.
        assert_eq!(emitted, vec!["first"]);
    }

    #[test]
    fn empty_input_emits_nothing() {
        let mut count = 0;
        read_stream(Cursor::new(Vec::<u8>::new()), |_| count += 1).unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn oversized_row_errors_instead_of_truncating() {
        let mut input = vec![b'a'; MAX_LINE_BYTES + 1];
        input.push(b'\n');
        let mut rows = 0usize;
        let err = read_stream(Cursor::new(&input), |batch| rows += batch.entries.len())
            .expect_err("oversized row must fail");
        assert!(err.to_string().contains("line limit"), "{err}");
        assert_eq!(rows, 0);
        // A row exactly at the limit is accepted.
        let mut exact = vec![b'a'; MAX_LINE_BYTES - 1];
        exact.push(b'\n');
        let mut rows = 0usize;
        read_stream(Cursor::new(&exact), |batch| rows += batch.entries.len()).unwrap();
        assert_eq!(rows, 1);
    }

    #[test]
    fn total_stream_cap_is_enforced() {
        // Simulate crossing the total cap with several syntactically valid
        // lines by exercising the reader helper directly with a small limit.
        struct ManyLines(u64);
        impl Read for ManyLines {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                let n = buf.len().min(64);
                for byte in &mut buf[..n] {
                    *byte = b'x';
                }
                self.0 += n as u64;
                let _ = self.0;
                Ok(n)
            }
        }
        // A reader that never returns newlines trips the per-line cap first.
        let mut batches = 0usize;
        let err = read_stream(ManyLines(0), |_| batches += 1).expect_err("unterminated row");
        assert!(err.to_string().contains("line limit"), "{err}");

        // The accounting helper rejects once the total budget is exhausted.
        let mut reader = BufReader::new(Cursor::new(vec![b'x'; 50]));
        let mut line = Vec::new();
        let mut total = MAX_TOTAL_BYTES;
        let err =
            read_bounded_line(&mut reader, &mut line, &mut total).expect_err("total cap must trip");
        assert!(err.to_string().contains("input limit"), "{err}");
    }
}
