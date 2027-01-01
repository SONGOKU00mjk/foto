//! Clipboard copy: parent-side spawner, pure payload resolution, and the
//! self-re-exec selection-owner helper (foto --clipboard-owner).
//!
//! The parent never blocks the UI: it spawns the helper detached, feeds the
//! payload on stdin from a writer thread, and polls the helper's exit status
//! during a short grace window so a fast failure can correct the optimistic
//! toast. The helper owns the Wayland selection via
//! ext_data_control_manager_v1 (preferred) or zwlr_data_control_manager_v1.

use crate::app::{App, DmenuItem};
use crate::config::CommandTemplate;
use crate::entry::{Action, Entry, ModeId};
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use wayland_client::protocol::{wl_registry, wl_seat};
use wayland_client::{delegate_noop, event_created_child, Connection, Dispatch, QueueHandle};
use wayland_protocols::ext::data_control::v1::client::ext_data_control_device_v1::ExtDataControlDeviceV1;
use wayland_protocols::ext::data_control::v1::client::ext_data_control_device_v1::{
    self, EVT_DATA_OFFER_OPCODE, EVT_PRIMARY_SELECTION_OPCODE,
};
use wayland_protocols::ext::data_control::v1::client::ext_data_control_manager_v1::ExtDataControlManagerV1;
use wayland_protocols::ext::data_control::v1::client::ext_data_control_offer_v1::ExtDataControlOfferV1;
use wayland_protocols::ext::data_control::v1::client::ext_data_control_source_v1::{
    self, ExtDataControlSourceV1,
};
use wayland_protocols_wlr::data_control::v1::client::zwlr_data_control_device_v1::ZwlrDataControlDeviceV1;
use wayland_protocols_wlr::data_control::v1::client::zwlr_data_control_device_v1::{
    self, EVT_DATA_OFFER_OPCODE as WLR_EVT_DATA_OFFER_OPCODE,
    EVT_PRIMARY_SELECTION_OPCODE as WLR_EVT_PRIMARY_SELECTION_OPCODE,
};
use wayland_protocols_wlr::data_control::v1::client::zwlr_data_control_manager_v1::ZwlrDataControlManagerV1;
use wayland_protocols_wlr::data_control::v1::client::zwlr_data_control_offer_v1::ZwlrDataControlOfferV1;
use wayland_protocols_wlr::data_control::v1::client::zwlr_data_control_source_v1::{
    self, ZwlrDataControlSourceV1,
};

/// Largest clipboard payload accepted (parent pre-check and helper stdin cap).
pub const MAX_CLIPBOARD_BYTES: usize = 8 * 1024 * 1024;
/// Hidden CLI flag that turns the binary into the selection-owner helper.
pub const HELPER_FLAG: &str = "--clipboard-owner";
/// Parent waits this long (non-blocking) for a fast helper failure.
pub const GRACE_MS: u64 = 500;
/// Auto-dismiss delay for status toasts.
pub const STATUS_TOAST_MS: u64 = 2500;
/// Maximum concurrent clipboard-selection writer threads per owner process.
const MAX_WRITER_THREADS: usize = 8;

/// Helper exit codes (see exit_message).
pub const EXIT_OK: i32 = 0;
pub const EXIT_OTHER: i32 = 1;
pub const EXIT_NO_DISPLAY: i32 = 2;
pub const EXIT_NO_PROTOCOL: i32 = 3;
pub const EXIT_NO_SEAT: i32 = 4;
pub const EXIT_PROTOCOL: i32 = 5;
pub const EXIT_TOO_LARGE: i32 = 6;

/// Active writer threads; a paste-flood client cannot make us spawn threads
/// without bound.
static WRITER_THREADS: AtomicUsize = AtomicUsize::new(0);

/// MIME types offered, in order; the first one wins for consumers that pick.
pub const MIME_TYPES: [&str; 5] = [
    "text/plain;charset=utf-8",
    "text/plain",
    "UTF8_STRING",
    "STRING",
    "TEXT",
];

/// What the copied payload represents (drives the success toast).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyKind {
    Path,
    Command,
    WindowTitle,
    Host,
    Text,
    Items,
}

/// Result of resolving the current selection to clipboard text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyPayload {
    /// Clipboard bytes; multiple lines are joined with a newline (no trailing newline).
    pub text: String,
    pub kind: CopyKind,
    /// Number of entries/lines in the payload (1 for single selections).
    pub count: usize,
}

/// Why payload resolution produced no clipboard text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CopyProblem {
    NothingToCopy,
    TooLarge,
}

/// Toast for a successful copy.
pub fn toast_success(kind: CopyKind, count: usize) -> String {
    let n = count.max(1);
    match kind {
        CopyKind::Path => {
            if n == 1 {
                "Copied path".to_string()
            } else {
                format!("Copied {n} paths")
            }
        }
        CopyKind::Command => {
            if n == 1 {
                "Copied command".to_string()
            } else {
                format!("Copied {n} commands")
            }
        }
        CopyKind::WindowTitle => "Copied window title".to_string(),
        CopyKind::Host => "Copied host".to_string(),
        CopyKind::Text => {
            if n == 1 {
                "Copied text".to_string()
            } else {
                format!("Copied {n} lines")
            }
        }
        CopyKind::Items => format!("Copied {n} items"),
    }
}

/// Format one dmenu item exactly like write_dmenu_output (accept-nth wins over index).
pub fn dmenu_value(item: &DmenuItem, index_output: bool, accept_nth: Option<usize>) -> String {
    if let Some(nth) = accept_nth {
        item.text
            .split_whitespace()
            .nth(nth.saturating_sub(1))
            .unwrap_or("")
            .to_string()
    } else if index_output {
        match item.index {
            Some(index) => index.to_string(),
            // Custom input has no row index; fall back to the text.
            None => item.text.clone(),
        }
    } else {
        item.text.clone()
    }
}

/// Strip leading window marker prefixes from an entry's display text.
/// Only leading markers are removed; later brackets are untouched.
pub fn strip_window_markers(text: &str) -> &str {
    let mut rest = text;
    loop {
        let mut stripped = false;
        for marker in ["\u{25cf} ", "[min] ", "[full] "] {
            if let Some(after) = rest.strip_prefix(marker) {
                rest = after;
                stripped = true;
            }
        }
        if !stripped {
            return rest;
        }
    }
}

