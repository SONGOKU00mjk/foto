//! Custom script modes (`modi`): Rofi-compatible external script protocol.

use crate::config::CommandTemplate;
use crate::dmenu;
use crate::entry::{Entry, ModeId};
use crate::util;
use crate::wallpaper::shell_quote;
use std::process::{Command, Stdio};
use std::sync::mpsc;

/// Maximum combined stdout+stderr bytes captured from one script invocation.
pub const MAX_SCRIPT_OUTPUT_BYTES: u64 = 64 * 1024 * 1024;

/// Parsed output of one script invocation.
#[derive(Debug, Clone, Default)]
pub struct ScriptOutput {
    pub entries: Vec<Entry>,
    pub prompt: Option<String>,
    /// Opaque state from the script's `data` header. Callers persist it and
    /// pass it back as `data` on the next invocation; it is never a query.
    pub data: Option<String>,
    pub no_custom: bool,
    pub keep_selection: bool,
    pub warnings: Vec<String>,
}

fn header_value(value: &[u8]) -> String {
    String::from_utf8_lossy(value)
        .trim_end_matches('\r')
        .to_string()
}

/// Parse script stdout: newline-delimited rows with dmenu NUL metadata plus
/// Rofi control headers (`prompt`, `data`, `no-custom`, `keep-selection`).
///
/// The `data` header is returned in [`ScriptOutput::data`] only; it never
/// replaces the search query. The caller stores it and exports it as
/// `ROFI_DATA`/`FOTO_DATA` on subsequent invocations.
pub fn parse_output(stdout: &[u8]) -> ScriptOutput {
    let mut output = ScriptOutput::default();
    let mut row_index = 0usize;
    for raw in stdout.split(|byte| *byte == b'\n') {
        let line = raw.strip_suffix(b"\r").unwrap_or(raw);
        if line.is_empty() {
            continue;
        }
        if line[0] == 0 {
            for token in line[1..].split(|byte| *byte == 0) {
                if token.is_empty() {
                    continue;
                }
                let Some(separator) = token.iter().position(|byte| *byte == 0x1f) else {
                    continue;
                };
                let key = &token[..separator];
                let value = header_value(&token[separator + 1..]);
                match key {
                    b"prompt" => output.prompt = Some(value),
                    b"data" => output.data = Some(value),
                    b"no-custom" => output.no_custom = value.trim() == "true",
                    b"keep-selection" => output.keep_selection = value.trim() == "true",
                    b"markup-rows" => output.warnings.push(
                        "script header 'markup-rows' is not supported (plain text is used)"
                            .to_string(),
                    ),
                    other => output.warnings.push(format!(
                        "unsupported script header '{}'",
                        String::from_utf8_lossy(other)
                    )),
                }
            }
            continue;
        }
        let mut entry = dmenu::parse_line(line, row_index);
        entry.origin = ModeId::Script;
        entry.source_index = row_index;
        row_index += 1;
        output.entries.push(entry);
    }
    output
}

fn execute(
    template: &CommandTemplate,
    retv: u8,
    info: Option<&str>,
    input: Option<&str>,
    data: Option<&str>,
) -> Result<ScriptOutput, String> {
    execute_with_limit(template, retv, info, input, data, MAX_SCRIPT_OUTPUT_BYTES)
}

