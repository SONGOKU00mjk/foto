//! Launching detached processes.

use crate::entry::CommandSpec;
use std::io;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};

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