/// Raw title for a window entry: window_title if supplied, else markers stripped.
pub fn window_title(entry: &Entry, window_title: Option<&str>) -> String {
    match window_title {
        Some(title) => title.to_string(),
        None => strip_window_markers(&entry.text).to_string(),
    }
}

fn browser_payload(entry: &Entry) -> Option<(String, CopyKind)> {
    if let Some(media) = &entry.media {
        return Some((media.path.to_string_lossy().into_owned(), CopyKind::Path));
    }
    match &entry.action {
        Action::OpenDirectory(path) | Action::Wallpaper(path) => {
            Some((path.to_string_lossy().into_owned(), CopyKind::Path))
        }
        _ => None,
    }
}

fn action_payload(
    entry: &Entry,
    window_title_hint: Option<&str>,
    index_output: bool,
    accept_nth: Option<usize>,
) -> Option<(String, CopyKind)> {
    match &entry.action {
        Action::Launch(spec) => Some((crate::exec::command_line(spec), CopyKind::Command)),
        Action::OpenDirectory(path) | Action::Wallpaper(path) => {
            Some((path.to_string_lossy().into_owned(), CopyKind::Path))
        }
        Action::Window(_) => Some((
            window_title(entry, window_title_hint),
            CopyKind::WindowTitle,
        )),
        Action::Dmenu => Some((
            dmenu_value(
                &DmenuItem {
                    text: entry.text.clone(),
                    index: Some(entry.source_index),
                    info: entry.info.clone(),
                },
                index_output,
                accept_nth,
            ),
            CopyKind::Text,
        )),
        Action::None => None,
    }
}

fn entry_payload_with(
    entry: &Entry,
    window_title_hint: Option<&str>,
    index_output: bool,
    accept_nth: Option<usize>,
) -> Option<(String, CopyKind)> {
    match entry.origin {
        ModeId::Images | ModeId::Filebrowser => browser_payload(entry),
        ModeId::Drun | ModeId::Run => match &entry.action {
            Action::Launch(spec) => Some((crate::exec::command_line(spec), CopyKind::Command)),
            _ => action_payload(entry, window_title_hint, index_output, accept_nth),
        },
        ModeId::Ssh => Some((entry.text.clone(), CopyKind::Host)),
        ModeId::Window => Some((
            window_title(entry, window_title_hint),
            CopyKind::WindowTitle,
        )),
        ModeId::Dmenu | ModeId::History | ModeId::Script => match &entry.action {
            Action::Dmenu => Some((
                dmenu_value(
                    &DmenuItem {
                        text: entry.text.clone(),
                        index: Some(entry.source_index),
                        info: entry.info.clone(),
                    },
                    index_output,
                    accept_nth,
                ),
                CopyKind::Text,
            )),
            _ => action_payload(entry, window_title_hint, index_output, accept_nth),
        },
        ModeId::Combi => action_payload(entry, window_title_hint, index_output, accept_nth),
    }
}

/// Per-entry payload text (used by combi/combi-recents and tests).
pub fn entry_payload(entry: &Entry, window_title: Option<&str>) -> Option<(String, CopyKind)> {
    entry_payload_with(entry, window_title, false, None)
}

fn custom_input_payload(app: &App) -> Option<(String, CopyKind)> {
    // Custom input is accepted in dmenu and script modes unless --only-match is set.
    if !matches!(app.mode, ModeId::Dmenu | ModeId::Script) || app.only_match || app.input.is_empty()
    {
        return None;
    }
    let value = dmenu_value(
        &DmenuItem {
            text: app.input.clone(),
            index: None,
            info: None,
        },
        app.index_output,
        app.accept_nth,
    );
    Some((value, CopyKind::Text))
}

fn resolve_lines(
    app: &App,
    window_title: Option<&str>,
) -> Result<(CopyKind, Vec<String>), CopyProblem> {
    let mut payloads: Vec<(String, CopyKind)> = Vec::new();
    if app.multi_select && !app.marked.is_empty() {
        // Marked rows are copied in current row order, matching what Enter
        // would accept (filter/sort can reorder the visible rows).
        for idx in app.marked_entries_in_row_order() {
            if let Some(entry) = app.entries.get(idx) {
                if let Some(payload) =
                    entry_payload_with(entry, window_title, app.index_output, app.accept_nth)
                {
                    payloads.push(payload);
                }
            }
        }
    }
    if payloads.is_empty() {
        if let Some(entry) = app.selected_entry() {
            if entry.selectable {
                if let Some(payload) =
                    entry_payload_with(entry, window_title, app.index_output, app.accept_nth)
                {
                    payloads.push(payload);
                }
            }
        }
    }
    if payloads.is_empty() {
        if let Some(payload) = custom_input_payload(app) {
            payloads.push(payload);
        }
    }
    if payloads.is_empty() {
        return Err(CopyProblem::NothingToCopy);
    }
    let kind = if payloads.iter().all(|(_, kind)| *kind == payloads[0].1) {
        payloads[0].1
    } else {
        CopyKind::Items
    };
    let lines: Vec<String> = payloads.into_iter().map(|(line, _)| line).collect();
    let total = lines
        .iter()
        .map(String::len)
        .sum::<usize>()
        .saturating_add(lines.len().saturating_sub(1));
    if total > MAX_CLIPBOARD_BYTES {
        return Err(CopyProblem::TooLarge);
    }
    Ok((kind, lines))
}

/// Resolve the current App selection to clipboard payload. window_title is the
/// raw title for window-mode entries when the caller has it; None falls back
/// to stripping the window marker prefixes from Entry::text.
pub fn payload_for(app: &App, window_title: Option<&str>) -> Result<CopyPayload, CopyProblem> {
    let (kind, lines) = resolve_lines(app, window_title)?;
    let count = lines.len();
    let text = lines.join("\n");
    Ok(CopyPayload { text, kind, count })
}

/// Payload lines for history recording (same resolver as copy; one history
/// entry per line). Empty entry text is preserved; callers skip empties.
pub fn payload_lines(app: &App, window_title: Option<&str>) -> Option<(CopyKind, Vec<String>)> {
    resolve_lines(app, window_title).ok()
}

/// Map helper exit code to a user-facing toast error.
pub fn exit_message(code: i32) -> String {
    match code {
        EXIT_NO_PROTOCOL | EXIT_NO_SEAT => "clipboard not supported by compositor".to_string(),
        EXIT_NO_DISPLAY => "clipboard unavailable: cannot connect to Wayland display".to_string(),
        EXIT_TOO_LARGE => "clipboard payload too large".to_string(),
        other => format!("clipboard failed (exit {other})"),
    }
}

