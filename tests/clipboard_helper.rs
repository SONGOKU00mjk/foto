//! Integration tests for the internal `--clipboard-owner` helper.
//!
//! These are environment-independent: the helper is driven with a bogus
//! Wayland display so it exits early with a specific status and no panic.
//! A real selection round-trip needs a compositor and is a manual check.

use std::io::Write;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const HELPER_FLAG: &str = "--clipboard-owner";

fn run_with_stdin(args: &[&str], stdin: &[u8]) -> std::process::Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_foto"))
        .args(args)
        .env("WAYLAND_DISPLAY", "foto-no-such-display")
        .env_remove("WAYLAND_SOCKET")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn foto");
    if let Some(mut pipe) = child.stdin.take() {
        let _ = pipe.write_all(stdin);
    }
    child.wait_with_output().expect("wait foto")
}

fn finish_within_secs(mut child: std::process::Child, secs: u64) -> std::process::ExitStatus {
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        if let Some(status) = child.try_wait().expect("try_wait") {
            return status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            panic!("child did not exit within {secs}s");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn clipboard_owner_without_compositor_exits_nonzero_without_panic() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_foto"))
        .arg(HELPER_FLAG)
        .env("WAYLAND_DISPLAY", "foto-no-such-display")
        .env_remove("WAYLAND_SOCKET")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn foto");
    if let Some(mut pipe) = child.stdin.take() {
        let _ = pipe.write_all(b"hello clipboard");
    }
    let status = finish_within_secs(child, 10);
    assert!(!status.success(), "helper must fail without a compositor");
    // Without a display the helper exits with EXIT_NO_DISPLAY (2).
    assert_eq!(status.code(), Some(2), "unexpected helper exit status");
    let mut child = Command::new(env!("CARGO_BIN_EXE_foto"))
        .arg(HELPER_FLAG)
        .env("WAYLAND_DISPLAY", "foto-no-such-display")
        .env_remove("WAYLAND_SOCKET")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn foto");
    if let Some(mut pipe) = child.stdin.take() {
        let _ = pipe.write_all(b"hello clipboard");
    }
    let output = child.wait_with_output().expect("wait foto");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("foto:"), "stderr missing prefix: {stderr}");
    assert!(!stderr.contains("panicked"), "helper panicked: {stderr}");
}

#[test]
fn clipboard_owner_rejects_other_arguments_before_running() {
    // --dmenu is rejected by strict CLI validation (exit 1); the helper branch
    // is never reached, so this does not touch the display.
    let output = run_with_stdin(&[HELPER_FLAG, "--dmenu"], b"a\nb\n");
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("--clipboard-owner cannot be combined with other arguments"),
        "unexpected stderr: {stderr}"
    );
    assert!(!stderr.contains("panicked"), "stderr: {stderr}");
}

#[test]
fn clipboard_owner_is_not_documented_in_help() {
    let output = Command::new(env!("CARGO_BIN_EXE_foto"))
        .arg("--help")
        .output()
        .expect("run foto --help");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!stdout.contains("--clipboard-owner"));
    assert!(stdout.contains("history"));
}