fn execute_with_limit(
    template: &CommandTemplate,
    retv: u8,
    info: Option<&str>,
    input: Option<&str>,
    data: Option<&str>,
    limit: u64,
) -> Result<ScriptOutput, String> {
    let mut command = match template {
        // A shell template cannot position the input inside the user's command
        // string, so custom input is appended shell-quoted at the end. This is
        // the documented exception to the argv ordering below; `ROFI_INPUT`
        // and `FOTO_INPUT` are exported for both template forms.
        CommandTemplate::Shell(shell) => {
            let mut script = shell.clone();
            if let Some(input) = input {
                script.push(' ');
                script.push_str(&shell_quote(input));
            }
            let mut command = Command::new("sh");
            command.arg("-c").arg(script);
            command
        }
        // For argv templates the custom input is inserted immediately after
        // the program and before the configured arguments: [prog, --flag] with
        // input "zzz" runs `prog zzz --flag`.
        CommandTemplate::Args(args) => {
            let Some((program, rest)) = args.split_first() else {
                return Err("script.command argv must not be empty".to_string());
            };
            let mut command = Command::new(program);
            if let Some(input) = input {
                command.arg(input);
            }
            command.args(rest);
            command
        }
    };
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_remove("ROFI_RETV")
        .env_remove("FOTO_RETV")
        .env_remove("ROFI_INFO")
        .env_remove("FOTO_INFO")
        .env_remove("ROFI_INPUT")
        .env_remove("FOTO_INPUT")
        .env_remove("ROFI_DATA")
        .env_remove("FOTO_DATA")
        .env("ROFI_RETV", retv.to_string())
        .env("FOTO_RETV", retv.to_string());
    if let Some(info) = info {
        command.env("ROFI_INFO", info).env("FOTO_INFO", info);
    }
    if let Some(input) = input {
        command.env("ROFI_INPUT", input).env("FOTO_INPUT", input);
    }
    if let Some(data) = data {
        command.env("ROFI_DATA", data).env("FOTO_DATA", data);
    }
    // Executing a script that another thread/process still has open for write
    // briefly fails with ETXTBSY; retry a few times instead of failing the mode.
    let mut child = {
        let mut attempts = 0u32;
        loop {
            match command.spawn() {
                Ok(child) => break child,
                Err(err) if err.raw_os_error() == Some(libc::ETXTBSY) && attempts < 10 => {
                    attempts += 1;
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(err) => return Err(format!("cannot start script: {err}")),
            }
        }
    };
    let captured = util::capture_child_bounded(&mut child, limit)
        .map_err(|err| format!("script failed: {err}"))?;
    if captured.overflow {
        return Err(format!(
            "script output exceeded the {limit} byte limit; child was terminated"
        ));
    }
    if !captured.status.success() {
        let stderr = String::from_utf8_lossy(&captured.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            format!("script exited with {}", captured.status)
        } else {
            format!("script exited with {}: {stderr}", captured.status)
        });
    }
    Ok(parse_output(&captured.stdout))
}