/// Shell-join a command template (used by custom-action entries if ever copied).
pub fn template_command_line(template: &CommandTemplate) -> String {
    match template {
        CommandTemplate::Shell(shell) => shell.clone(),
        CommandTemplate::Args(args) => args
            .iter()
            .map(|token| crate::wallpaper::shell_quote(token))
            .collect::<Vec<_>>()
            .join(" "),
    }
}

// ---------------------------------------------------------------------------
// Parent side
// ---------------------------------------------------------------------------

/// Parent-side helper handle. One Clipboard lives in Runtime.
#[derive(Debug, Default)]
pub struct Clipboard {
    child: Option<Child>,
}

impl Clipboard {
    pub fn new() -> Self {
        Clipboard { child: None }
    }

    /// Kill+reap the previous helper (if any), spawn current_exe() --clipboard-owner,
    /// and feed text on stdin from a detached writer thread. Returns Err on
    /// spawn failure or when text.len() > MAX_CLIPBOARD_BYTES.
    pub fn copy(&mut self, text: &str) -> Result<(), String> {
        if text.len() > MAX_CLIPBOARD_BYTES {
            return Err("clipboard payload too large".to_string());
        }
        self.reap();
        // Withdraw the previous selection before installing the new one.
        if let Some(mut previous) = self.child.take() {
            let _ = previous.kill();
            let _ = previous.wait();
        }
        let exe = std::env::current_exe()
            .map_err(|err| format!("cannot locate foto executable: {err}"))?;
        let mut command = Command::new(exe);
        command
            .arg(HELPER_FLAG)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // SAFETY: setsid is async-signal-safe and the closure performs no allocation.
        // Own session so the helper survives foto exiting and keeps the selection.
        unsafe {
            command.pre_exec(|| {
                let _ = libc::setsid();
                Ok(())
            });
        }
        let mut child = command
            .spawn()
            .map_err(|err| format!("cannot spawn clipboard helper: {err}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            let payload = text.as_bytes().to_vec();
            let _ = thread::Builder::new()
                .name("foto-clipboard-writer".to_string())
                .spawn(move || {
                    use std::io::Write;
                    let _ = stdin.write_all(&payload);
                    let _ = stdin.flush();
                    drop(stdin);
                });
        }
        self.child = Some(child);
        Ok(())
    }

    /// Non-blocking reap: Some(exit_code) if the helper has exited since the last poll.
    pub fn poll_exit(&mut self) -> Option<i32> {
        let child = self.child.as_mut()?;
        match child.try_wait() {
            Ok(Some(status)) => {
                self.child = None;
                Some(status.code().unwrap_or(EXIT_OTHER))
            }
            Ok(None) => None,
            Err(_) => {
                self.child = None;
                Some(EXIT_OTHER)
            }
        }
    }

    /// Reap the helper if it has already exited; running helpers keep owning the selection.
    pub fn reap(&mut self) {
        let _ = self.poll_exit();
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        // Never kill a running helper: the selection must outlive foto.
        // Reap only if it already exited.
        if let Some(child) = self.child.as_mut() {
            let _ = child.try_wait();
        }
    }
}

// ---------------------------------------------------------------------------
// Helper (foto --clipboard-owner): protocol selection, state machine, loop
// ---------------------------------------------------------------------------

/// Helper lifecycle state. Publishing tracks whether an own selection event
/// arrived before the publish roundtrip completed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OwnerState {
    Discover,
    Publishing { own_seen: bool },
    Published { own_seen: bool },
    Done(i32),
}

/// Protocol events relevant to ownership. Send and Primary are carried so
/// the transition table can assert they do not change state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OwnerEvent {
    Selection(bool),
    Cancelled,
    Finished,
    Send,
    Primary,
}

/// Pure transition function of the helper state machine. Returns None when
/// the event leaves the state unchanged.
pub(crate) fn on_event(state: OwnerState, event: OwnerEvent) -> Option<OwnerState> {
    match state {
        OwnerState::Discover => None,
        OwnerState::Publishing { own_seen } => match event {
            OwnerEvent::Selection(true) if !own_seen => {
                Some(OwnerState::Publishing { own_seen: true })
            }
            OwnerEvent::Finished | OwnerEvent::Cancelled => Some(OwnerState::Done(EXIT_OK)),
            _ => None,
        },
        OwnerState::Published { own_seen } => match event {
            OwnerEvent::Finished | OwnerEvent::Cancelled => Some(OwnerState::Done(EXIT_OK)),
            OwnerEvent::Selection(false) => Some(OwnerState::Done(EXIT_OK)),
            OwnerEvent::Selection(true) => {
                if own_seen {
                    Some(OwnerState::Done(EXIT_OK))
                } else {
                    Some(OwnerState::Published { own_seen: true })
                }
            }
            _ => None,
        },
        OwnerState::Done(code) => Some(OwnerState::Done(code)),
    }
}

/// Transition at the end of the publish roundtrip.
pub(crate) fn finish_publish(state: OwnerState) -> OwnerState {
    match state {
        OwnerState::Publishing { own_seen } => OwnerState::Published { own_seen },
        other => other,
    }
}

/// Read the payload from stdin, bounded to MAX_CLIPBOARD_BYTES.
pub(crate) fn read_payload(mut reader: impl Read) -> Result<Vec<u8>, i32> {
    let mut payload = Vec::new();
    let mut limited = (&mut reader).take((MAX_CLIPBOARD_BYTES as u64).saturating_add(1));
    limited.read_to_end(&mut payload).map_err(|_| EXIT_OTHER)?;
    if payload.len() > MAX_CLIPBOARD_BYTES {
        return Err(EXIT_TOO_LARGE);
    }
    Ok(payload)
}

struct Owner {
    payload: Arc<Vec<u8>>,
    state: OwnerState,
    ext_manager: Option<(u32, u32)>,
    wlr_manager: Option<(u32, u32)>,
    seat: Option<(u32, u32)>,
}

impl Owner {
    fn new(payload: Vec<u8>) -> Self {
        Owner {
            payload: Arc::new(payload),
            state: OwnerState::Discover,
            ext_manager: None,
            wlr_manager: None,
            seat: None,
        }
    }

