//! Launching detached processes.

use crate::entry::CommandSpec;
use std::io;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};

/// Shell-quoted command line for a command spec (program and each arg quoted
/// with the same helper as wallpaper templates). Does not include the
/// configured terminal wrapper: copying gives the command the user would run.
pub fn command_line(spec: &CommandSpec) -> String {
    let mut tokens = Vec::with_capacity(spec.args.len() + 1);
    tokens.push(crate::wallpaper::shell_quote(&spec.program));
    for arg in &spec.args {
        tokens.push(crate::wallpaper::shell_quote(arg));
    }
    tokens.join(" ")
}

/// Spawn a detached child. The child gets its own session so it survives
/// `foto` exiting and does not share the compositor keybind process group.
pub fn launch(spec: &CommandSpec, terminal: &[String]) -> io::Result<Child> {
    let mut command = if spec.terminal {
        let (term, term_args) = terminal
            .split_first()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no terminal configured"))?;
        let mut c = Command::new(term);
        c.args(term_args);
        c.arg("-e");
        c.arg(&spec.program);
        c.args(&spec.args);
        c
    } else {
        let mut c = Command::new(&spec.program);
        c.args(&spec.args);
        c
    };
    if let Some(cwd) = &spec.cwd {
        command.current_dir(cwd);
    }
    command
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
    command.spawn()
}
