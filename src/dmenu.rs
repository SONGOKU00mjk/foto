//! `dmenu` stdin parsing and streaming ingestion.

use crate::entry::{Action, Entry, ModeId};
use std::io::{self, BufRead, BufReader, Read};
use std::thread::JoinHandle;

const BATCH_LINES: usize = 256;
const BUFFER_BYTES: usize = 64 * 1024;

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

/// Read newline-delimited entries from `reader`, emitting batches as data
/// becomes available. Each line is emitted before EOF, so large or slow
/// streams show a first screen immediately.
pub fn read_stream<R: Read, F: FnMut(Vec<Entry>)>(reader: R, mut emit: F) -> io::Result<()> {
    let mut reader = BufReader::with_capacity(BUFFER_BYTES, reader);
    let mut next_index = 0usize;
    loop {
        let mut line = Vec::new();
        let n = reader.read_until(b'\n', &mut line)?;
        if n == 0 {
            break;
        }
        let mut batch = vec![parse_line(&line, next_index)];
        next_index += 1;
        // If more data is already buffered, collect it into this batch. If not,
        // emit now so interactive producers see their first screen promptly.
        while batch.len() < BATCH_LINES && !reader.buffer().is_empty() {
            let mut line = Vec::new();
            let n = reader.read_until(b'\n', &mut line)?;
            if n == 0 {
                break;
            }
            batch.push(parse_line(&line, next_index));
            next_index += 1;
        }
        emit(batch);
    }
    Ok(())
}

/// Spawn a background stdin reader. The closure is called from that thread.
pub fn spawn_stdin_reader<F>(mut emit: F) -> JoinHandle<()>
where
    F: FnMut(Vec<Entry>) + Send + 'static,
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
        read_stream(Cursor::new(input), |batch| collected.extend(batch)).unwrap();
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
            emitted.push(batch[0].text.clone());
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
}