    fn apply(&mut self, event: OwnerEvent) {
        if let Some(next) = on_event(self.state, event) {
            self.state = next;
        }
    }

    fn finish_publish(&mut self) {
        self.state = finish_publish(self.state);
    }

    fn spawn_writer(&self, fd: std::os::unix::io::OwnedFd) {
        let payload = Arc::clone(&self.payload);
        if WRITER_THREADS.fetch_add(1, Ordering::AcqRel) >= MAX_WRITER_THREADS {
            WRITER_THREADS.fetch_sub(1, Ordering::AcqRel);
            // Dropping `fd` closes the pipe; the peer sees EOF instead of us
            // growing the thread count.
            return;
        }
        let spawned = thread::Builder::new()
            .name("foto-clipboard-send".to_string())
            .spawn(move || {
                write_payload_fd(fd, payload);
                WRITER_THREADS.fetch_sub(1, Ordering::AcqRel);
            });
        if spawned.is_err() {
            WRITER_THREADS.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

fn write_payload_fd(fd: std::os::unix::io::OwnedFd, payload: Arc<Vec<u8>>) {
    use std::io::Write;
    use std::os::fd::AsRawFd;
    // Clear O_NONBLOCK so write_all drains the whole payload even if the
    // receiver reads slowly (same as wl-clipboard).
    // SAFETY: fcntl on a valid fd we own; no allocation.
    unsafe {
        let raw = fd.as_raw_fd();
        let flags = libc::fcntl(raw, libc::F_GETFL);
        if flags >= 0 {
            let _ = libc::fcntl(raw, libc::F_SETFL, flags & !libc::O_NONBLOCK);
        }
    }
    let mut file = std::fs::File::from(fd);
    let _ = file.write_all(&payload);
    let _ = file.flush();
}

enum ManagerProxy {
    Ext(ExtDataControlManagerV1),
    Wlr(ZwlrDataControlManagerV1),
}

impl ManagerProxy {
    fn create_source(&self, qh: &QueueHandle<Owner>) -> SourceProxy {
        match self {
            ManagerProxy::Ext(manager) => SourceProxy::Ext(manager.create_data_source(qh, ())),
            ManagerProxy::Wlr(manager) => SourceProxy::Wlr(manager.create_data_source(qh, ())),
        }
    }

    fn get_device(&self, seat: &wl_seat::WlSeat, qh: &QueueHandle<Owner>) -> DeviceProxy {
        match self {
            ManagerProxy::Ext(manager) => DeviceProxy::Ext(manager.get_data_device(seat, qh, ())),
            ManagerProxy::Wlr(manager) => DeviceProxy::Wlr(manager.get_data_device(seat, qh, ())),
        }
    }

    fn destroy(&self) {
        match self {
            ManagerProxy::Ext(manager) => manager.destroy(),
            ManagerProxy::Wlr(manager) => manager.destroy(),
        }
    }
}

enum DeviceProxy {
    Ext(ExtDataControlDeviceV1),
    Wlr(ZwlrDataControlDeviceV1),
}

impl DeviceProxy {
    fn set_selection(&self, source: &SourceProxy) {
        match (self, source) {
            (DeviceProxy::Ext(device), SourceProxy::Ext(source)) => {
                device.set_selection(Some(source))
            }
            (DeviceProxy::Wlr(device), SourceProxy::Wlr(source)) => {
                device.set_selection(Some(source))
            }
            _ => {}
        }
    }

    fn destroy(&self) {
        match self {
            DeviceProxy::Ext(device) => device.destroy(),
            DeviceProxy::Wlr(device) => device.destroy(),
        }
    }
}

enum SourceProxy {
    Ext(ExtDataControlSourceV1),
    Wlr(ZwlrDataControlSourceV1),
}

impl SourceProxy {
    fn offer(&self, mime: &str) {
        match self {
            SourceProxy::Ext(source) => source.offer(mime.to_string()),
            SourceProxy::Wlr(source) => source.offer(mime.to_string()),
        }
    }

    fn destroy(&self) {
        match self {
            SourceProxy::Ext(source) => source.destroy(),
            SourceProxy::Wlr(source) => source.destroy(),
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for Owner {
    fn event(
        state: &mut Self,
        _registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            match interface.as_str() {
                "ext_data_control_manager_v1" if state.ext_manager.is_none() => {
                    state.ext_manager = Some((name, version));
                }
                "zwlr_data_control_manager_v1" if state.wlr_manager.is_none() => {
                    state.wlr_manager = Some((name, version));
                }
                "wl_seat" if state.seat.is_none() => {
                    state.seat = Some((name, version));
                }
                _ => {}
            }
        }
    }
}

delegate_noop!(Owner: ignore wl_seat::WlSeat);
delegate_noop!(Owner: ignore ExtDataControlManagerV1);
delegate_noop!(Owner: ignore ExtDataControlOfferV1);
delegate_noop!(Owner: ignore ZwlrDataControlManagerV1);
delegate_noop!(Owner: ignore ZwlrDataControlOfferV1);

impl Dispatch<ExtDataControlDeviceV1, ()> for Owner {
    fn event(
        state: &mut Self,
        _proxy: &ExtDataControlDeviceV1,
        event: ext_data_control_device_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            ext_data_control_device_v1::Event::Selection { id } => {
                let present = id.is_some();
                if let Some(offer) = id {
                    offer.destroy();
                }
                state.apply(OwnerEvent::Selection(present));
            }
            ext_data_control_device_v1::Event::Finished => state.apply(OwnerEvent::Finished),
            ext_data_control_device_v1::Event::PrimarySelection { id } => {
                if let Some(offer) = id {
                    offer.destroy();
                }
                state.apply(OwnerEvent::Primary);
            }
            _ => {}
        }
    }

    event_created_child!(Owner, ExtDataControlDeviceV1, [
        EVT_DATA_OFFER_OPCODE => (ExtDataControlOfferV1, ()),
        EVT_PRIMARY_SELECTION_OPCODE => (ExtDataControlOfferV1, ()),
    ]);
}

impl Dispatch<ZwlrDataControlDeviceV1, ()> for Owner {
    fn event(
        state: &mut Self,
        _proxy: &ZwlrDataControlDeviceV1,
        event: zwlr_data_control_device_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_data_control_device_v1::Event::Selection { id } => {
                let present = id.is_some();
                if let Some(offer) = id {
                    offer.destroy();
                }
                state.apply(OwnerEvent::Selection(present));
            }
            zwlr_data_control_device_v1::Event::Finished => state.apply(OwnerEvent::Finished),
            zwlr_data_control_device_v1::Event::PrimarySelection { id } => {
                if let Some(offer) = id {
                    offer.destroy();
                }
                state.apply(OwnerEvent::Primary);
            }
            _ => {}
        }
    }

    event_created_child!(Owner, ZwlrDataControlDeviceV1, [
        WLR_EVT_DATA_OFFER_OPCODE => (ZwlrDataControlOfferV1, ()),
        WLR_EVT_PRIMARY_SELECTION_OPCODE => (ZwlrDataControlOfferV1, ()),
    ]);
}

impl Dispatch<ExtDataControlSourceV1, ()> for Owner {
    fn event(
        state: &mut Self,
        _proxy: &ExtDataControlSourceV1,
        event: ext_data_control_source_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            ext_data_control_source_v1::Event::Send { mime_type: _, fd } => {
                state.spawn_writer(fd);
                state.apply(OwnerEvent::Send);
            }
            ext_data_control_source_v1::Event::Cancelled => state.apply(OwnerEvent::Cancelled),
            _ => {}
        }
    }
}

impl Dispatch<ZwlrDataControlSourceV1, ()> for Owner {
    fn event(
        state: &mut Self,
        _proxy: &ZwlrDataControlSourceV1,
        event: zwlr_data_control_source_v1::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_data_control_source_v1::Event::Send { mime_type: _, fd } => {
                state.spawn_writer(fd);
                state.apply(OwnerEvent::Send);
            }
            zwlr_data_control_source_v1::Event::Cancelled => state.apply(OwnerEvent::Cancelled),
            _ => {}
        }
    }
}

/// Process entry for foto --clipboard-owner: read stdin (cap + 1), connect,
/// publish the payload as the regular selection, and serve requests until the
/// selection is replaced, cleared, or the data device reports finished.
pub fn run_owner() -> Result<ExitCode, String> {
    let payload = match read_payload(std::io::stdin().lock()) {
        Ok(payload) => payload,
        Err(code) => {
            if code == EXIT_TOO_LARGE {
                eprintln!("foto: clipboard payload too large");
            } else {
                eprintln!("foto: cannot read clipboard payload from stdin");
            }
            return Ok(ExitCode::from(code as u8));
        }
    };
    let conn = match Connection::connect_to_env() {
        Ok(conn) => conn,
        Err(err) => {
            eprintln!("foto: clipboard unavailable: cannot connect to Wayland display: {err}");
            return Ok(ExitCode::from(EXIT_NO_DISPLAY as u8));
        }
    };
    Ok(ExitCode::from(own_selection(&conn, payload) as u8))
}

fn own_selection(conn: &Connection, payload: Vec<u8>) -> i32 {
    let mut queue: wayland_client::EventQueue<Owner> = conn.new_event_queue();
    let qh = queue.handle();
    let display = conn.display();
    let registry = display.get_registry(&qh, ());
    let mut owner = Owner::new(payload);
    if let Err(err) = queue.roundtrip(&mut owner) {
        eprintln!("foto: clipboard protocol error: {err}");
        return EXIT_PROTOCOL;
    }
    let manager = if let Some((name, version)) = owner.ext_manager {
        let manager: ExtDataControlManagerV1 = registry.bind(name, version.min(1), &qh, ());
        ManagerProxy::Ext(manager)
    } else if let Some((name, version)) = owner.wlr_manager {
        let manager: ZwlrDataControlManagerV1 = registry.bind(name, version.min(2), &qh, ());
        ManagerProxy::Wlr(manager)
    } else {
        eprintln!("foto: clipboard not supported by compositor");
        return EXIT_NO_PROTOCOL;
    };
    let Some((seat_name, seat_version)) = owner.seat else {
        eprintln!("foto: clipboard: compositor provides no wl_seat");
        manager.destroy();
        let _ = conn.flush();
        return EXIT_NO_SEAT;
    };
    let seat: wl_seat::WlSeat = registry.bind(seat_name, seat_version.min(5), &qh, ());
    let source = manager.create_source(&qh);
    let device = manager.get_device(&seat, &qh);
    // Offers must be added before set_selection (protocol error otherwise).
    for mime in MIME_TYPES {
        source.offer(mime);
    }
    device.set_selection(&source);
    let cleanup = || {
        source.destroy();
        device.destroy();
        manager.destroy();
        let _ = conn.flush();
    };
    if let Err(err) = conn.flush() {
        eprintln!("foto: clipboard protocol error: {err}");
        cleanup();
        return EXIT_PROTOCOL;
    }
    owner.state = OwnerState::Publishing { own_seen: false };
    if let Err(err) = queue.roundtrip(&mut owner) {
        eprintln!("foto: clipboard protocol error: {err}");
        cleanup();
        return EXIT_PROTOCOL;
    }
    owner.finish_publish();
    loop {
        if let OwnerState::Done(code) = owner.state {
            cleanup();
            return code;
        }
        if let Err(err) = queue.blocking_dispatch(&mut owner) {
            eprintln!("foto: clipboard protocol error: {err}");
            cleanup();
            return EXIT_PROTOCOL;
        }
        if let Err(err) = conn.flush() {
            eprintln!("foto: clipboard protocol error: {err}");
            cleanup();
            return EXIT_PROTOCOL;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Settings;
    use crate::entry::{CommandSpec, MediaInfo};
    use std::io::Cursor;
    use std::path::PathBuf;

    fn dmenu_entry(text: &str, source_index: usize) -> Entry {
        Entry {
            text: text.to_string(),
            extra: None,
            info: None,
            icon: None,
            selectable: true,
            source_index,
            action: Action::Dmenu,
            bias: 0,
            frecency_key: None,
            origin: ModeId::Dmenu,
            media: None,
        }
    }

    fn media_entry(path: &str, origin: ModeId, is_dir: bool) -> Entry {
        let action = if is_dir {
            Action::OpenDirectory(PathBuf::from(path))
        } else if origin == ModeId::Images {
            Action::Wallpaper(PathBuf::from(path))
        } else {
            Action::Launch(CommandSpec {
                program: "xdg-open".to_string(),
                args: vec![path.to_string()],
                cwd: None,
                terminal: false,
            })
        };
        Entry {
            text: path.rsplit('/').next().unwrap_or(path).to_string(),
            extra: None,
            info: None,
            icon: None,
            selectable: true,
            source_index: 0,
            action,
            bias: 0,
            frecency_key: None,
            origin,
            media: Some(MediaInfo {
                path: PathBuf::from(path),
                is_dir,
                file_size: if is_dir { 0 } else { 12 },
                modified_secs: None,
                format: if is_dir {
                    None
                } else {
                    Some("PNG".to_string())
                },
                width: None,
                height: None,
                random_rank: 0,
            }),
        }
    }

    fn command_entry(origin: ModeId, program: &str, args: &[&str]) -> Entry {
        Entry {
            text: program.to_string(),
            extra: None,
            info: None,
            icon: None,
            selectable: true,
            source_index: 0,
            action: Action::Launch(CommandSpec {
                program: program.to_string(),
                args: args.iter().map(|arg| arg.to_string()).collect(),
                cwd: None,
                terminal: false,
            }),
            bias: 0,
            frecency_key: None,
            origin,
            media: None,
        }
    }

    fn window_entry(text: &str) -> Entry {
        Entry {
            text: text.to_string(),
            extra: None,
            info: None,
            icon: None,
            selectable: true,
            source_index: 0,
            action: Action::Window("win-key".to_string()),
            bias: 0,
            frecency_key: None,
            origin: ModeId::Window,
            media: None,
        }
    }

    fn make_app(mode: ModeId, entries: Vec<Entry>) -> App {
        App::new(mode, entries, Settings::default())
    }

    #[test]
    fn dmenu_value_matches_accept_output_rules() {
        let item = DmenuItem {
            text: "alpha beta gamma".to_string(),
            index: Some(3),
            info: None,
        };
        assert_eq!(dmenu_value(&item, false, None), "alpha beta gamma");
        assert_eq!(dmenu_value(&item, true, None), "3");
        assert_eq!(dmenu_value(&item, true, Some(2)), "beta");
        assert_eq!(dmenu_value(&item, false, Some(9)), "");
        let custom = DmenuItem {
            text: "typed".to_string(),
            index: None,
            info: None,
        };
        assert_eq!(dmenu_value(&custom, true, None), "typed");
        assert_eq!(dmenu_value(&custom, false, Some(1)), "typed");
    }

    #[test]
    fn toast_strings_are_frozen() {
        assert_eq!(toast_success(CopyKind::Path, 1), "Copied path");
        assert_eq!(toast_success(CopyKind::Path, 3), "Copied 3 paths");
        assert_eq!(toast_success(CopyKind::Command, 1), "Copied command");
        assert_eq!(toast_success(CopyKind::Command, 2), "Copied 2 commands");
        assert_eq!(
            toast_success(CopyKind::WindowTitle, 1),
            "Copied window title"
        );
        assert_eq!(toast_success(CopyKind::Host, 1), "Copied host");
        assert_eq!(toast_success(CopyKind::Text, 1), "Copied text");
        assert_eq!(toast_success(CopyKind::Text, 3), "Copied 3 lines");
        assert_eq!(toast_success(CopyKind::Items, 4), "Copied 4 items");
    }

    #[test]
    fn exit_messages_map_codes() {
        assert_eq!(
            exit_message(EXIT_NO_PROTOCOL),
            "clipboard not supported by compositor"
        );
        assert_eq!(
            exit_message(EXIT_NO_SEAT),
            "clipboard not supported by compositor"
        );
        assert_eq!(
            exit_message(EXIT_NO_DISPLAY),
            "clipboard unavailable: cannot connect to Wayland display"
        );
        assert_eq!(exit_message(EXIT_TOO_LARGE), "clipboard payload too large");
        assert_eq!(exit_message(EXIT_PROTOCOL), "clipboard failed (exit 5)");
        assert_eq!(exit_message(EXIT_OTHER), "clipboard failed (exit 1)");
    }

    #[test]
    fn strip_window_markers_only_strips_leading_prefixes() {
        assert_eq!(strip_window_markers("\u{25cf} Firefox"), "Firefox");
        assert_eq!(strip_window_markers("\u{25cf} [min] Firefox"), "Firefox");
        assert_eq!(strip_window_markers("[min] [full] x"), "x");
        assert_eq!(strip_window_markers("[full] x"), "x");
        assert_eq!(
            strip_window_markers("plain [min] later"),
            "plain [min] later"
        );
        assert_eq!(strip_window_markers("[min]title"), "[min]title");
        assert_eq!(
            window_title(&window_entry("\u{25cf} Firefox"), None),
            "Firefox"
        );
        assert_eq!(
            window_title(&window_entry("\u{25cf} Firefox"), Some("Raw")),
            "Raw"
        );
    }

    #[test]
    fn entry_payload_covers_each_mode() {
        let (text, kind) = entry_payload(&dmenu_entry("row", 7), None).unwrap();
        assert_eq!((text.as_str(), kind), ("row", CopyKind::Text));
        let (text, kind) =
            entry_payload(&media_entry("/tmp/a.png", ModeId::Images, false), None).unwrap();
        assert_eq!((text.as_str(), kind), ("/tmp/a.png", CopyKind::Path));
        let (text, kind) =
            entry_payload(&media_entry("/tmp/dir", ModeId::Filebrowser, true), None).unwrap();
        assert_eq!((text.as_str(), kind), ("/tmp/dir", CopyKind::Path));
        let mut fallback = dmenu_entry("x", 0);
        fallback.origin = ModeId::Filebrowser;
        fallback.action = Action::OpenDirectory(PathBuf::from("/tmp/dir"));
        assert_eq!(
            entry_payload(&fallback, None),
            Some(("/tmp/dir".to_string(), CopyKind::Path))
        );
        let (text, kind) = entry_payload(
            &command_entry(ModeId::Drun, "/usr/bin/my app", &["--flag", "it's", ""]),
            None,
        )
        .unwrap();
        assert_eq!(kind, CopyKind::Command);
        assert_eq!(
            text,
            format!(
                "{} --flag {} {}",
                crate::wallpaper::shell_quote("/usr/bin/my app"),
                crate::wallpaper::shell_quote("it's"),
                crate::wallpaper::shell_quote("")
            )
        );
        let (text, kind) =
            entry_payload(&command_entry(ModeId::Run, "/usr/bin/tool", &[]), None).unwrap();
        assert_eq!((text.as_str(), kind), ("/usr/bin/tool", CopyKind::Command));
        let mut ssh = command_entry(ModeId::Ssh, "ssh", &["host.example"]);
        ssh.text = "host.example".to_string();
        assert_eq!(
            entry_payload(&ssh, None),
            Some(("host.example".to_string(), CopyKind::Host))
        );
        assert_eq!(
            entry_payload(&window_entry("\u{25cf} [min] Firefox"), Some("Firefox")),
            Some(("Firefox".to_string(), CopyKind::WindowTitle))
        );
        assert_eq!(
            entry_payload(&window_entry("\u{25cf} [min] Firefox"), None),
            Some(("Firefox".to_string(), CopyKind::WindowTitle))
        );
        assert_eq!(
            entry_payload(&command_entry(ModeId::Drun, "app", &["x"]), None),
            Some(("app x".to_string(), CopyKind::Command))
        );
        assert_eq!(
            entry_payload(&media_entry("/tmp/img.png", ModeId::Images, false), None),
            Some(("/tmp/img.png".to_string(), CopyKind::Path))
        );
    }

    #[test]
    fn template_command_line_keeps_shell_raw_and_quotes_args() {
        assert_eq!(
            template_command_line(&CommandTemplate::Shell("mpv {path}".to_string())),
            "mpv {path}"
        );
        assert_eq!(
            template_command_line(&CommandTemplate::Args(vec![
                "mpv".to_string(),
                "a b".to_string(),
            ])),
            "mpv 'a b'"
        );
    }

    #[test]
    fn payload_for_dmenu_applies_index_and_accept_nth() {
        let app = make_app(ModeId::Dmenu, vec![dmenu_entry("alpha", 3)]);
        assert_eq!(
            payload_for(&app, None).unwrap(),
            CopyPayload {
                text: "alpha".to_string(),
                kind: CopyKind::Text,
                count: 1,
            }
        );
        let settings = Settings {
            index_output: true,
            ..Settings::default()
        };
        let app = App::new(ModeId::Dmenu, vec![dmenu_entry("alpha", 3)], settings);
        assert_eq!(payload_for(&app, None).unwrap().text, "3");
        let settings = Settings {
            index_output: true,
            accept_nth: Some(2),
            ..Settings::default()
        };
        let app = App::new(
            ModeId::Dmenu,
            vec![dmenu_entry("one two three", 9)],
            settings,
        );
        assert_eq!(payload_for(&app, None).unwrap().text, "two");
    }

    #[test]
    fn payload_for_custom_input_mirrors_accept_rules() {
        let mut app = make_app(ModeId::Dmenu, Vec::new());
        app.insert_text("typed value");
        assert_eq!(
            payload_for(&app, None).unwrap(),
            CopyPayload {
                text: "typed value".to_string(),
                kind: CopyKind::Text,
                count: 1,
            }
        );
        let settings = Settings {
            only_match: true,
            ..Settings::default()
        };
        let mut app = App::new(ModeId::Dmenu, Vec::new(), settings);
        app.insert_text("typed");
        assert_eq!(payload_for(&app, None), Err(CopyProblem::NothingToCopy));
        let settings = Settings {
            accept_nth: Some(2),
            ..Settings::default()
        };
        let mut app = App::new(ModeId::Dmenu, Vec::new(), settings);
        app.insert_text("one two three");
        assert_eq!(payload_for(&app, None).unwrap().text, "two");
    }

    #[test]
    fn payload_for_multi_select_orders_by_row_order() {
        // Rows keep entry order (b source 1, a source 0); Ctrl+C follows the
        // visible row order, not the source index (matches Enter's batch).
        let mut app = make_app(
            ModeId::Dmenu,
            vec![dmenu_entry("b", 1), dmenu_entry("a", 0)],
        );
        app.multi_select = true;
        app.marked.insert(0);
        app.marked.insert(1);
        let payload = payload_for(&app, None).unwrap();
        assert_eq!(payload.kind, CopyKind::Text);
        assert_eq!(payload.count, 2);
        assert_eq!(payload.text, "b\na");
        assert_eq!(toast_success(payload.kind, payload.count), "Copied 2 lines");
    }

    #[test]
    fn payload_for_multi_select_follows_filtered_row_order() {
        let mut app = make_app(
            ModeId::Drun,
            vec![
                command_entry(ModeId::Drun, "alpha", &[]),
                command_entry(ModeId::Drun, "beta", &[]),
                command_entry(ModeId::Drun, "alpine", &[]),
            ],
        );
        app.multi_select = true;
        app.marked.insert(0);
        app.marked.insert(2);
        // Filter narrows rows to alpha/alpine; they are returned in the row
        // order the user sees, not the source_index order.
        assert!(app.insert_text("alp"));
        let expected: Vec<String> = app
            .rows
            .iter()
            .filter(|row| app.marked.contains(&row.entry))
            .map(|row| app.entries[row.entry].text.clone())
            .collect();
        assert_eq!(expected.len(), 2);
        let payload = payload_for(&app, None).unwrap();
        let lines: Vec<String> = payload.text.lines().map(str::to_string).collect();
        assert_eq!(lines, expected);
    }

    #[test]
    fn payload_for_multi_select_browser_paths() {
        let mut app = make_app(
            ModeId::Filebrowser,
            vec![
                media_entry("/tmp/a.png", ModeId::Filebrowser, false),
                media_entry("/tmp/dir", ModeId::Filebrowser, true),
            ],
        );
        app.multi_select = true;
        app.marked.insert(0);
        app.marked.insert(1);
        let payload = payload_for(&app, None).unwrap();
        assert_eq!(payload.kind, CopyKind::Path);
        assert_eq!(payload.count, 2);
        assert_eq!(payload.text, "/tmp/a.png\n/tmp/dir");
        assert_eq!(toast_success(payload.kind, payload.count), "Copied 2 paths");
    }

    #[test]
    fn payload_for_mixed_combi_selection_reports_items() {
        let mut entries = vec![
            command_entry(ModeId::Drun, "firefox", &[]),
            media_entry("/tmp/a.png", ModeId::Images, false),
            window_entry("\u{25cf} Firefox"),
        ];
        for (index, entry) in entries.iter_mut().enumerate() {
            entry.source_index = index;
        }
        let mut app = make_app(ModeId::Combi, entries);
        app.multi_select = true;
        app.marked.insert(0);
        app.marked.insert(1);
        app.marked.insert(2);
        let payload = payload_for(&app, Some("Raw Title")).unwrap();
        assert_eq!(payload.kind, CopyKind::Items);
        assert_eq!(payload.count, 3);
        // Combi rows sort by lowercase text when the query is empty, so the
        // marked payload follows row order, not source order.
        assert_eq!(payload.text, "/tmp/a.png\nfirefox\nRaw Title");
        assert_eq!(toast_success(payload.kind, payload.count), "Copied 3 items");
    }

    #[test]
    fn payload_for_window_and_script_modes() {
        let app = make_app(
            ModeId::Window,
            vec![window_entry("\u{25cf} [full] Firefox")],
        );
        let payload = payload_for(&app, Some("Firefox Raw")).unwrap();
        assert_eq!(payload.text, "Firefox Raw");
        assert_eq!(payload.kind, CopyKind::WindowTitle);
        let payload = payload_for(&app, None).unwrap();
        assert_eq!(payload.text, "Firefox");

        let mut script_entry = dmenu_entry("selected row", 4);
        script_entry.origin = ModeId::Script;
        let app = make_app(ModeId::Script, vec![script_entry]);
        let payload = payload_for(&app, None).unwrap();
        assert_eq!(payload.text, "selected row");
        assert_eq!(payload.kind, CopyKind::Text);
    }

    #[test]
    fn payload_for_reports_nothing_and_too_large() {
        let app = make_app(ModeId::Drun, Vec::new());
        assert_eq!(payload_for(&app, None), Err(CopyProblem::NothingToCopy));
        let huge = "x".repeat(MAX_CLIPBOARD_BYTES + 1);
        let app = make_app(ModeId::Dmenu, vec![dmenu_entry(&huge, 0)]);
        assert_eq!(payload_for(&app, None), Err(CopyProblem::TooLarge));
        assert!(payload_lines(&app, None).is_none());
    }

    #[test]
    fn payload_lines_matches_payload_for() {
        let mut app = make_app(
            ModeId::Dmenu,
            vec![dmenu_entry("b", 1), dmenu_entry("a", 0)],
        );
        app.multi_select = true;
        app.marked.insert(0);
        app.marked.insert(1);
        let (kind, lines) = payload_lines(&app, None).unwrap();
        assert_eq!(kind, CopyKind::Text);
        assert_eq!(lines, vec!["b".to_string(), "a".to_string()]);
    }

    #[test]
    fn owner_state_machine_transitions() {
        let s = OwnerState::Publishing { own_seen: false };
        let s = on_event(s, OwnerEvent::Selection(true)).unwrap();
        assert_eq!(s, OwnerState::Publishing { own_seen: true });
        let s = finish_publish(s);
        assert_eq!(s, OwnerState::Published { own_seen: true });
        assert_eq!(
            on_event(s, OwnerEvent::Selection(true)),
            Some(OwnerState::Done(EXIT_OK))
        );
        let s = finish_publish(OwnerState::Publishing { own_seen: false });
        let s = on_event(s, OwnerEvent::Selection(true)).unwrap();
        assert_eq!(s, OwnerState::Published { own_seen: true });
        assert_eq!(
            on_event(s, OwnerEvent::Selection(true)),
            Some(OwnerState::Done(EXIT_OK))
        );
        assert_eq!(
            on_event(
                OwnerState::Published { own_seen: true },
                OwnerEvent::Selection(false)
            ),
            Some(OwnerState::Done(EXIT_OK))
        );
        for event in [OwnerEvent::Cancelled, OwnerEvent::Finished] {
            assert_eq!(
                on_event(OwnerState::Published { own_seen: true }, event),
                Some(OwnerState::Done(EXIT_OK))
            );
            assert_eq!(
                on_event(OwnerState::Publishing { own_seen: false }, event),
                Some(OwnerState::Done(EXIT_OK))
            );
        }
        for event in [OwnerEvent::Send, OwnerEvent::Primary] {
            assert_eq!(
                on_event(OwnerState::Published { own_seen: true }, event),
                None
            );
            assert_eq!(
                on_event(OwnerState::Publishing { own_seen: false }, event),
                None
            );
        }
    }

    #[test]
    fn read_payload_enforces_cap() {
        let exact = vec![b'x'; MAX_CLIPBOARD_BYTES];
        assert_eq!(
            read_payload(Cursor::new(&exact)).map(|v| v.len()),
            Ok(MAX_CLIPBOARD_BYTES)
        );
        let over = vec![b'x'; MAX_CLIPBOARD_BYTES + 1];
        assert_eq!(read_payload(Cursor::new(&over)), Err(EXIT_TOO_LARGE));
        assert_eq!(read_payload(Cursor::new(b"abc")), Ok(b"abc".to_vec()));
    }

    #[test]
    fn clipboard_copy_rejects_oversize_before_spawning() {
        let mut clipboard = Clipboard::new();
        let huge = "x".repeat(MAX_CLIPBOARD_BYTES + 1);
        assert!(clipboard.copy(&huge).is_err());
        assert!(clipboard.poll_exit().is_none());
    }

    #[test]
    fn writer_threads_are_capped() {
        use std::os::fd::{FromRawFd, IntoRawFd, OwnedFd};
        // A payload larger than the pipe buffer makes each writer block until
        // the read end is drained, so the cap can be observed deterministically.
        let owner = Owner::new(vec![b'x'; 1024 * 1024]);
        let mut readers = Vec::new();
        for _ in 0..(MAX_WRITER_THREADS + 2) {
            let (writer, reader) = std::os::unix::net::UnixStream::pair().unwrap();
            let fd = unsafe { OwnedFd::from_raw_fd(writer.into_raw_fd()) };
            owner.spawn_writer(fd);
            readers.push(reader);
        }
        let mut waited = 0;
        while WRITER_THREADS.load(Ordering::Acquire) < MAX_WRITER_THREADS && waited < 200 {
            thread::sleep(std::time::Duration::from_millis(5));
            waited += 1;
        }
        assert_eq!(WRITER_THREADS.load(Ordering::Acquire), MAX_WRITER_THREADS);
        // Closing the readers unblocks the writers (EPIPE) and they release
        // their slots again.
        drop(readers);
        let mut waited = 0;
        while WRITER_THREADS.load(Ordering::Acquire) != 0 && waited < 400 {
            thread::sleep(std::time::Duration::from_millis(5));
            waited += 1;
        }
        assert_eq!(WRITER_THREADS.load(Ordering::Acquire), 0);
    }
}