/// Run the script on a background thread and deliver its parsed output once.
///
/// `input` is the current query (custom-input callbacks send it; argv templates
/// insert it right after the program, before configured arguments, while shell
/// templates append it shell-quoted). `data` is the opaque value returned by
/// the script's previous `data` header: it is exported as `ROFI_DATA`/`FOTO_DATA`
/// for this and later invocations and is never used as the search query.
pub fn run_async(
    template: CommandTemplate,
    retv: u8,
    info: Option<String>,
    input: Option<String>,
    data: Option<String>,
) -> Result<mpsc::Receiver<Result<ScriptOutput, String>>, String> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("foto-modi".to_string())
        .spawn(move || {
            let result = execute(
                &template,
                retv,
                info.as_deref(),
                input.as_deref(),
                data.as_deref(),
            );
            let _ = tx.send(result);
        })
        .map_err(|err| format!("cannot start script worker: {err}"))?;
    Ok(rx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = crate::test_root().join(format!(
            "foto-script-test-{}-{name}-{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_script(dir: &std::path::Path, name: &str, body: &str) -> String {
        let path = dir.join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path.to_string_lossy().into_owned()
    }

    #[test]
    fn parses_rows_and_control_headers() {
        let raw = b"\0prompt\x1fMy Prompt\n\0no-custom\x1ftrue\n\0keep-selection\x1ftrue\n\0data\x1ffoo bar\nAlpha\0icon\x1ffirefox\0info\x1finfo-a\0meta\x1fkeyword\nBeta\n";
        let output = parse_output(raw);
        assert_eq!(output.prompt.as_deref(), Some("My Prompt"));
        assert_eq!(output.data.as_deref(), Some("foo bar"));
        assert!(output.no_custom);
        assert!(output.keep_selection);
        let names: Vec<&str> = output.entries.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(names, vec!["Alpha", "Beta"]);
        assert_eq!(output.entries[0].icon.as_deref(), Some("firefox"));
        assert_eq!(output.entries[0].info.as_deref(), Some("info-a"));
        assert_eq!(output.entries[0].extra.as_deref(), Some("keyword"));
        assert_eq!(output.entries[0].origin, ModeId::Script);
        assert_eq!(output.entries[1].source_index, 1);
        assert!(output.warnings.is_empty());
    }

    #[test]
    fn unsupported_headers_warn_without_failing() {
        let output = parse_output(b"\0markup-rows\x1ftrue\n\0mystery\x1fvalue\nRow\n");
        assert_eq!(output.entries.len(), 1);
        assert_eq!(output.warnings.len(), 2);
        assert!(output.warnings[0].contains("markup-rows"));
        assert!(output.warnings[1].contains("mystery"));
    }

    #[test]
    fn argv_script_gets_data_env_and_inserts_input_before_configured_args() {
        let dir = temp_dir("argv");
        let path = write_script(
            &dir,
            "modi.sh",
            r#"printf 'RETV=%s INFO=%s IN=%s DATA=%s FOTO_DATA=%s ARG1=%s ARG2=%s\n' "${ROFI_RETV:-}" "${ROFI_INFO:-}" "${ROFI_INPUT:-}" "${ROFI_DATA-unset}" "${FOTO_DATA-unset}" "${1:-}" "${2:-}""#,
        );
        let args = || CommandTemplate::Args(vec![path.clone(), "--demo".to_string()]);
        // Selection change: ROFI_RETV=1 carries info and stored data; configured
        // arguments stay in place when there is no custom input.
        let rx = run_async(
            args(),
            1,
            Some("item-info".to_string()),
            None,
            Some("stored data".to_string()),
        )
        .unwrap();
        let output = rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
        assert_eq!(
            output.entries[0].text,
            "RETV=1 INFO=item-info IN= DATA=stored data FOTO_DATA=stored data ARG1=--demo ARG2="
        );
        // Custom input: ROFI_RETV=2 inserts the input before configured args and
        // exports the data returned by the previous invocation.
        let rx = run_async(
            args(),
            2,
            None,
            Some("hello world".to_string()),
            Some("next data".to_string()),
        )
        .unwrap();
        let output = rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
        assert_eq!(
            output.entries[0].text,
            "RETV=2 INFO= IN=hello world DATA=next data FOTO_DATA=next data ARG1=hello world ARG2=--demo"
        );
        // Initial invocation: no data header yet, so ROFI_DATA/FOTO_DATA are unset.
        let rx = run_async(args(), 0, None, None, None).unwrap();
        let output = rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
        assert_eq!(
            output.entries[0].text,
            "RETV=0 INFO= IN= DATA=unset FOTO_DATA=unset ARG1=--demo ARG2="
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn shell_script_gets_quoted_custom_input_and_headers() {
        let dir = temp_dir("shell");
        let path = write_script(
            &dir,
            "modi.sh",
            "printf '\\000prompt\\037Result\\n\\000keep-selection\\037true\\n%s|%s|%s\\n' \"$1\" \"$ROFI_INPUT\" \"$ROFI_DATA\"",
        );
        let shell = format!("'{}'", path);
        let rx = run_async(
            CommandTemplate::Shell(shell),
            2,
            None,
            Some("a b'c".to_string()),
            Some("shell data".to_string()),
        )
        .unwrap();
        let output = rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
        assert_eq!(output.prompt.as_deref(), Some("Result"));
        assert!(output.keep_selection);
        // Input is appended shell-quoted; ROFI_INPUT and ROFI_DATA are exported.
        assert_eq!(output.entries[0].text, "a b'c|a b'c|shell data");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn data_header_is_returned_not_applied_as_query() {
        let output = parse_output(b"\0data\x1fstored state\n\0prompt\x1fPick\nAlpha\n");
        assert_eq!(output.data.as_deref(), Some("stored state"));
        assert_eq!(output.prompt.as_deref(), Some("Pick"));
        let names: Vec<&str> = output.entries.iter().map(|e| e.text.as_str()).collect();
        assert_eq!(names, vec!["Alpha"]);
    }

    #[test]
    fn failing_script_reports_stderr() {
        let dir = temp_dir("fail");
        let path = write_script(&dir, "bad.sh", "echo 'boom' >&2; exit 4");
        let rx = run_async(CommandTemplate::Args(vec![path]), 0, None, None, None).unwrap();
        let err = rx
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap_err();
        assert!(err.contains("exited with"), "{err}");
        assert!(err.contains("boom"), "{err}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn oversized_script_output_is_killed_and_reported() {
        let dir = temp_dir("cap");
        let path = write_script(
            &dir,
            "flood.sh",
            "i=0; while [ \"$i\" -lt 20000 ]; do printf '%01000d\\n' 0; i=$((i + 1)); done",
        );
        let template = CommandTemplate::Args(vec![path]);
        let err = execute_with_limit(&template, 0, None, None, None, 64 * 1024).unwrap_err();
        assert!(err.contains("output exceeded"), "{err}");
        assert!(err.contains("65536 byte limit"), "{err}");
        let _ = fs::remove_dir_all(&dir);
    }
}
