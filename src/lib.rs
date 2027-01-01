//! `foto` — keyboard-driven Wayland launcher and image/wallpaper browser.

/// Workspace-local scratch root for unit tests. Keeping test files out of
/// the system temp directory avoids interference from external cleaners.
#[cfg(test)]
pub(crate) fn test_root() -> std::path::PathBuf {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/test-tmp");
    let _ = std::fs::create_dir_all(&root);
    root
}

pub mod app;
pub mod binio;
pub mod cli;
pub mod clipboard;
pub mod config;
pub mod desktop;
pub mod dmenu;
pub mod drun;
pub mod entry;
pub mod exec;
pub mod favorites;
pub mod frecency;
pub mod history;
pub mod hit;
#[cfg(feature = "config-kdl")]
pub mod kdl;
pub mod keybind;
pub mod matcher;
pub mod media;
pub mod pointer;
#[cfg(feature = "rasi")]
pub mod rasi;
pub mod run;
pub mod script;
pub mod shm;
pub mod ssh;
pub mod text;
pub mod ui;
mod ui_media;
pub mod util;
pub mod wallpaper;
pub mod wayland;
pub mod xdg;
