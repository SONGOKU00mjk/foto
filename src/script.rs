//! Custom script modes (`modi`): Rofi-compatible external script protocol.

use crate::config::CommandTemplate;
use crate::dmenu;
use crate::entry::{Entry, ModeId};
use crate::wallpaper::shell_quote;
use std::process::{Command, Stdio};
use std::sync::mpsc;

/// Parsed output of one script invocation.
#[derive(Debug, Clone, Default)]
pub struct ScriptOutput {
    pub entries: Vec<Entry>,
    pub prompt: Option<String>,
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
) -> Result<ScriptOutput, String> {
    let mut command = match template {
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
        CommandTemplate::Args(args) => {
            let Some((program, rest)) = args.split_first() else {
                return Err("script.command argv must not be empty".to_string());
            };
            let mut command = Command::new(program);
            command.args(rest);
            if let Some(input) = input {
                command.arg(input);
            }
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
        .env("ROFI_RETV", retv.to_string())
        .env("FOTO_RETV", retv.to_string());
    if let Some(info) = info {
        command.env("ROFI_INFO", info).env("FOTO_INFO", info);
    }
    if let Some(input) = input {
        command.env("ROFI_INPUT", input).env("FOTO_INPUT", input);
    }
    let child = command
        .spawn()
        .map_err(|err| format!("cannot start script: {err}"))?;
    let output = child
        .wait_with_output()
        .map_err(|err| format!("script failed: {err}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            format!("script exited with {}", output.status)
        } else {
            format!("script exited with {}: {stderr}", output.status)
        });
    }
    Ok(parse_output(&output.stdout))
}

/// Run the script on a background thread and deliver its parsed output once.
pub fn run_async(
    template: CommandTemplate,
    retv: u8,
    info: Option<String>,
    input: Option<String>,
) -> Result<mpsc::Receiver<Result<ScriptOutput, String>>, String> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("foto-modi".to_string())
        .spawn(move || {
            let result = execute(&template, retv, info.as_deref(), input.as_deref());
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
    fn argv_script_receives_retv_info_and_custom_input() {
        let dir = temp_dir("argv");
        let path = write_script(
            &dir,
            "modi.sh",
            "printf 'RETV=%s INFO=%s ARG=%s\\n' \"$ROFI_RETV\" \"$ROFI_INFO\" \"${1:-}\"",
        );
        // Selection change: ROFI_RETV=1 with info.
        let rx = run_async(
            CommandTemplate::Args(vec![path.clone()]),
            1,
            Some("item-info".to_string()),
            None,
        )
        .unwrap();
        let output = rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
        assert_eq!(output.entries[0].text, "RETV=1 INFO=item-info ARG=");
        // Custom input: ROFI_RETV=2 and input appended as the first argument.
        let rx = run_async(
            CommandTemplate::Args(vec![path.clone()]),
            2,
            None,
            Some("hello world".to_string()),
        )
        .unwrap();
        let output = rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
        assert_eq!(output.entries[0].text, "RETV=2 INFO= ARG=hello world");
        let f = |name: &str| {
            let _ = fs::remove_dir_all(&dir);
            let _ = name;
        };
        f("argv");
    }

    #[test]
    fn shell_script_gets_quoted_custom_input_and_headers() {
        let dir = temp_dir("shell");
        let path = write_script(
            &dir,
            "modi.sh",
            "printf '\\000prompt\\037Result\\n\\000keep-selection\\037true\\n%s\\n' \"$1\"",
        );
        let shell = format!("'{}'", path);
        let rx = run_async(
            CommandTemplate::Shell(shell),
            2,
            None,
            Some("a b'c".to_string()),
        )
        .unwrap();
        let output = rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
        assert_eq!(output.prompt.as_deref(), Some("Result"));
        assert!(output.keep_selection);
        assert_eq!(output.entries[0].text, "a b'c");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn failing_script_reports_stderr() {
        let dir = temp_dir("fail");
        let path = write_script(&dir, "bad.sh", "echo 'boom' >&2; exit 4");
        let rx = run_async(CommandTemplate::Args(vec![path]), 0, None, None).unwrap();
        let err = rx
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap_err();
        assert!(err.contains("exited with"), "{err}");
        assert!(err.contains("boom"), "{err}");
        let _ = fs::remove_dir_all(&dir);
    }
}
