//! Wayland client runtime: layer-shell surface, inputs, outputs, rendering.

use crate::app::{App, DmenuItem, InPlaceAction, Outcome, Selection};
use crate::config::{Anchor, Colors, CommandTemplate, ImagesConfig, Layout, Margins};
use crate::dmenu::DmenuBatch;
use crate::drun;
use crate::entry::{Action, Entry, ModeId};
use crate::hit::{self, FrameLayout, Hit};
use crate::keybind::{self, Action as KeyAction, Chord, Key as ChordKey, Mods};
use crate::media::scheduler::{ThumbResult, ThumbScheduler};
use crate::media::session::MediaSession;
use crate::pointer::{CursorShape, PointerAction, PointerConfig, PointerOutput, PointerState};
use crate::script::{self, ScriptOutput};
use crate::shm::{self, ShmBuffer};
use crate::text;
use crate::text::FontSet;
use crate::ui::{compute_geometry, geometry_for_size, ImageLayout, Renderer};
use calloop::channel::Channel;
use calloop::EventLoop;
use calloop_wayland_source::WaylandSource;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use wayland_client::delegate_noop;
use wayland_client::protocol::{
    wl_buffer, wl_callback, wl_compositor, wl_keyboard, wl_output, wl_pointer, wl_registry,
    wl_seat, wl_shm, wl_shm_pool, wl_surface,
};
use wayland_client::{event_created_child, Connection, Dispatch, Proxy, QueueHandle, WEnum};
use wayland_protocols::ext::foreign_toplevel_list::v1::client::{
    ext_foreign_toplevel_handle_v1, ext_foreign_toplevel_list_v1,
};
use wayland_protocols::wp::cursor_shape::v1::client::{
    wp_cursor_shape_device_v1, wp_cursor_shape_manager_v1,
};
use wayland_protocols::wp::fractional_scale::v1::client::{
    wp_fractional_scale_manager_v1, wp_fractional_scale_v1,
};
use wayland_protocols::wp::viewporter::client::{wp_viewport, wp_viewporter};
use wayland_protocols::xdg::xdg_output::zv1::client::{zxdg_output_manager_v1, zxdg_output_v1};
use wayland_protocols_wlr::foreign_toplevel::v1::client::{
    zwlr_foreign_toplevel_handle_v1, zwlr_foreign_toplevel_manager_v1,
};
use wayland_protocols_wlr::layer_shell::v1::client::{zwlr_layer_shell_v1, zwlr_layer_surface_v1};
use xkbcommon::xkb;

const DEFAULT_OUTPUT_LOGICAL: (f32, f32) = (1920.0, 1080.0);
const MAX_BUFFERS_PER_SIZE: usize = 3;

#[derive(Debug)]
pub enum WindowOutcome {
    Accept {
        selection: Selection,
        exit_code: i32,
    },
    Cancelled,
    Navigate(PathBuf),
    /// Tab/Shift+Tab requested the next/previous configured mode.
    SwitchMode {
        forward: bool,
    },
    /// Tab click requested the configured mode at this index.
    SwitchModeIndex(usize),
}

/// Image engine pieces handed to a window by the caller.
pub struct MediaSetup {
    pub scheduler: ThumbScheduler,
    pub channel: Channel<ThumbResult>,
    pub config: ImagesConfig,
}

struct OutputState {
    index: usize,
    output: wl_output::WlOutput,
    _xdg_output: Option<zxdg_output_v1::ZxdgOutputV1>,
    name: Option<String>,
    logical_size: Option<(i32, i32)>,
    mode_size: Option<(i32, i32)>,
    scale: i32,
}

#[derive(Clone)]
struct KeyInput {
    keycode: u32,
    text: String,
    mods: Mods,
    chord: Option<Chord>,
}

#[derive(Debug)]
struct WlrToplevel {
    key: String,
    handle: zwlr_foreign_toplevel_handle_v1::ZwlrForeignToplevelHandleV1,
    title: Option<String>,
    app_id: Option<String>,
    states: Vec<u32>,
}

#[derive(Debug)]
struct ExtToplevel {
    key: String,
    handle: ext_foreign_toplevel_handle_v1::ExtForeignToplevelHandleV1,
    title: Option<String>,
    app_id: Option<String>,
    identifier: Option<String>,
}

/// Window mode action requested from the compositor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WindowRequest {
    Activate,
    Close,
    Minimize,
}

impl WindowRequest {
    fn verb(self) -> &'static str {
        match self {
            Self::Activate => "activation",
            Self::Close => "close",
            Self::Minimize => "minimize",
        }
    }
}

/// In-process most-recently-used order of window keys, most recent first.
/// `wlr` keys are `"wlr:{n}"`, `ext` keys are `"ext:{n}"`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct WindowMru(Vec<String>);

impl WindowMru {
    fn touch(&mut self, key: &str) {
        self.0.retain(|item| item != key);
        self.0.insert(0, key.to_string());
    }

    fn remove(&mut self, key: &str) {
        self.0.retain(|item| item != key);
    }

    fn clear(&mut self) {
        self.0.clear();
    }

    fn rank(&self, key: &str) -> usize {
        self.0
            .iter()
            .position(|item| item == key)
            .unwrap_or(self.0.len())
    }
}

/// Pure snapshot of one toplevel used to build window-mode rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WindowInfo {
    pub key: String,
    pub title: Option<String>,
    pub app_id: Option<String>,
    pub active: bool,
    pub minimized: bool,
    pub fullscreen: bool,
}

/// Fallback chain for window icons: exact app_id, app_id without `.desktop`,
/// last dot-separated segment, then the generic executable icon. Keys in
/// `icons` are lowercase (see `drun::icon_map_from_records`).
pub(crate) fn lookup_window_icon(icons: &HashMap<String, String>, app_id: &str) -> String {
    const FALLBACK: &str = "application-x-executable";
    let app_id = app_id.trim();
    if app_id.is_empty() {
        return FALLBACK.to_string();
    }
    let lookup = |key: &str| {
        let key = key.to_lowercase();
        (!key.is_empty())
            .then(|| icons.get(&key))
            .flatten()
            .cloned()
    };
    if let Some(icon) = lookup(app_id) {
        return icon;
    }
    if let Some(stem) = app_id.strip_suffix(".desktop") {
        if let Some(icon) = lookup(stem) {
            return icon;
        }
    }
    if let Some(segment) = app_id.rsplit('.').next() {
        if let Some(icon) = lookup(segment) {
            return icon;
        }
    }
    FALLBACK.to_string()
}

/// Map a window request failure to its user-facing message without needing
/// Wayland proxies, so the strings are unit-testable.
fn window_request_error(
    kind: WindowRequest,
    in_wlr: bool,
    in_ext: bool,
    seat_available: bool,
) -> Option<String> {
    if in_wlr {
        return (kind == WindowRequest::Activate && !seat_available)
            .then(|| "no wl_seat available to activate the window".to_string());
    }
    if in_ext {
        return Some(format!(
            "window {} requires zwlr_foreign_toplevel_manager_v1; this compositor exposes only ext-foreign-toplevel-list-v1",
            kind.verb()
        ));
    }
    Some("the selected window is no longer available".to_string())
}

#[derive(Debug, Clone)]
enum ScriptRequestKind {
    Initial,
    Selection,
    Custom(String),
}

pub struct Runtime {
    conn: Connection,
    qh: QueueHandle<Runtime>,
    app: App,
    layout: Layout,
    colors: Colors,
    font: Arc<FontSet>,

    compositor: Option<wl_compositor::WlCompositor>,
    shm: Option<wl_shm::WlShm>,
    _seat: Option<wl_seat::WlSeat>,
    layer_shell: Option<zwlr_layer_shell_v1::ZwlrLayerShellV1>,
    xdg_output_manager: Option<zxdg_output_manager_v1::ZxdgOutputManagerV1>,
    fractional_manager: Option<wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1>,
    viewporter: Option<wp_viewporter::WpViewporter>,
    outputs: Vec<OutputState>,

    surface: Option<wl_surface::WlSurface>,
    layer_surface: Option<zwlr_layer_surface_v1::ZwlrLayerSurfaceV1>,
    fractional: Option<wp_fractional_scale_v1::WpFractionalScaleV1>,
    viewport: Option<wp_viewport::WpViewport>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<wl_pointer::WlPointer>,
    pointer_state: PointerState,
    /// Serial of the latest `wl_pointer.enter` event; required by
    /// `wp_cursor_shape_device_v1.set_shape`.
    pointer_enter_serial: Option<u32>,
    /// Whether the pointer is currently inside our surface (between Enter and
    /// Leave); used to refresh hover after layout changes.
    pointer_inside: bool,
    cursor_shape_manager: Option<wp_cursor_shape_manager_v1::WpCursorShapeManagerV1>,
    cursor_device: Option<wp_cursor_shape_device_v1::WpCursorShapeDeviceV1>,

    xkb_context: xkb::Context,
    _xkb_keymap: Option<xkb::Keymap>,
    xkb_state: Option<xkb::State>,

    target_output: Option<usize>,
    entered_output: Option<usize>,
    preferred_scale: f32,

    requested_size: (u32, u32),
    configured_size: Option<(u32, u32)>,
    renderer: Option<Renderer>,
    buffers: Vec<ShmBuffer>,
    next_buffer_id: u64,
    last_frame: Option<Vec<u8>>,
    last_frame_size: (u32, u32),

    repeat_rate: i32,
    repeat_delay: i32,
    repeat_key: Option<KeyInput>,
    repeat_next: Option<Instant>,

    dirty: bool,
    frame_callback: Option<wl_callback::WlCallback>,
    running: bool,
    outcome: Option<WindowOutcome>,
    fatal_error: Option<String>,
    ready_fd: Option<i32>,
    ready_notified: bool,
    first_frame_committed: bool,
    media: Option<MediaSession>,
    image_layout: ImageLayout,
    window_mode: bool,
    window_mru: WindowMru,
    window_icons: HashMap<String, String>,
    wlr_toplevel_manager: Option<zwlr_foreign_toplevel_manager_v1::ZwlrForeignToplevelManagerV1>,
    wlr_toplevels: Vec<WlrToplevel>,
    ext_toplevel_list: Option<ext_foreign_toplevel_list_v1::ExtForeignToplevelListV1>,
    ext_toplevels: Vec<ExtToplevel>,
    window_counter: u64,
    script_command: Option<CommandTemplate>,
    script_rx: Option<mpsc::Receiver<Result<ScriptOutput, String>>>,
    script_kind: Option<ScriptRequestKind>,
    script_last_info: Option<String>,
    /// Opaque state from the script's `data` header, exported to every
    /// subsequent invocation as ROFI_DATA/FOTO_DATA.
    script_data: Option<String>,
    /// Clipboard selection-owner helper process (latest copy wins).
    clipboard: crate::clipboard::Clipboard,
    /// Optimistic toast correction window while the helper starts up.
    clipboard_grace: Option<ClipboardGrace>,
    /// Deadline after which the transient status toast expires.
    status_until: Option<Instant>,
    /// Registry flags: the compositor advertises a data-control manager.
    ext_data_control: bool,
    wlr_data_control: bool,
    /// Slideshow wallpaper apply: one outstanding worker at a time.
    slideshow_rx: Option<mpsc::Receiver<Result<PathBuf, String>>>,
    slideshow_outstanding: Option<PathBuf>,
}

/// Pending fast-failure check for a freshly spawned clipboard helper.
#[derive(Debug, Clone, Copy)]
struct ClipboardGrace {
    deadline: Instant,
}

impl Runtime {
    fn new(
        conn: Connection,
        qh: QueueHandle<Runtime>,
        app: App,
        layout: Layout,
        colors: Colors,
        image_layout: ImageLayout,
    ) -> Result<Self, String> {
        let font = text::load_font_set(&layout.font, &layout.font_fallback)?;
        let ready_fd = std::env::var("FOTO_READY_FD")
            .ok()
            .and_then(|value| value.parse::<i32>().ok());
        let window_mode = app.mode == ModeId::Window;
        let window_icons = if window_mode {
            drun::default_icon_map()
        } else {
            HashMap::new()
        };
        let script_command = app.script_command.clone();
        let pointer_config = PointerConfig::from(app.mouse);
        Ok(Runtime {
            conn,
            qh,
            app,
            layout,
            colors,
            font,
            compositor: None,
            shm: None,
            _seat: None,
            layer_shell: None,
            xdg_output_manager: None,
            fractional_manager: None,
            viewporter: None,
            outputs: Vec::new(),
            surface: None,
            layer_surface: None,
            fractional: None,
            viewport: None,
            keyboard: None,
            pointer: None,
            pointer_state: PointerState::new(pointer_config),
            pointer_enter_serial: None,
            pointer_inside: false,
            cursor_shape_manager: None,
            cursor_device: None,
            xkb_context: xkb::Context::new(xkb::CONTEXT_NO_FLAGS),
            _xkb_keymap: None,
            xkb_state: None,
            target_output: None,
            entered_output: None,
            preferred_scale: 0.0,
            requested_size: (0, 0),
            configured_size: None,
            renderer: None,
            buffers: Vec::new(),
            next_buffer_id: 1,
            last_frame: None,
            last_frame_size: (0, 0),
            repeat_rate: 25,
            repeat_delay: 600,
            repeat_key: None,
            repeat_next: None,
            dirty: true,
            frame_callback: None,
            running: true,
            outcome: None,
            fatal_error: None,
            ready_fd,
            ready_notified: false,
            first_frame_committed: false,
            media: None,
            image_layout,
            window_mode,
            window_mru: WindowMru::default(),
            window_icons,
            wlr_toplevel_manager: None,
            wlr_toplevels: Vec::new(),
            ext_toplevel_list: None,
            ext_toplevels: Vec::new(),
            window_counter: 0,
            script_command,
            script_rx: None,
            script_kind: None,
            script_last_info: None,
            script_data: None,
            clipboard: crate::clipboard::Clipboard::new(),
            clipboard_grace: None,
            status_until: None,
            ext_data_control: false,
            wlr_data_control: false,
            slideshow_rx: None,
            slideshow_outstanding: None,
        })
    }

    fn handle_global(
        &mut self,
        registry: &wl_registry::WlRegistry,
        name: u32,
        interface: &str,
        version: u32,
        qh: &QueueHandle<Runtime>,
    ) {
        match interface {
            "wl_compositor" => {
                let compositor: wl_compositor::WlCompositor =
                    registry.bind(name, version.min(4), qh, ());
                self.compositor = Some(compositor);
            }
            "wl_shm" => {
                let shm: wl_shm::WlShm = registry.bind(name, version.min(1), qh, ());
                self.shm = Some(shm);
            }
            "wl_seat" => {
                let seat: wl_seat::WlSeat = registry.bind(name, version.min(5), qh, ());
                self._seat = Some(seat);
            }
            "zwlr_layer_shell_v1" => {
                let shell: zwlr_layer_shell_v1::ZwlrLayerShellV1 =
                    registry.bind(name, version.min(4), qh, ());
                self.layer_shell = Some(shell);
            }
            "zxdg_output_manager_v1" => {
                let manager: zxdg_output_manager_v1::ZxdgOutputManagerV1 =
                    registry.bind(name, version.min(3), qh, ());
                self.xdg_output_manager = Some(manager);
            }
            "wp_fractional_scale_manager_v1" => {
                let manager: wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1 =
                    registry.bind(name, version.min(1), qh, ());
                self.fractional_manager = Some(manager);
            }
            "wp_viewporter" => {
                let viewporter: wp_viewporter::WpViewporter =
                    registry.bind(name, version.min(1), qh, ());
                self.viewporter = Some(viewporter);
            }
            "wp_cursor_shape_manager_v1" => {
                let manager: wp_cursor_shape_manager_v1::WpCursorShapeManagerV1 =
                    registry.bind(name, version.min(2), qh, ());
                self.cursor_shape_manager = Some(manager);
            }
            "wl_output" => {
                let index = self.outputs.len();
                let output: wl_output::WlOutput = registry.bind(name, version.min(4), qh, index);
                self.outputs.push(OutputState {
                    index,
                    output,
                    _xdg_output: None,
                    name: None,
                    logical_size: None,
                    mode_size: None,
                    scale: 1,
                });
            }
            "zwlr_foreign_toplevel_manager_v1" if self.window_mode => {
                let manager: zwlr_foreign_toplevel_manager_v1::ZwlrForeignToplevelManagerV1 =
                    registry.bind(name, version.min(3), qh, ());
                self.wlr_toplevel_manager = Some(manager);
            }
            "ext_foreign_toplevel_list_v1" if self.window_mode => {
                let list: ext_foreign_toplevel_list_v1::ExtForeignToplevelListV1 =
                    registry.bind(name, version.min(1), qh, ());
                self.ext_toplevel_list = Some(list);
            }
            // Clipboard helpers are spawned per copy (--clipboard-owner); the
            // window only needs to know whether a data-control protocol exists.
            "ext_data_control_manager_v1" => self.ext_data_control = true,
            "zwlr_data_control_manager_v1" => self.wlr_data_control = true,
            _ => {}
        }
    }

    fn after_globals(&mut self) -> Result<(), String> {
        if self.compositor.is_none() {
            return Err("compositor does not provide wl_compositor".to_string());
        }
        if self.shm.is_none() {
            return Err("compositor does not provide wl_shm".to_string());
        }
        if self.layer_shell.is_none() {
            return Err("compositor does not support zwlr_layer_shell_v1".to_string());
        }
        if let Some(manager) = self.xdg_output_manager.clone() {
            let qh = self.qh.clone();
            for i in 0..self.outputs.len() {
                let output = self.outputs[i].output.clone();
                let index = self.outputs[i].index;
                let xdg = manager.get_xdg_output(&output, &qh, index);
                self.outputs[i]._xdg_output = Some(xdg);
            }
        }
        Ok(())
    }

    fn sizing_output_index(&self) -> Option<usize> {
        self.target_output.or(self.entered_output).or_else(|| {
            if self.outputs.len() == 1 {
                Some(self.outputs[0].index)
            } else {
                None
            }
        })
    }

    fn output_state(&self, index: usize) -> Option<&OutputState> {
        self.outputs.iter().find(|o| o.index == index)
    }

    fn output_logical_size(&self, index: usize) -> Option<(f32, f32)> {
        let output = self.output_state(index)?;
        if let Some((width, height)) = output.logical_size {
            return Some((width as f32, height as f32));
        }
        if let Some((width, height)) = output.mode_size {
            let scale = output.scale.max(1) as f32;
            return Some((width as f32 / scale, height as f32 / scale));
        }
        None
    }

    fn sizing_output_dims(&self) -> Option<(f32, f32)> {
        self.sizing_output_index()
            .and_then(|index| self.output_logical_size(index))
    }

    fn sizing_output_scale(&self) -> i32 {
        self.sizing_output_index()
            .and_then(|index| self.output_state(index))
            .map(|output| output.scale.max(1))
            .unwrap_or(1)
    }

    fn resolve_target_output(&self) -> Result<Option<usize>, String> {
        let Some(name) = &self.layout.output else {
            return Ok(None);
        };
        if let Some(output) = self
            .outputs
            .iter()
            .find(|output| output.name.as_deref() == Some(name.as_str()))
        {
            return Ok(Some(output.index));
        }
        let available: Vec<String> = self
            .outputs
            .iter()
            .map(|output| {
                output
                    .name
                    .clone()
                    .unwrap_or_else(|| format!("#{}", output.index))
            })
            .collect();
        Err(format!(
            "output '{name}' not found (available: {})",
            if available.is_empty() {
                "none".to_string()
            } else {
                available.join(", ")
            }
        ))
    }

    fn create_surface(&mut self) -> Result<(), String> {
        let compositor = self
            .compositor
            .clone()
            .ok_or_else(|| "wl_compositor is unavailable".to_string())?;
        let layer_shell = self
            .layer_shell
            .clone()
            .ok_or_else(|| "zwlr_layer_shell_v1 is unavailable".to_string())?;
        let target = self.resolve_target_output()?;
        self.target_output = target;
        let surface = compositor.create_surface(&self.qh, ());
        let target_proxy =
            target.and_then(|index| self.output_state(index).map(|o| o.output.clone()));
        let layer = layer_shell.get_layer_surface(
            &surface,
            target_proxy.as_ref(),
            zwlr_layer_shell_v1::Layer::Overlay,
            "foto".to_string(),
            &self.qh,
            (),
        );

        if let (Some(manager), Some(_)) =
            (self.fractional_manager.clone(), self.viewporter.as_ref())
        {
            self.fractional = Some(manager.get_fractional_scale(&surface, &self.qh, ()));
        }
        if let Some(viewporter) = self.viewporter.clone() {
            self.viewport = Some(viewporter.get_viewport(&surface, &self.qh, ()));
        }

        layer.set_keyboard_interactivity(zwlr_layer_surface_v1::KeyboardInteractivity::Exclusive);
        // Do not use -1: some compositors (e.g. niri) extend a -1 exclusive
        // zone surface to every anchored edge, ignoring the requested size.
        layer.set_exclusive_zone(0);
        let (anchors, top, right, bottom, left) =
            layer_anchor(self.layout.anchor, &self.layout.margins);
        layer.set_anchor(anchors);
        layer.set_margin(top, right, bottom, left);

        let (output_w, output_h) = self.sizing_output_dims().unwrap_or(DEFAULT_OUTPUT_LOGICAL);
        let geo = compute_geometry(&self.layout, output_w, output_h);
        let size = (
            geo.logical_w.round().max(1.0) as u32,
            geo.logical_h.round().max(1.0) as u32,
        );
        layer.set_size(size.0, size.1);
        self.requested_size = size;
        self.configured_size = None;
        self.surface = Some(surface.clone());
        self.layer_surface = Some(layer);
        surface.commit();
        self.dirty = true;
        if std::env::var_os("FOTO_DEBUG").is_some() {
            eprintln!(
                "foto: create_surface requested {}x{} anchors={anchors:?} output={output_w}x{output_h}",
                size.0, size.1
            );
        }
        Ok(())
    }

    fn acquire_buffer(&mut self, shm: &wl_shm::WlShm, width: u32, height: u32) -> Option<usize> {
        for buffer in &mut self.buffers {
            if buffer.width != width || buffer.height != height {
                buffer.retired = true;
            }
        }
        let mut index = 0usize;
        while index < self.buffers.len() {
            let remove = {
                let buffer = &self.buffers[index];
                !buffer.busy && (buffer.retired || buffer.width != width || buffer.height != height)
            };
            if remove {
                let buffer = self.buffers.remove(index);
                buffer.buffer.destroy();
            } else {
                index += 1;
            }
        }
        if let Some(position) = self.buffers.iter().position(|buffer| {
            !buffer.busy && !buffer.retired && buffer.width == width && buffer.height == height
        }) {
            return Some(position);
        }
        let active_matching = self
            .buffers
            .iter()
            .filter(|buffer| !buffer.retired && buffer.width == width && buffer.height == height)
            .count();
        if active_matching >= MAX_BUFFERS_PER_SIZE {
            return None;
        }
        let id = self.next_buffer_id;
        self.next_buffer_id = self.next_buffer_id.wrapping_add(1);
        let qh = self.qh.clone();
        match shm::create_buffer(shm, &qh, width, height, id) {
            Ok(buffer) => {
                self.buffers.push(buffer);
                Some(self.buffers.len() - 1)
            }
            Err(err) => {
                eprintln!("foto: cannot allocate shared memory buffer: {err}");
                None
            }
        }
    }

    fn on_buffer_release(&mut self, id: u64) {
        if let Some(position) = self.buffers.iter().position(|buffer| buffer.id == id) {
            if self.buffers[position].retired {
                let buffer = self.buffers.remove(position);
                buffer.buffer.destroy();
            } else {
                self.buffers[position].busy = false;
            }
        }
    }

    fn render_if_ready(&mut self) -> Result<(), String> {
        let Some(surface) = self.surface.clone() else {
            return Ok(());
        };
        let Some(layer) = self.layer_surface.clone() else {
            return Ok(());
        };
        let Some(shm) = self.shm.clone() else {
            return Err("wl_shm is unavailable".to_string());
        };

        let (output_w, output_h) = self.sizing_output_dims().unwrap_or(DEFAULT_OUTPUT_LOGICAL);
        let desired_geo = compute_geometry(&self.layout, output_w, output_h);
        let desired_size = (
            desired_geo.logical_w.round().max(1.0) as u32,
            desired_geo.logical_h.round().max(1.0) as u32,
        );
        if desired_size != self.requested_size {
            layer.set_size(desired_size.0, desired_size.1);
            self.requested_size = desired_size;
            surface.commit();
            self.dirty = false;
            return Ok(());
        }
        let Some((actual_w, actual_h)) = self.configured_size else {
            return Ok(());
        };

        let output_scale = self.sizing_output_scale() as f32;
        let fractional_active = self.fractional.is_some() && self.viewport.is_some();
        let scale = if fractional_active {
            if self.preferred_scale > 0.0 {
                self.preferred_scale
            } else {
                output_scale.max(1.0)
            }
        } else {
            output_scale.round().max(1.0)
        };
        let geo = geometry_for_size(&self.layout, actual_w as f32, actual_h as f32);
        let needs_new_renderer = match &self.renderer {
            None => true,
            Some(renderer) => {
                (renderer.logical_w - geo.logical_w).abs() > 0.01
                    || (renderer.logical_h - geo.logical_h).abs() > 0.01
                    || renderer.rows != geo.rows
                    || (renderer.scale - scale).abs() > 1e-4
            }
        };
        if needs_new_renderer {
            let renderer = Renderer::new(
                self.font.clone(),
                &self.layout,
                &self.colors,
                &geo,
                scale,
                self.image_layout,
            )?;
            self.renderer = Some(renderer);
            // The mapping between logical and buffer pixels may have changed.
            self.last_frame = None;
        }
        let (viewport_rows, grid_columns) = match self.renderer.as_ref() {
            Some(renderer) => (
                renderer
                    .media_visible_capacity(&self.app)
                    .unwrap_or(geo.rows),
                renderer.media_grid_columns(&self.app).unwrap_or(0),
            ),
            None => (geo.rows, 0),
        };
        self.app.set_viewport_rows(viewport_rows);
        self.app.set_grid_columns(grid_columns);
        // Keep hover/cursor in sync with the layout that is about to be drawn
        // (rows may have been rebuilt, scrolled or resized without motion).
        self.refresh_pointer();
        if let Some(media) = self.media.as_mut() {
            media.prepare(&self.app, scale, self.layout.preset);
        }
        let (buffer_w, buffer_h) = {
            let renderer = self.renderer.as_ref().expect("renderer was just created");
            (renderer.buffer_w, renderer.buffer_h)
        };
        // Render the current state into the CPU pixmap first. Damage must be
        // computed from the newly rendered frame, never from the previous one.
        {
            let renderer = self.renderer.as_mut().expect("renderer exists");
            let view = self.media.as_ref().map(|media| media.view());
            renderer.render(&self.app, view.as_ref());
        }
        // Compute damage by diffing against the last committed frame. This
        // keeps wl_surface.damage_buffer limited to actually changed pixels
        // for typing, selection movement and resizes.
        let damage = {
            let renderer = self.renderer.as_ref().expect("renderer exists");
            let current = renderer.pixmap.data();
            let size = (renderer.buffer_w, renderer.buffer_h);
            match &self.last_frame {
                Some(previous)
                    if previous.len() == current.len() && self.last_frame_size == size =>
                {
                    damage_rects(previous, current, size.0, size.1)
                }
                _ => vec![(0, 0, size.0 as i32, size.1 as i32)],
            }
        };
        if damage.is_empty() {
            self.dirty = false;
            return Ok(());
        }

        let Some(buffer_index) = self.acquire_buffer(&shm, buffer_w, buffer_h) else {
            // All buffers are in flight. Keep the dirty flag so a buffer release
            // triggers another render attempt.
            self.dirty = true;
            return Ok(());
        };

        {
            let renderer = self.renderer.as_ref().expect("renderer exists");
            let buffer = &mut self.buffers[buffer_index];
            buffer.write_rgba(renderer.pixmap.data())?;
        }

        if fractional_active {
            surface.set_buffer_scale(1);
            if let Some(viewport) = &self.viewport {
                viewport.set_destination(actual_w as i32, actual_h as i32);
            }
        } else {
            surface.set_buffer_scale(scale.round().max(1.0) as i32);
        }
        let buffer_proxy = self.buffers[buffer_index].buffer.clone();
        self.buffers[buffer_index].busy = true;
        surface.attach(Some(&buffer_proxy), 0, 0);
        for (x, y, width, height) in &damage {
            surface.damage_buffer(*x, *y, *width, *height);
        }
        surface.commit();
        if self.frame_callback.is_none() {
            self.frame_callback = Some(surface.frame(&self.qh, ()));
        }
        if let Some(renderer) = self.renderer.as_ref() {
            self.last_frame = Some(renderer.pixmap.data().to_vec());
            self.last_frame_size = (renderer.buffer_w, renderer.buffer_h);
        }
        self.first_frame_committed = true;
        self.dirty = false;
        Ok(())
    }

    fn apply_input(&mut self, input: &KeyInput) -> bool {
        self.app.clear_status();
        if let Some(chord) = input.chord {
            if let Some(action) = self.app.keymap.action_for(&chord) {
                // While the inspect context menu is open every bound action
                // belongs to the menu (Up/Down/Accept/Cancel/ContextMenu are
                // handled by App::handle_action); Custom and mode switching
                // must not fire behind the open menu (Q4).
                if self.app.menu_open() {
                    self.dispatch_key_action(action);
                    return true;
                }
                match action {
                    // Copy never closes the window and works in every mode and
                    // in inspect, including while the context menu is open.
                    KeyAction::Copy => {
                        self.copy_current();
                        return true;
                    }
                    // Plain `s` (no ctrl/alt/super) stays type-to-filter text
                    // outside inspect; a modified or remapped chord dispatches.
                    // Inspect consumes it as the slideshow toggle.
                    KeyAction::Slideshow
                        if !self.app.inspect_active() && !has_command_modifier(&chord) => {}
                    // Inspect-only actions (h/j/k/l/t by default) fall through
                    // to ordinary text input when the inspect view is inactive.
                    action if action.is_inspect_only() && !self.app.inspect_active() => {}
                    KeyAction::Inspect if !self.app.supports_inspect() => {
                        // Fall through to text input so Space can be typed.
                    }
                    KeyAction::ModeNext | KeyAction::ModePrev => {
                        self.app.stop_slideshow();
                        if self.app.cycle_modes {
                            let forward = action == KeyAction::ModeNext;
                            self.outcome = Some(WindowOutcome::SwitchMode { forward });
                            self.running = false;
                            self.repeat_key = None;
                            self.repeat_next = None;
                        }
                        return true;
                    }
                    KeyAction::Custom(_) => {
                        // In dmenu mode custom-1..custom-19 return exit codes
                        // 10..28, printing the selection when there is one.
                        if self.app.mode == ModeId::Dmenu {
                            let selection = match self.app.handle_action(KeyAction::Accept) {
                                Outcome::Accept(selection) => selection,
                                _ => Selection::Dmenu(Vec::new()),
                            };
                            if let KeyAction::Custom(number) = action {
                                self.finish(selection, 9 + number as i32);
                            }
                        } else if self.app.mode.is_browser() {
                            // Run configured custom image action slots in place,
                            // keeping the browser open.
                            if let KeyAction::Custom(number) = action {
                                self.run_custom_slot(number);
                            }
                        }
                        return true;
                    }
                    KeyAction::Accept if self.app.mode == ModeId::Script => {
                        self.handle_script_accept();
                        return true;
                    }
                    KeyAction::AcceptTerminal
                        if self.app.mode == ModeId::Script && !self.app.multi_select =>
                    {
                        // AcceptTerminal otherwise acts like Accept; in script
                        // mode Accept may invoke the custom-input callback.
                        self.handle_script_accept();
                        return true;
                    }
                    // Window management is scoped to window mode and ignored in
                    // inspect: inspect owns its own keys (P2-C). Failure keeps
                    // the launcher open and logs the reason.
                    KeyAction::WindowClose
                        if self.app.mode == ModeId::Window && !self.app.inspect_active() =>
                    {
                        self.close_windows();
                        return true;
                    }
                    KeyAction::WindowMinimize
                        if self.app.mode == ModeId::Window && !self.app.inspect_active() =>
                    {
                        self.minimize_windows();
                        return true;
                    }
                    _ => {
                        self.dispatch_key_action(action);
                        return true;
                    }
                }
            }
        }

        // Inspect mode has no text entry: consume remaining keys. Bound
        // inspect actions (including remapped h/j/k/l/t and Shift+Enter) were
        // already dispatched through the keymap above.
        if self.app.inspect_active() {
            return true;
        }

        if input.chord.map(|chord| chord.key) == Some(ChordKey::Backspace) {
            if self.app.input.is_empty() {
                if let Some(parent) = self.app.parent_directory() {
                    self.navigate(parent);
                    return true;
                }
            }
            if self.app.backspace() {
                self.dirty = true;
            }
            return true;
        }

        if !input.mods.ctrl
            && !input.mods.alt
            && !input.mods.super_
            && !input.text.is_empty()
            && self.app.insert_text(&input.text)
        {
            self.dirty = true;
            return true;
        }
        false
    }

    fn on_key_pressed(&mut self, key: u32) {
        let Some(state) = self.xkb_state.as_ref() else {
            return;
        };
        let code = xkb::Keycode::new(key + 8);
        let sym = state.key_get_one_sym(code).raw();
        let text = state.key_get_utf8(code);
        let mods = keybind::mods_from_state(state);
        let chord = keybind::key_from_event(sym, &text).map(|k| Chord::new(mods, k));
        let input = KeyInput {
            keycode: key,
            text,
            mods,
            chord,
        };
        let handled = self.apply_input(&input);
        if self.running {
            if let Some(state) = self.xkb_state.as_mut() {
                state.update_key(code, xkb::KeyDirection::Down);
            }
            if handled && self.repeat_rate > 0 {
                self.repeat_key = Some(input);
                self.repeat_next =
                    Some(Instant::now() + Duration::from_millis(self.repeat_delay.max(0) as u64));
            }
        }
    }

    fn on_key_released(&mut self, key: u32) {
        if let Some(state) = self.xkb_state.as_mut() {
            state.update_key(xkb::Keycode::new(key + 8), xkb::KeyDirection::Up);
        }
        if self
            .repeat_key
            .as_ref()
            .is_some_and(|repeat| repeat.keycode == key)
        {
            self.repeat_key = None;
            self.repeat_next = None;
        }
    }

    /// Layout of the current frame in buffer pixels, used as the single
    /// geometry source for pointer hit-testing.
    fn frame_layout(&self) -> Option<FrameLayout> {
        self.renderer
            .as_ref()
            .map(|renderer| renderer.frame_layout(&self.app))
    }

    /// Inspect canvas rect plus fitted image size in buffer pixels, derived
    /// from the current frame layout and the preview dimensions recorded by
    /// the last render. Falls back to the canvas size when no preview has been
    /// drawn yet so zoom/pan still operates on the visible image bounds.
    fn inspect_geometry(&self) -> Option<(hit::Rect, (f32, f32))> {
        let layout = self.frame_layout()?;
        let canvas = layout.inspect_canvas?;
        let fit = self
            .renderer
            .as_ref()
            .map(|renderer| renderer.inspect_fit())
            .unwrap_or((0.0, 0.0));
        let fit = if fit.0 > 0.0 && fit.1 > 0.0 {
            fit
        } else {
            (canvas.w, canvas.h)
        };
        Some((canvas, fit))
    }

    /// Surface scale of the current renderer (1.0 before the first frame).
    fn pointer_scale(&self) -> f32 {
        self.renderer
            .as_ref()
            .map(|renderer| renderer.scale)
            .unwrap_or(1.0)
    }

    /// Re-synchronise the pointer state with the current renderer scale and
    /// layout (after a resize, mode switch or row rebuild) without selecting.
    fn refresh_pointer(&mut self) {
        if !self.pointer_inside {
            return;
        }
        if let Some(scale) = self.renderer.as_ref().map(|renderer| renderer.scale) {
            let (x, y) = self.pointer_state.logical;
            self.pointer_state.set_position(x, y, scale);
        }
        let Some(layout) = self.frame_layout() else {
            return;
        };
        // `App::rebuild_rows` clears `hovered` whenever the row list changes
        // (typing a filter, streaming entries). Re-sync the state machine with
        // the app before refreshing so the hover under the pointer is
        // re-established even when the row index did not change.
        let hovered = self.app.hovered;
        self.pointer_state.sync_hover(hovered);
        let out = self.pointer_state.refresh(&layout);
        self.apply_pointer(&out);
    }

    fn pointer_enter(&mut self, x: f64, y: f64, serial: u32) {
        self.pointer_enter_serial = Some(serial);
        self.pointer_inside = true;
        let scale = self.pointer_scale();
        self.pointer_state.reset_for_enter(x, y, scale);
        let Some(layout) = self.frame_layout() else {
            return;
        };
        let out = self.pointer_state.on_enter(&layout, Instant::now());
        self.apply_pointer(&out);
    }

    fn pointer_motion(&mut self, x: f64, y: f64) {
        let scale = self.pointer_scale();
        self.pointer_state.set_position(x, y, scale);
        let Some(layout) = self.frame_layout() else {
            return;
        };
        let out = self.pointer_state.on_motion(&layout, Instant::now());
        self.apply_pointer(&out);
    }

    fn pointer_leave(&mut self) {
        self.pointer_inside = false;
        self.pointer_enter_serial = None;
        self.app.inspect_pointer_release();
        let out = self.pointer_state.on_leave();
        self.apply_pointer(&out);
    }

    fn pointer_left_press(&mut self) {
        let scale = self.pointer_scale();
        let (x, y) = self.pointer_state.logical;
        self.pointer_state.set_position(x, y, scale);
        let Some(layout) = self.frame_layout() else {
            return;
        };
        // A click on the inspect HUD toggles it. Handle it here (after the
        // pointer state machine has recorded the press) because toggling the
        // HUD rebuilds the layout; pointer.rs keeps HUD clicks as a no-op so
        // the pointer state machine stays layout-agnostic.
        let hit = hit::hit_test(
            &layout,
            self.pointer_state.buffer.0,
            self.pointer_state.buffer.1,
        );
        let hud_click =
            self.app.inspect_active() && !self.app.menu_open() && hit == Hit::InspectHud;
        let mods = self.current_mods();
        let out = self
            .pointer_state
            .on_left_press(&layout, Instant::now(), mods);
        self.apply_pointer(&out);
        if hud_click {
            self.app.toggle_hud();
            self.dirty = true;
            self.refresh_pointer();
        }
    }

    fn pointer_left_release(&mut self) {
        let Some(layout) = self.frame_layout() else {
            self.pointer_state.left_down = false;
            self.pointer_state.drag = crate::pointer::Drag::None;
            return;
        };
        let out = self.pointer_state.on_left_release(&layout);
        self.apply_pointer(&out);
    }

    fn pointer_right_press(&mut self) {
        let scale = self.pointer_scale();
        let (x, y) = self.pointer_state.logical;
        self.pointer_state.set_position(x, y, scale);
        let Some(layout) = self.frame_layout() else {
            return;
        };
        let out = self.pointer_state.on_right_press(&layout);
        self.apply_pointer(&out);
    }

    fn pointer_axis(&mut self, value: f64) {
        let Some(layout) = self.frame_layout() else {
            return;
        };
        let out = self.pointer_state.on_axis(&layout, value);
        self.apply_pointer(&out);
    }

    fn pointer_axis_stop(&mut self) {
        let out = self.pointer_state.on_axis_stop();
        self.apply_pointer(&out);
    }

    /// Apply the effects produced by one pointer event. Hover, selection,
    /// scroll and inspect transitions mark the window dirty; the cursor shape
    /// is handed to the compositor only when it actually changed.
    fn apply_pointer(&mut self, out: &PointerOutput) {
        for action in &out.actions {
            match action {
                PointerAction::Hover(row) => {
                    if self.app.set_hovered(*row) {
                        self.dirty = true;
                    }
                }
                PointerAction::Select(row) => {
                    if self.app.select_row_at(*row) {
                        self.dirty = true;
                    }
                }
                PointerAction::ToggleMark(row) => {
                    if self.app.multi_select {
                        // Ctrl+click marks without moving the selection; the
                        // row becomes selected too (Q1: without --multi-select
                        // a modifier click only selects).
                        let dirty = self.app.select_row_at(*row) | self.app.toggle_mark_row(*row);
                        if dirty {
                            self.dirty = true;
                        }
                    } else if self.app.select_row_at(*row) {
                        self.dirty = true;
                    }
                }
                PointerAction::MarkRange(row) => {
                    if self.app.multi_select {
                        let dirty = self.app.select_row_at(*row) | self.app.mark_range_to(*row);
                        if dirty {
                            self.dirty = true;
                        }
                    } else if self.app.select_row_at(*row) {
                        self.dirty = true;
                    }
                }
                PointerAction::Accept(row) => {
                    let selectable = self
                        .app
                        .rows
                        .get(*row)
                        .and_then(|r| self.app.entries.get(r.entry))
                        .is_some_and(|entry| entry.selectable);
                    if crate::pointer::double_click_accepts(self.app.selected, *row, selectable) {
                        self.accept_from_pointer();
                    }
                }
                PointerAction::ContextMenu => {
                    // In inspect the right-click anchor is the buffer-pixel
                    // pointer position; elsewhere ContextMenu stays a no-op.
                    if self.app.inspect_active() {
                        if self.app.menu_open() {
                            self.app.menu_dismiss();
                        } else {
                            let anchor = Some(self.pointer_state.buffer);
                            self.app.open_context_menu(anchor);
                        }
                        self.dirty = true;
                    } else {
                        self.dispatch_key_action(KeyAction::ContextMenu);
                    }
                }
                PointerAction::SwitchMode(index) => {
                    self.outcome = Some(WindowOutcome::SwitchModeIndex(*index));
                    self.running = false;
                    self.repeat_key = None;
                    self.repeat_next = None;
                }
                PointerAction::ScrollRows(delta) => {
                    if self.app.scroll_by(*delta) {
                        self.dirty = true;
                    }
                }
                PointerAction::ScrollTo(scroll) => {
                    if self.app.scroll_to(*scroll) {
                        self.dirty = true;
                    }
                }
                PointerAction::EnterInspect => {
                    if !self.app.inspect_active() {
                        self.app.toggle_inspect();
                        if self.app.inspect_active() {
                            self.dirty = true;
                        }
                    }
                }
                PointerAction::InspectCanvasPress { pos_buf } => {
                    if self.app.inspect_active() {
                        if let Some((canvas, fit)) = self.inspect_geometry() {
                            let now = Instant::now();
                            let slop = crate::app::INSPECT_DOUBLE_CLICK_SLOP
                                * self.pointer_state.scale.max(1.0);
                            let press = self.app.inspect_pointer_press(
                                *pos_buf,
                                now,
                                canvas,
                                fit,
                                self.app.mouse.double_click_ms,
                                slop,
                            );
                            if press == crate::app::InspectPress::DoubleClickReset {
                                self.dirty = true;
                            }
                            self.dirty = true;
                        }
                    }
                }
                PointerAction::InspectWheel { notches, pos_buf } => {
                    if self.app.inspect_active() && !self.app.menu_open() {
                        if let Some((canvas, fit)) = self.inspect_geometry() {
                            // The wheel only zooms over the inspect canvas;
                            // the HUD and the rest of the surface ignore it.
                            let over_canvas = self.frame_layout().is_some_and(|layout| {
                                hit::hit_test(&layout, pos_buf.0, pos_buf.1) == Hit::InspectCanvas
                            });
                            if over_canvas {
                                // PointerState: positive notches = wheel down
                                // (away from the user). Zoom in on wheel up.
                                self.app.inspect_wheel(-*notches, *pos_buf, canvas, fit);
                                self.dirty = true;
                            }
                        }
                    }
                }
                PointerAction::InspectPanMove { pos_buf } => {
                    if self.app.inspect_pan_active() {
                        if let Some((canvas, fit)) = self.inspect_geometry() {
                            if self.app.inspect_pointer_motion(*pos_buf, canvas, fit) {
                                self.dirty = true;
                            }
                        }
                    }
                }
                PointerAction::InspectPanEnd => {
                    self.app.inspect_pointer_release();
                }
                PointerAction::MenuActivate(index) => {
                    let outcome = self.app.menu_activate(Some(*index));
                    self.dirty = true;
                    self.apply_outcome(outcome);
                }
                PointerAction::MenuDismiss => {
                    self.app.menu_dismiss();
                    self.dirty = true;
                }
                PointerAction::MenuHover(index) => {
                    if self.app.menu_set_selected(*index) {
                        self.dirty = true;
                    }
                }
            }
        }
        if out.redraw {
            self.dirty = true;
        }
        if let Some(shape) = out.cursor {
            self.apply_cursor(shape);
        }
    }

    /// Accept the row under the pointer through the same path as Enter,
    /// keeping the script mode's custom-input special case.
    fn accept_from_pointer(&mut self) {
        if self.app.mode == ModeId::Script {
            self.handle_script_accept();
        } else {
            self.dispatch_key_action(KeyAction::Accept);
        }
    }

    /// Dispatch a keymap action exactly like a keyboard press, so pointer
    /// right-click (ContextMenu) and keyboard bindings share one path.
    fn dispatch_key_action(&mut self, action: KeyAction) {
        if self.app.inspect_active() {
            if let Some((canvas, fit)) = self.inspect_geometry() {
                self.app.set_inspect_geometry(canvas, fit);
            }
        }
        let outcome = self.app.handle_action(action);
        self.dirty = true;
        self.apply_outcome(outcome);
    }

    /// Run a configured custom image action slot against the selected media
    /// path in place, keeping the browser open. Shared by the keybinding path
    /// and the inspect context menu.
    fn run_custom_slot(&mut self, slot: u8) {
        let Some(template) = self.app.custom_action(slot).cloned() else {
            return;
        };
        // With --multi-select, custom slots receive every marked image path in
        // row order ({paths}/{paths_nul}); otherwise the selected row only.
        let mut paths: Vec<PathBuf> = Vec::new();
        if self.app.multi_select && !self.app.marked.is_empty() {
            for index in self.app.marked_entries_in_row_order() {
                if let Some(media) = self
                    .app
                    .entries
                    .get(index)
                    .and_then(|entry| entry.media.as_ref())
                {
                    paths.push(media.path.clone());
                }
            }
        }
        if paths.is_empty() {
            let Some(path) = self
                .app
                .selected_entry()
                .and_then(|entry| entry.media.as_ref())
                .map(|media| media.path.clone())
            else {
                return;
            };
            paths.push(path);
        }
        if paths.is_empty() {
            return;
        }
        let output = self.focused_output_name();
        if let Err(err) =
            crate::wallpaper::run_custom_action_paths(&template, &paths, output.as_deref())
        {
            eprintln!("foto: custom action {slot}: {err}");
        }
    }

    /// Current keyboard modifier state, used by pointer integration so
    /// Ctrl+click / Shift+click match the keyboard keymap.
    fn current_mods(&self) -> Mods {
        self.xkb_state
            .as_ref()
            .map(keybind::mods_from_state)
            .unwrap_or_default()
    }

    /// Execute an outcome returned by the app. In-place menu actions keep the
    /// window and inspect view open; errors are logged without closing.
    fn apply_outcome(&mut self, outcome: Outcome) {
        match outcome {
            Outcome::Continue => {}
            Outcome::Accept(selection) => self.finish(selection, 0),
            Outcome::Navigate(path) => self.navigate(path),
            Outcome::Cancel => self.cancel(),
            Outcome::InPlace(action) => self.execute_in_place(action),
        }
    }

    /// Execute an in-place inspect menu action (copy path, open with the
    /// desktop handler, apply wallpaper, custom slot).
    fn execute_in_place(&mut self, action: InPlaceAction) {
        match action {
            InPlaceAction::CopyPath(path) => {
                self.copy_text_to_clipboard(&path.to_string_lossy(), "Copied path");
            }
            InPlaceAction::Open(path) => {
                let tokens = ["xdg-open".to_string(), path.to_string_lossy().to_string()];
                match crate::entry::CommandSpec::new(&tokens, None, false) {
                    Some(spec) => {
                        if let Err(err) = crate::exec::launch(&spec, &[]) {
                            eprintln!("foto: open action failed: {err}");
                        }
                    }
                    None => eprintln!("foto: open action failed: empty command"),
                }
            }
            InPlaceAction::ApplyWallpaper(path) => match self.app.wallpaper_config().cloned() {
                Some(config) => {
                    let output = self.focused_output_name();
                    if let Err(err) = crate::wallpaper::apply(&config, &path, output.as_deref()) {
                        eprintln!("foto: wallpaper action failed: {err}");
                    }
                }
                None => eprintln!("foto: wallpaper action failed: no wallpaper config"),
            },
            InPlaceAction::Custom(slot) => {
                self.run_custom_slot(slot);
            }
        }
    }

    /// Ask the compositor to show `shape` via wp_cursor_shape_manager_v1.
    /// No-op when the compositor does not advertise the protocol or when no
    /// enter serial is known (the request requires the latest enter serial).
    fn apply_cursor(&mut self, shape: CursorShape) {
        let Some(serial) = self.pointer_enter_serial else {
            return;
        };
        let Some(pointer) = self.pointer.clone() else {
            return;
        };
        if self.cursor_device.is_none() {
            let Some(manager) = self.cursor_shape_manager.clone() else {
                return;
            };
            let qh = self.qh.clone();
            self.cursor_device = Some(manager.get_pointer(&pointer, &qh, ()));
        }
        let Some(device) = self.cursor_device.as_ref() else {
            return;
        };
        let shape = match shape {
            CursorShape::Default => wp_cursor_shape_device_v1::Shape::Default,
            CursorShape::Text => wp_cursor_shape_device_v1::Shape::Text,
            CursorShape::Pointer => wp_cursor_shape_device_v1::Shape::Pointer,
            CursorShape::Grab => wp_cursor_shape_device_v1::Shape::Grab,
            CursorShape::Grabbing => wp_cursor_shape_device_v1::Shape::Grabbing,
        };
        device.set_shape(serial, shape);
        let _ = self.conn.flush();
    }

    /// Whether the compositor advertised a data-control manager (detected
    /// cheaply from registry globals; the helper re-checks at bind time).
    fn clipboard_supported(&self) -> bool {
        self.ext_data_control || self.wlr_data_control
    }

    /// Show `text` as the header toast for STATUS_TOAST_MS and request a redraw.
    fn set_status_toast(&mut self, text: impl Into<String>) {
        self.app.set_status(text);
        self.status_until =
            Some(Instant::now() + Duration::from_millis(crate::clipboard::STATUS_TOAST_MS));
        self.dirty = true;
    }

    /// Spawn the clipboard helper with `text` and show `toast` optimistically;
    /// a nonzero helper exit is reported within GRACE_MS by `tick`.
    fn start_clipboard_copy(&mut self, text: &str, toast: &str) -> Result<(), String> {
        self.clipboard.copy(text)?;
        self.set_status_toast(toast);
        self.clipboard_grace = Some(ClipboardGrace {
            deadline: Instant::now() + Duration::from_millis(crate::clipboard::GRACE_MS),
        });
        Ok(())
    }

    /// Copy the current selection (Ctrl+C). Never closes the window or changes
    /// the selection; sets the header toast and leaves the helper owning the
    /// selection after foto exits.
    fn copy_current(&mut self) {
        let title = self.selected_window_title();
        match crate::clipboard::payload_for(&self.app, title.as_deref()) {
            Err(crate::clipboard::CopyProblem::NothingToCopy) => {
                self.set_status_toast("Nothing to copy");
            }
            Err(crate::clipboard::CopyProblem::TooLarge) => {
                self.set_status_toast("clipboard payload too large");
            }
            Ok(payload) => {
                if !self.clipboard_supported() {
                    self.set_status_toast("clipboard not supported by compositor");
                    return;
                }
                let toast = crate::clipboard::toast_success(payload.kind, payload.count);
                if let Err(msg) = self.start_clipboard_copy(&payload.text, &toast) {
                    self.set_status_toast(format!("clipboard failed: {msg}"));
                }
            }
        }
    }

    /// Clipboard helper for in-place menu actions such as `Copy path`.
    fn copy_text_to_clipboard(&mut self, text: &str, toast: &str) {
        if !self.clipboard_supported() {
            self.set_status_toast("clipboard not supported by compositor");
            return;
        }
        if let Err(msg) = self.start_clipboard_copy(text, toast) {
            self.set_status_toast(format!("clipboard failed: {msg}"));
        }
    }

    /// Raw title of the selected window entry from the toplevel list, matching
    /// the entry builder's fallback chain (title -> app_id -> "(untitled)").
    fn selected_window_title(&self) -> Option<String> {
        let key = match self.app.selected_entry().map(|entry| &entry.action) {
            Some(Action::Window(key)) => key,
            _ => return None,
        };
        let wlr = self
            .wlr_toplevels
            .iter()
            .find(|toplevel| toplevel.key == *key);
        if let Some(toplevel) = wlr {
            return Some(window_title_fallback(&toplevel.title, &toplevel.app_id));
        }
        let ext = self
            .ext_toplevels
            .iter()
            .find(|toplevel| toplevel.key == *key);
        ext.map(|toplevel| window_title_fallback(&toplevel.title, &toplevel.app_id))
    }

    fn finish(&mut self, selection: Selection, exit_code: i32) {
        let selection = match self.finalize_selection(selection) {
            Ok(selection) => selection,
            Err(err) => {
                eprintln!("foto: {err}");
                self.cancel();
                return;
            }
        };
        self.outcome = Some(WindowOutcome::Accept {
            selection,
            exit_code,
        });
        self.running = false;
        self.repeat_key = None;
        self.repeat_next = None;
    }

    /// Resolve selections that need runtime state before leaving the window:
    /// fill the focused output for wallpaper actions, activate windows, and
    /// recurse into batches so every window activation is attempted. All other
    /// kinds pass through unchanged.
    fn finalize_selection(&mut self, selection: Selection) -> Result<Selection, String> {
        match selection {
            Selection::Wallpaper { path, output: None } => Ok(Selection::Wallpaper {
                path,
                output: self.focused_output_name(),
            }),
            Selection::Window(key) => {
                self.activate_window(&key)?;
                Ok(Selection::Window(key))
            }
            Selection::Batch(items) => {
                let mut finalized = Vec::with_capacity(items.len());
                for item in items {
                    finalized.push(self.finalize_selection(item)?);
                }
                Ok(Selection::Batch(finalized))
            }
            other => Ok(other),
        }
    }

    fn cancel(&mut self) {
        self.outcome = Some(WindowOutcome::Cancelled);
        self.running = false;
        self.repeat_key = None;
        self.repeat_next = None;
    }

    fn focused_output_name(&self) -> Option<String> {
        let index = self.entered_output.or(self.target_output)?;
        self.outputs
            .iter()
            .find(|output| output.index == index)
            .and_then(|output| output.name.clone())
    }

    fn window_notice_entry(&self, text: &str) -> Entry {
        notice_entry(text, self.app.mode)
    }

    fn rebuild_window_entries(&mut self) {
        if !self.window_mode {
            return;
        }
        // Preserve marks and the selected row across rebuilds by window key:
        // replace_mode below clears marks and resets selection, and unrelated
        // Done events must not drop either.
        let marked_keys: Vec<String> = self
            .app
            .marked_entries_in_row_order()
            .into_iter()
            .filter_map(
                |index| match self.app.entries.get(index).map(|entry| &entry.action) {
                    Some(Action::Window(key)) => Some(key.clone()),
                    _ => None,
                },
            )
            .collect();
        let selected_key = match self.app.selected_entry().map(|entry| &entry.action) {
            Some(Action::Window(key)) => Some(key.clone()),
            _ => None,
        };
        let prompt = self.app.prompt.clone();
        let wlr_infos: Vec<WindowInfo> = self
            .wlr_toplevels
            .iter()
            .map(|toplevel| WindowInfo {
                key: toplevel.key.clone(),
                title: toplevel.title.clone(),
                app_id: toplevel.app_id.clone(),
                active: toplevel.states.contains(&2),
                minimized: toplevel.states.contains(&1),
                fullscreen: toplevel.states.contains(&3),
            })
            .collect();
        let ext_infos: Vec<WindowInfo> = self
            .ext_toplevels
            .iter()
            .map(|toplevel| WindowInfo {
                key: toplevel.key.clone(),
                title: toplevel.title.clone(),
                app_id: toplevel.app_id.clone(),
                active: false,
                minimized: false,
                fullscreen: false,
            })
            .collect();
        let entries = build_window_entries(
            self.wlr_toplevel_manager
                .is_some()
                .then_some(wlr_infos.as_slice()),
            self.ext_toplevel_list
                .is_some()
                .then_some(ext_infos.as_slice()),
            &self.window_icons,
            &self.window_mru,
            ModeId::Window,
        );
        self.app.replace_mode(ModeId::Window, entries, prompt);
        // Restore marks by window key; closed marked windows are dropped.
        let restored: Vec<usize> = self
            .app
            .entries
            .iter()
            .enumerate()
            .filter_map(|(entry_index, entry)| match &entry.action {
                Action::Window(key) if marked_keys.contains(key) => Some(entry_index),
                _ => None,
            })
            .collect();
        for entry_index in restored {
            self.app.set_marked(entry_index, true);
        }
        // Restore the selected row by window key when it still exists; else
        // keep replace_mode's first-selectable choice.
        if let Some(selected_key) = selected_key {
            if let Some(row) = self.app.rows.iter().position(|row| {
                matches!(&self.app.entries[row.entry].action, Action::Window(key) if *key == selected_key)
            }) {
                self.app.select_row_at(row);
            }
        }
        self.dirty = true;
    }

    fn start_script_initial(&mut self) {
        if self.app.mode != ModeId::Script {
            return;
        }
        let Some(command) = self.script_command.clone() else {
            let prompt = self.app.prompt.clone();
            self.app.replace_mode(
                ModeId::Script,
                vec![self.window_notice_entry(
                    "No [script] command configured (add [script] command = \"...\")",
                )],
                prompt,
            );
            return;
        };
        self.start_script(command, 0, None, None, ScriptRequestKind::Initial);
    }

    fn start_script(
        &mut self,
        command: CommandTemplate,
        retv: u8,
        info: Option<String>,
        input: Option<String>,
        kind: ScriptRequestKind,
    ) {
        if self.script_rx.is_some() {
            return;
        }
        let data = self.script_data.clone();
        match script::run_async(command, retv, info, input, data) {
            Ok(rx) => {
                self.script_rx = Some(rx);
                self.script_kind = Some(kind);
            }
            Err(err) => eprintln!("foto: {err}"),
        }
    }

    fn poll_script(&mut self) {
        let Some(rx) = self.script_rx.as_ref() else {
            return;
        };
        let received = match rx.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                Some(Err("script worker stopped unexpectedly".to_string()))
            }
        };
        let Some(result) = received else {
            return;
        };
        let kind = self
            .script_kind
            .take()
            .unwrap_or(ScriptRequestKind::Initial);
        self.script_rx = None;
        self.apply_script_result(kind, result);
    }

    fn apply_script_result(
        &mut self,
        kind: ScriptRequestKind,
        result: Result<ScriptOutput, String>,
    ) {
        let output = match result {
            Ok(output) => output,
            Err(err) => {
                eprintln!("foto: script: {err}");
                if matches!(kind, ScriptRequestKind::Initial) {
                    let prompt = self.app.prompt.clone();
                    self.app.replace_mode(
                        ModeId::Script,
                        vec![self.window_notice_entry(&format!("Script error: {err}"))],
                        prompt,
                    );
                    self.dirty = true;
                }
                return;
            }
        };
        for warning in &output.warnings {
            eprintln!("foto: {warning}");
        }
        // The opaque data header is state for subsequent invocations; it never
        // replaces the search query. A script may emit it once on the initial
        // call and rely on it persisting, so only update when present (emit an
        // empty data header to clear).
        if let Some(data) = output.data.clone() {
            self.script_data = Some(data);
        }
        let old_key = self
            .app
            .selected_entry()
            .map(|entry| (entry.text.clone(), entry.info.clone()));
        let replace = match &kind {
            ScriptRequestKind::Initial => true,
            ScriptRequestKind::Selection | ScriptRequestKind::Custom(_) => {
                !output.entries.is_empty()
            }
        };
        if let ScriptRequestKind::Custom(input) = &kind {
            if custom_input_should_finish(&output) {
                self.finish(
                    Selection::Dmenu(vec![DmenuItem {
                        text: input.clone(),
                        index: None,
                        info: None,
                    }]),
                    0,
                );
                return;
            }
        }
        let prompt = output
            .prompt
            .clone()
            .unwrap_or_else(|| self.app.prompt.clone());
        if replace {
            self.app
                .replace_mode(ModeId::Script, output.entries.clone(), prompt);
        } else {
            self.app.prompt = prompt;
            self.app.recompute();
        }
        if output.no_custom {
            self.app.only_match = true;
        }
        if matches!(kind, ScriptRequestKind::Custom(_)) && replace {
            // After a custom-input callback, show the fresh result rows.
            self.app.input.clear();
            self.app.recompute();
        }
        if output.keep_selection
            && matches!(
                kind,
                ScriptRequestKind::Selection | ScriptRequestKind::Custom(_)
            )
        {
            if let Some((text, info)) = old_key {
                let _ = self.app.select_matching(&text, info.as_deref());
            }
        }
        self.script_last_info = self
            .app
            .selected_entry()
            .and_then(|entry| entry.info.clone());
        self.dirty = true;
        if matches!(kind, ScriptRequestKind::Initial) {
            if let (Some(info), Some(command)) =
                (self.script_last_info.clone(), self.script_command.clone())
            {
                self.script_last_info = Some(info.clone());
                self.start_script(command, 1, Some(info), None, ScriptRequestKind::Selection);
            }
        }
    }

    fn maybe_script_selection(&mut self) {
        if self.app.mode != ModeId::Script || self.script_rx.is_some() {
            return;
        }
        let Some(command) = self.script_command.clone() else {
            return;
        };
        let current = self
            .app
            .selected_entry()
            .and_then(|entry| entry.info.clone());
        match current {
            Some(info) => {
                if self.script_last_info.as_deref() != Some(info.as_str()) {
                    self.script_last_info = Some(info.clone());
                    self.start_script(command, 1, Some(info), None, ScriptRequestKind::Selection);
                }
            }
            None => self.script_last_info = None,
        }
    }

    fn script_custom_accept(&mut self) {
        if self.app.input.is_empty() || self.app.only_match || self.script_rx.is_some() {
            return;
        }
        let Some(command) = self.script_command.clone() else {
            return;
        };
        let info = self
            .app
            .selected_entry()
            .and_then(|entry| entry.info.clone());
        let input = self.app.input.clone();
        self.start_script(
            command,
            2,
            info,
            Some(input.clone()),
            ScriptRequestKind::Custom(input),
        );
        self.dirty = true;
    }

    fn handle_script_accept(&mut self) {
        self.app.stop_slideshow();
        // Enter on a matched row accepts it; Enter with an unmatched custom
        // query invokes the script with ROFI_RETV=2 and the query as argument.
        if self.app.rows.is_empty() && !self.app.input.is_empty() && !self.app.only_match {
            self.script_custom_accept();
            return;
        }
        self.dispatch_key_action(KeyAction::Accept);
    }

    /// Activate one window and record it in the MRU order on success.
    fn activate_window(&mut self, key: &str) -> Result<(), String> {
        self.window_request(WindowRequest::Activate, key)?;
        self.window_mru.touch(key);
        Ok(())
    }

    /// Send an activate/close/minimize request for one window key. The
    /// wlr foreign-toplevel protocol carries all three requests; the ext
    /// list-only protocol carries none, so ext-only keys fail gracefully
    /// with a message naming the missing request.
    fn window_request(&mut self, kind: WindowRequest, key: &str) -> Result<(), String> {
        if let Some(toplevel) = self.wlr_toplevels.iter().find(|item| item.key == key) {
            let seat_available = self._seat.is_some();
            if let Some(err) = window_request_error(kind, true, false, seat_available) {
                return Err(err);
            }
            match kind {
                WindowRequest::Activate => {
                    if let Some(seat) = self._seat.clone() {
                        toplevel.handle.activate(&seat);
                    }
                }
                WindowRequest::Close => toplevel.handle.close(),
                WindowRequest::Minimize => toplevel.handle.set_minimized(),
            }
            let _ = self.conn.flush();
            return Ok(());
        }
        if self.ext_toplevels.iter().any(|item| item.key == key) {
            return Err(window_request_error(kind, false, true, false).unwrap_or_default());
        }
        Err("the selected window is no longer available".to_string())
    }

    /// `(key, text)` targets for a close/minimize action: all marked window
    /// rows in row order under --multi-select, otherwise the selected row.
    fn selected_window_targets(&self) -> Vec<(String, String)> {
        let mut targets: Vec<(String, String)> = Vec::new();
        if self.app.multi_select && !self.app.marked.is_empty() {
            for index in self.app.marked_entries_in_row_order() {
                if let Some(entry) = self.app.entries.get(index) {
                    if let Action::Window(key) = &entry.action {
                        targets.push((key.clone(), entry.text.clone()));
                    }
                }
            }
        }
        if targets.is_empty() {
            if let Some(entry) = self.app.selected_entry() {
                if let Action::Window(key) = &entry.action {
                    targets.push((key.clone(), entry.text.clone()));
                }
            }
        }
        targets
    }

    fn close_windows(&mut self) {
        for (key, text) in self.selected_window_targets() {
            // Q9: refuse to close window entries that name a session/logout
            // or power action; closing the launcher must never log the user out.
            if is_session_power_entry(&text) {
                eprintln!("foto: refusing to close session/logout entry");
                continue;
            }
            if let Err(err) = self.window_request(WindowRequest::Close, &key) {
                eprintln!("foto: {err}");
                continue;
            }
            self.dirty = true;
        }
    }

    fn minimize_windows(&mut self) {
        for (key, _text) in self.selected_window_targets() {
            if let Err(err) = self.window_request(WindowRequest::Minimize, &key) {
                eprintln!("foto: {err}");
                continue;
            }
            self.dirty = true;
        }
    }

    fn navigate(&mut self, path: PathBuf) {
        self.outcome = Some(WindowOutcome::Navigate(path));
        self.running = false;
        self.repeat_key = None;
        self.repeat_next = None;
    }

    /// Drive the inspect LOD layer: read the canvas from the current frame
    /// layout and let MediaSession debounce/request a higher-bucket decode.
    fn service_lod(&mut self, now: Instant) -> bool {
        if !self.app.inspect_active() {
            if let Some(media) = self.media.as_mut() {
                media.reset_lod();
            }
            return false;
        }
        let canvas = self
            .renderer
            .as_ref()
            .and_then(|renderer| renderer.frame_layout(&self.app).inspect_canvas)
            .filter(|canvas| canvas.w > 0.0 && canvas.h > 0.0);
        let Some(canvas) = canvas else {
            return false;
        };
        let media = self.media.as_mut();
        media.is_some_and(|media| media.service_lod(&self.app, (canvas.w, canvas.h), now))
    }

    /// Advance the slideshow when due; at most one wallpaper apply is in
    /// flight. Returns true when the selection or status changed.
    fn poll_slideshow(&mut self, now: Instant) -> bool {
        let mut changed = false;
        if let Some(rx) = self.slideshow_rx.take() {
            match rx.try_recv() {
                Ok(Ok(_)) => {
                    self.slideshow_outstanding = None;
                }
                Ok(Err(err)) => {
                    self.slideshow_outstanding = None;
                    self.set_status_toast(format!("slideshow: {err}"));
                    changed = true;
                }
                Err(mpsc::TryRecvError::Empty) => {
                    self.slideshow_rx = Some(rx);
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.slideshow_outstanding = None;
                }
            }
        }
        if self.app.slideshow_active()
            && self.app.slideshow_due(now)
            && self.slideshow_outstanding.is_none()
        {
            let before_selected = self.app.selected;
            let before_due = self.app.slideshow_deadline();
            if let Some(path) = self.app.slideshow_poll(now) {
                let config = self.app.wallpaper_config().cloned().unwrap_or_default();
                let focused = self.focused_output_name();
                let (tx, rx) = mpsc::channel();
                match crate::wallpaper::spawn_apply(config, path.clone(), focused, tx) {
                    Ok(()) => {
                        self.slideshow_rx = Some(rx);
                        self.slideshow_outstanding = Some(path);
                    }
                    Err(err) => {
                        self.set_status_toast(format!("slideshow: {err}"));
                    }
                }
            }
            // poll always reschedules when due, even when the new row is a
            // directory (selection moved, no wallpaper applied).
            if self.app.selected != before_selected || self.app.slideshow_deadline() != before_due {
                changed = true;
            }
        }
        changed
    }

    /// Persist the favorites overlay when the App marked it dirty.
    fn persist_favorites(&mut self) {
        if !self.app.take_favorites_dirty() {
            return;
        }
        let (_, overlay) = self.app.favorites_snapshot();
        if let Err(err) = overlay.save(&crate::favorites::default_path()) {
            self.set_status_toast(format!("favorites: {err}"));
        }
    }

    fn on_thumb_result(&mut self, result: ThumbResult) {
        let selected = self
            .app
            .selected_entry()
            .and_then(|entry| entry.media.as_ref())
            .map(|media| media.path.clone());
        if let Some(media) = self.media.as_mut() {
            media.on_result(result, selected.as_deref());
            self.dirty = true;
        }
    }

    fn tick(&mut self) {
        if !self.running {
            return;
        }
        // Expire the transient status toast.
        if self
            .status_until
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            self.status_until = None;
            if self.app.status.is_some() {
                self.app.clear_status();
                self.dirty = true;
            }
        }
        // Fast-failure check for a just-spawned clipboard helper. Exit 0 means
        // the helper took the selection (or it was later replaced) and the
        // optimistic toast stands; a nonzero exit replaces the toast.
        if self
            .clipboard_grace
            .is_some_and(|grace| Instant::now() >= grace.deadline)
        {
            self.clipboard_grace = None;
        }
        if self.clipboard_grace.is_some() {
            if let Some(code) = self.clipboard.poll_exit() {
                self.clipboard_grace = None;
                if code != crate::clipboard::EXIT_OK {
                    self.set_status_toast(crate::clipboard::exit_message(code));
                }
            }
        }
        if let Some(next) = self.repeat_next {
            if Instant::now() >= next {
                if let Some(input) = self.repeat_key.clone() {
                    self.apply_input(&input);
                }
                if self.running && self.repeat_key.is_some() {
                    let interval = if self.repeat_rate > 0 {
                        Duration::from_secs_f64(1.0 / self.repeat_rate as f64)
                    } else {
                        Duration::from_millis(200)
                    };
                    self.repeat_next = Some(Instant::now() + interval);
                }
            }
        }
        if !self.running {
            return;
        }
        self.poll_script();
        self.maybe_script_selection();
        if let Some(media) = self.media.as_mut() {
            let now = Instant::now();
            let mut changed = media.poll_icons();
            if media.poll_animation(now) {
                changed = true;
            }
            if self.service_lod(now) {
                changed = true;
            }
            if changed {
                self.dirty = true;
            }
        }
        let now = Instant::now();
        if self.poll_slideshow(now) {
            self.dirty = true;
        }
        self.persist_favorites();
        if self.dirty {
            if let Err(err) = self.render_if_ready() {
                self.fatal_error = Some(err);
                self.running = false;
                return;
            }
        }
        let _ = self.conn.flush();
        if self.first_frame_committed && !self.ready_notified {
            if let Some(fd) = self.ready_fd {
                let byte: u8 = 1;
                // SAFETY: we only write one byte to the fd explicitly handed
                // to us by the benchmarking harness via FOTO_READY_FD.
                unsafe {
                    libc::write(fd, &byte as *const u8 as *const libc::c_void, 1);
                }
                self.ready_notified = true;
            }
        }
        if self.outcome.is_some() {
            self.running = false;
        }
    }

    fn next_timeout(&self) -> Option<Duration> {
        if !self.running {
            return Some(Duration::ZERO);
        }
        let repeat = self
            .repeat_next
            .map(|next| next.saturating_duration_since(Instant::now()));
        let icons = self
            .media
            .as_ref()
            .filter(|media| media.has_pending_icons())
            .map(|_| Duration::from_millis(5));
        let animation = self
            .media
            .as_ref()
            .and_then(|media| media.animation_deadline())
            .map(|deadline| deadline.saturating_duration_since(Instant::now()));
        // While an animation is still loading there is no deadline yet; poll
        // the decoder so playback starts as soon as frames arrive.
        let animation_loading = self
            .media
            .as_ref()
            .filter(|media| media.has_pending_animation())
            .map(|_| Duration::from_millis(5));
        let script = self.script_rx.is_some().then(|| Duration::from_millis(5));
        let status = self
            .status_until
            .map(|deadline| deadline.saturating_duration_since(Instant::now()));
        let grace_deadline = self
            .clipboard_grace
            .map(|grace| grace.deadline.saturating_duration_since(Instant::now()));
        let grace_poll = self
            .clipboard_grace
            .is_some()
            .then(|| Duration::from_millis(5));
        let slideshow = self
            .app
            .slideshow_deadline()
            .map(|deadline| deadline.saturating_duration_since(Instant::now()));
        let slideshow_busy = self
            .slideshow_outstanding
            .is_some()
            .then(|| Duration::from_millis(5));
        let lod = self
            .media
            .as_ref()
            .and_then(|media| media.lod_deadline())
            .map(|deadline| deadline.saturating_duration_since(Instant::now()));
        [
            repeat,
            icons,
            animation,
            animation_loading,
            script,
            status,
            grace_deadline,
            grace_poll,
            slideshow,
            slideshow_busy,
            lod,
        ]
        .into_iter()
        .flatten()
        .min()
    }
}

/// Whether a chord carries a command modifier (ctrl/alt/super). Shift alone
/// does not qualify, so a remapped Shift+letter still types text. Used only
/// to decide whether plain Slideshow chords fall through to text input.
fn has_command_modifier(chord: &Chord) -> bool {
    chord.mods.ctrl || chord.mods.alt || chord.mods.super_
}

/// Raw window title fallback chain matching the window entry builder:
/// first non-empty title, else non-empty app_id, else "(untitled)".
fn window_title_fallback(title: &Option<String>, app_id: &Option<String>) -> String {
    title
        .clone()
        .filter(|title| !title.is_empty())
        .or_else(|| app_id.clone().filter(|app_id| !app_id.is_empty()))
        .unwrap_or_else(|| "(untitled)".to_string())
}

/// Whether a window entry's text names a session/power action (logout,
/// reboot, shutdown, …). Q9: closing such an entry through the window-mode
/// close binding is refused so Ctrl+W/Delete can never act as "log out".
fn is_session_power_entry(text: &str) -> bool {
    let lower = text.to_lowercase();
    [
        "logout",
        "log out",
        "log-off",
        "logoff",
        "reboot",
        "shutdown",
        "poweroff",
        "power off",
        "restart",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

/// Build a non-selectable notice row used by window mode (and script errors).
fn notice_entry(text: &str, origin: ModeId) -> Entry {
    Entry {
        text: text.to_string(),
        extra: None,
        info: None,
        icon: None,
        selectable: false,
        source_index: 0,
        action: Action::None,
        bias: 0,
        frecency_key: None,
        origin,
        media: None,
    }
}

/// Build window-mode entries from pure snapshots. `wlr` is `Some` when
/// `zwlr_foreign_toplevel_manager_v1` is available (it carries active/minimized
/// state and the activate/close/minimize requests); `ext` is `Some` when only
/// `ext_foreign_toplevel_list_v1` is available (list-only, no state or
/// requests). Ordering: active wlr toplevels first (bias `20_000 + recency`),
/// then MRU order (`recency = (m - r).max(0)`); notices have bias 0 and sort
/// last. `source_index` is assigned sequentially over the final vector,
/// including notices.
pub(crate) fn build_window_entries(
    wlr: Option<&[WindowInfo]>,
    ext: Option<&[WindowInfo]>,
    icons: &HashMap<String, String>,
    mru: &WindowMru,
    origin: ModeId,
) -> Vec<Entry> {
    let mut entries: Vec<Entry> = Vec::new();
    let m = mru.0.len() as i32;
    let bias_for = |key: &str, active: bool| {
        let r = mru.rank(key) as i32;
        let recency = (m - r).max(0);
        if active {
            20_000 + recency
        } else {
            recency
        }
    };
    if let Some(toplevels) = wlr {
        for toplevel in toplevels {
            let app_id = toplevel.app_id.clone().unwrap_or_default();
            let title = window_title_fallback(&toplevel.title, &toplevel.app_id);
            let mut markers = Vec::new();
            if toplevel.active {
                markers.push("●");
            }
            if toplevel.minimized {
                markers.push("[min]");
            }
            if toplevel.fullscreen {
                markers.push("[full]");
            }
            let text = if markers.is_empty() {
                title
            } else {
                format!("{} {}", markers.join(" "), title)
            };
            entries.push(Entry {
                text,
                extra: (!app_id.is_empty()).then(|| app_id.clone()),
                info: (!app_id.is_empty()).then_some(app_id.clone()),
                icon: Some(lookup_window_icon(icons, &app_id)),
                selectable: true,
                source_index: 0,
                action: Action::Window(toplevel.key.clone()),
                bias: bias_for(&toplevel.key, toplevel.active),
                frecency_key: None,
                origin: ModeId::Window,
                media: None,
            });
        }
        if entries.is_empty() {
            entries.push(notice_entry("No open windows", origin));
        }
    } else if let Some(toplevels) = ext {
        for toplevel in toplevels {
            let app_id = toplevel.app_id.clone().unwrap_or_default();
            let title = window_title_fallback(&toplevel.title, &toplevel.app_id);
            entries.push(Entry {
                text: title,
                extra: (!app_id.is_empty()).then(|| app_id.clone()),
                info: (!app_id.is_empty()).then_some(app_id.clone()),
                icon: Some(lookup_window_icon(icons, &app_id)),
                selectable: true,
                source_index: 0,
                action: Action::Window(toplevel.key.clone()),
                bias: bias_for(&toplevel.key, false),
                frecency_key: None,
                origin: ModeId::Window,
                media: None,
            });
        }
        if entries.is_empty() {
            entries.push(notice_entry(
                "No open windows (compositor exposes ext-foreign-toplevel-list only)",
                origin,
            ));
        } else {
            entries.push(notice_entry(
                "Activation needs zwlr_foreign_toplevel_manager_v1; this compositor exposes only ext-foreign-toplevel-list-v1",
                origin,
            ));
        }
    } else {
        entries.push(notice_entry(
            "Window switching is unavailable: the compositor exposes neither zwlr_foreign_toplevel_manager_v1 nor ext_foreign_toplevel_list_v1",
            origin,
        ));
    }
    for (index, entry) in entries.iter_mut().enumerate() {
        entry.source_index = index;
    }
    entries
}

/// Whether a custom-input script callback (`ROFI_RETV=2`) with no rows should
/// finish with the typed query. Only a prompt header keeps the script UI open;
/// an opaque `data` header is state for the next invocation and must not.
fn custom_input_should_finish(output: &ScriptOutput) -> bool {
    output.entries.is_empty() && output.prompt.is_none()
}

/// Apply one streamed dmenu batch to the app: Rofi control headers update the
/// prompt and custom-input policy before the rows are appended incrementally.
fn apply_dmenu_batch(app: &mut App, batch: DmenuBatch) {
    if let Some(prompt) = batch.prompt {
        app.prompt = prompt;
    }
    if batch.no_custom {
        app.only_match = true;
    }
    app.append_entries(batch.entries);
}

/// Apply an anchor preset to layer-shell anchors and margins. Margins are only
/// sent for single-edge axes; on centered axes the compositor handles centering.
fn layer_anchor(
    anchor: Anchor,
    margins: &Margins,
) -> (zwlr_layer_surface_v1::Anchor, i32, i32, i32, i32) {
    use zwlr_layer_surface_v1::Anchor as A;
    let (flags, top, right, bottom, left) = match anchor {
        Anchor::TopLeft => (A::Top | A::Left, margins.top, 0.0, 0.0, margins.left),
        // Use at most one anchor per axis so compositors (notably niri) do not
        // stretch the surface across the output. The compositor centers the
        // surface on axes without an anchor.
        Anchor::Top => (A::Top, margins.top, 0.0, 0.0, 0.0),
        Anchor::TopRight => (A::Top | A::Right, margins.top, margins.right, 0.0, 0.0),
        Anchor::Left => (A::Left, 0.0, 0.0, 0.0, margins.left),
        Anchor::Center => (A::empty(), 0.0, 0.0, 0.0, 0.0),
        Anchor::Right => (A::Right, 0.0, margins.right, 0.0, 0.0),
        Anchor::BottomLeft => (A::Bottom | A::Left, 0.0, 0.0, margins.bottom, margins.left),
        Anchor::Bottom => (A::Bottom, 0.0, 0.0, margins.bottom, 0.0),
        Anchor::BottomRight => (
            A::Bottom | A::Right,
            0.0,
            margins.right,
            margins.bottom,
            0.0,
        ),
    };
    (
        flags,
        top.round() as i32,
        right.round() as i32,
        bottom.round() as i32,
        left.round() as i32,
    )
}

/// Return buffer-coordinate rectangles covering pixels that differ between two
/// RGBA frames. Consecutive changed rows are grouped and the horizontal extent
/// of each group becomes one damage rectangle.
fn damage_rects(
    previous: &[u8],
    current: &[u8],
    width: u32,
    height: u32,
) -> Vec<(i32, i32, i32, i32)> {
    let stride = width as usize * 4;
    if previous.len() != current.len() || previous.len() != stride * height as usize {
        return vec![(0, 0, width as i32, height as i32)];
    }
    let mut rects = Vec::new();
    let mut y = 0u32;
    while y < height {
        let row_start = y as usize * stride;
        let row_end = row_start + stride;
        if previous[row_start..row_end] == current[row_start..row_end] {
            y += 1;
            continue;
        }
        let start_y = y;
        let mut min_x = width;
        let mut max_x = 0u32;
        while y < height {
            let row_start = y as usize * stride;
            let row_end = row_start + stride;
            if previous[row_start..row_end] == current[row_start..row_end] {
                break;
            }
            for x in 0..width {
                let idx = row_start + x as usize * 4;
                if previous[idx..idx + 4] != current[idx..idx + 4] {
                    min_x = min_x.min(x);
                    max_x = max_x.max(x);
                }
            }
            y += 1;
        }
        if min_x <= max_x {
            rects.push((
                min_x as i32,
                start_y as i32,
                (max_x - min_x + 1) as i32,
                (y - start_y) as i32,
            ));
        }
    }
    rects
}

impl Dispatch<wl_registry::WlRegistry, ()> for Runtime {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            state.handle_global(registry, name, &interface, version, qh);
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for Runtime {
    fn event(
        state: &mut Self,
        seat: &wl_seat::WlSeat,
        event: wl_seat::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(capabilities),
        } = event
        {
            if capabilities.contains(wl_seat::Capability::Keyboard) && state.keyboard.is_none() {
                state.keyboard = Some(seat.get_keyboard(qh, ()));
            }
            if capabilities.contains(wl_seat::Capability::Pointer) && state.pointer.is_none() {
                state.pointer = Some(seat.get_pointer(qh, ()));
            }
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for Runtime {
    fn event(
        state: &mut Self,
        _: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_keyboard::Event::Keymap {
                format: WEnum::Value(wl_keyboard::KeymapFormat::XkbV1),
                fd,
                size,
            } => {
                if size == 0 {
                    return;
                }
                // SAFETY: `fd` is a valid keymap fd supplied by the compositor
                // and `size` is its byte length.
                match unsafe {
                    xkb::Keymap::new_from_fd(
                        &state.xkb_context,
                        fd,
                        size as usize,
                        xkb::KEYMAP_FORMAT_TEXT_V1,
                        xkb::KEYMAP_COMPILE_NO_FLAGS,
                    )
                } {
                    Ok(Some(keymap)) => {
                        let xkb_state = xkb::State::new(&keymap);
                        state._xkb_keymap = Some(keymap);
                        state.xkb_state = Some(xkb_state);
                        state.repeat_key = None;
                        state.repeat_next = None;
                    }
                    Ok(None) => {
                        eprintln!("foto: compositor provided an unusable keymap");
                    }
                    Err(err) => {
                        eprintln!("foto: could not read keymap: {err}");
                    }
                }
            }
            wl_keyboard::Event::Enter { .. } => {}
            wl_keyboard::Event::Leave { .. } => {
                state.repeat_key = None;
                state.repeat_next = None;
            }
            wl_keyboard::Event::Key {
                key,
                state: WEnum::Value(wl_keyboard::KeyState::Pressed),
                ..
            } => state.on_key_pressed(key),
            wl_keyboard::Event::Key {
                key,
                state: WEnum::Value(wl_keyboard::KeyState::Released),
                ..
            } => state.on_key_released(key),
            wl_keyboard::Event::Modifiers {
                mods_depressed,
                mods_latched,
                mods_locked,
                group,
                ..
            } => {
                if let Some(xkb_state) = state.xkb_state.as_mut() {
                    xkb_state.update_mask(mods_depressed, mods_latched, mods_locked, 0, 0, group);
                }
            }
            wl_keyboard::Event::RepeatInfo { rate, delay } => {
                state.repeat_rate = rate;
                state.repeat_delay = delay;
                if rate <= 0 {
                    state.repeat_key = None;
                    state.repeat_next = None;
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for Runtime {
    fn event(
        state: &mut Self,
        _: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_pointer::Event::Enter {
                surface_x,
                surface_y,
                serial,
                ..
            } => state.pointer_enter(surface_x, surface_y, serial),
            wl_pointer::Event::Leave { .. } => state.pointer_leave(),
            wl_pointer::Event::Motion {
                surface_x,
                surface_y,
                ..
            } => state.pointer_motion(surface_x, surface_y),
            wl_pointer::Event::Button {
                button,
                state: WEnum::Value(button_state),
                ..
            } => match (button, button_state) {
                (crate::pointer::BTN_LEFT, wl_pointer::ButtonState::Pressed) => {
                    state.pointer_left_press();
                }
                (crate::pointer::BTN_LEFT, wl_pointer::ButtonState::Released) => {
                    state.pointer_left_release();
                }
                (crate::pointer::BTN_RIGHT, wl_pointer::ButtonState::Pressed) => {
                    state.pointer_right_press();
                }
                _ => {}
            },
            wl_pointer::Event::Axis { axis, value, .. } => {
                if matches!(axis, WEnum::Value(wl_pointer::Axis::VerticalScroll)) {
                    state.pointer_axis(value);
                }
            }
            wl_pointer::Event::AxisStop { axis, .. } => {
                if matches!(axis, WEnum::Value(wl_pointer::Axis::VerticalScroll)) {
                    state.pointer_axis_stop();
                }
            }
            wl_pointer::Event::Frame => {}
            _ => {}
        }
    }
}

impl Dispatch<zwlr_foreign_toplevel_manager_v1::ZwlrForeignToplevelManagerV1, ()> for Runtime {
    fn event(
        state: &mut Self,
        _: &zwlr_foreign_toplevel_manager_v1::ZwlrForeignToplevelManagerV1,
        event: zwlr_foreign_toplevel_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_foreign_toplevel_manager_v1::Event::Toplevel { toplevel } => {
                state.window_counter += 1;
                let key = format!("wlr:{}", state.window_counter);
                state.window_mru.touch(&key);
                state.wlr_toplevels.push(WlrToplevel {
                    key,
                    handle: toplevel,
                    title: None,
                    app_id: None,
                    states: Vec::new(),
                });
                state.dirty = true;
            }
            zwlr_foreign_toplevel_manager_v1::Event::Finished => {
                state.wlr_toplevel_manager = None;
                state.wlr_toplevels.clear();
                state.window_mru.clear();
                state.rebuild_window_entries();
            }
            _ => {}
        }
    }

    event_created_child!(Runtime, zwlr_foreign_toplevel_manager_v1::ZwlrForeignToplevelManagerV1, [
        zwlr_foreign_toplevel_manager_v1::EVT_TOPLEVEL_OPCODE => (
            zwlr_foreign_toplevel_handle_v1::ZwlrForeignToplevelHandleV1,
            ()
        ),
    ]);
}

impl Dispatch<zwlr_foreign_toplevel_handle_v1::ZwlrForeignToplevelHandleV1, ()> for Runtime {
    fn event(
        state: &mut Self,
        handle: &zwlr_foreign_toplevel_handle_v1::ZwlrForeignToplevelHandleV1,
        event: zwlr_foreign_toplevel_handle_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let id = handle.id();
        match event {
            zwlr_foreign_toplevel_handle_v1::Event::Title { title } => {
                if let Some(toplevel) = state
                    .wlr_toplevels
                    .iter_mut()
                    .find(|toplevel| toplevel.handle.id() == id)
                {
                    toplevel.title = Some(title);
                }
            }
            zwlr_foreign_toplevel_handle_v1::Event::AppId { app_id } => {
                if let Some(toplevel) = state
                    .wlr_toplevels
                    .iter_mut()
                    .find(|toplevel| toplevel.handle.id() == id)
                {
                    toplevel.app_id = Some(app_id);
                }
            }
            zwlr_foreign_toplevel_handle_v1::Event::State { state: raw } => {
                let flags: Vec<u32> = raw
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|chunk| u32::from_ne_bytes(*chunk))
                    .collect();
                if let Some(toplevel) = state
                    .wlr_toplevels
                    .iter_mut()
                    .find(|toplevel| toplevel.handle.id() == id)
                {
                    let was_active = toplevel.states.contains(&2);
                    let active = flags.contains(&2);
                    toplevel.states = flags;
                    if !was_active && active {
                        let key = toplevel.key.clone();
                        state.window_mru.touch(&key);
                    }
                }
            }
            zwlr_foreign_toplevel_handle_v1::Event::Done => {
                state.rebuild_window_entries();
            }
            zwlr_foreign_toplevel_handle_v1::Event::Closed => {
                for key in state
                    .wlr_toplevels
                    .iter()
                    .filter(|toplevel| toplevel.handle.id() == id)
                    .map(|toplevel| toplevel.key.clone())
                    .collect::<Vec<_>>()
                {
                    state.window_mru.remove(&key);
                }
                state
                    .wlr_toplevels
                    .retain(|toplevel| toplevel.handle.id() != id);
                state.rebuild_window_entries();
            }
            _ => {}
        }
    }
}

impl Dispatch<ext_foreign_toplevel_list_v1::ExtForeignToplevelListV1, ()> for Runtime {
    fn event(
        state: &mut Self,
        _: &ext_foreign_toplevel_list_v1::ExtForeignToplevelListV1,
        event: ext_foreign_toplevel_list_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_foreign_toplevel_list_v1::Event::Toplevel { toplevel } => {
                state.window_counter += 1;
                let key = format!("ext:{}", state.window_counter);
                state.window_mru.touch(&key);
                state.ext_toplevels.push(ExtToplevel {
                    key,
                    handle: toplevel,
                    title: None,
                    app_id: None,
                    identifier: None,
                });
                state.dirty = true;
            }
            ext_foreign_toplevel_list_v1::Event::Finished => {
                state.ext_toplevel_list = None;
                state.ext_toplevels.clear();
                state.window_mru.clear();
                state.rebuild_window_entries();
            }
            _ => {}
        }
    }

    event_created_child!(Runtime, ext_foreign_toplevel_list_v1::ExtForeignToplevelListV1, [
        ext_foreign_toplevel_list_v1::EVT_TOPLEVEL_OPCODE => (
            ext_foreign_toplevel_handle_v1::ExtForeignToplevelHandleV1,
            ()
        ),
    ]);
}

impl Dispatch<ext_foreign_toplevel_handle_v1::ExtForeignToplevelHandleV1, ()> for Runtime {
    fn event(
        state: &mut Self,
        handle: &ext_foreign_toplevel_handle_v1::ExtForeignToplevelHandleV1,
        event: ext_foreign_toplevel_handle_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let id = handle.id();
        match event {
            ext_foreign_toplevel_handle_v1::Event::Title { title } => {
                if let Some(toplevel) = state
                    .ext_toplevels
                    .iter_mut()
                    .find(|toplevel| toplevel.handle.id() == id)
                {
                    toplevel.title = Some(title);
                }
            }
            ext_foreign_toplevel_handle_v1::Event::AppId { app_id } => {
                if let Some(toplevel) = state
                    .ext_toplevels
                    .iter_mut()
                    .find(|toplevel| toplevel.handle.id() == id)
                {
                    toplevel.app_id = Some(app_id);
                }
            }
            ext_foreign_toplevel_handle_v1::Event::Identifier { identifier } => {
                if let Some(toplevel) = state
                    .ext_toplevels
                    .iter_mut()
                    .find(|toplevel| toplevel.handle.id() == id)
                {
                    toplevel.identifier = Some(identifier);
                }
            }
            ext_foreign_toplevel_handle_v1::Event::Done => {
                state.rebuild_window_entries();
            }
            ext_foreign_toplevel_handle_v1::Event::Closed => {
                for key in state
                    .ext_toplevels
                    .iter()
                    .filter(|toplevel| toplevel.handle.id() == id)
                    .map(|toplevel| toplevel.key.clone())
                    .collect::<Vec<_>>()
                {
                    state.window_mru.remove(&key);
                }
                state
                    .ext_toplevels
                    .retain(|toplevel| toplevel.handle.id() != id);
                state.rebuild_window_entries();
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_callback::WlCallback, ()> for Runtime {
    fn event(
        state: &mut Self,
        _: &wl_callback::WlCallback,
        event: wl_callback::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_callback::Event::Done { .. } = event {
            state.frame_callback = None;
            let now = Instant::now();
            if let Some(media) = state.media.as_mut() {
                if media.poll_animation(now) {
                    state.dirty = true;
                }
            }
        }
    }
}

impl Dispatch<wl_surface::WlSurface, ()> for Runtime {
    fn event(
        state: &mut Self,
        _: &wl_surface::WlSurface,
        event: wl_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_surface::Event::Enter { output } => {
                let output_id = output.id();
                if let Some(output) = state
                    .outputs
                    .iter()
                    .find(|candidate| candidate.output.id() == output_id)
                {
                    state.entered_output = Some(output.index);
                    state.dirty = true;
                }
            }
            wl_surface::Event::Leave { output } => {
                let output_id = output.id();
                let leaving = state
                    .outputs
                    .iter()
                    .find(|candidate| candidate.output.id() == output_id)
                    .map(|output| output.index);
                if leaving == state.entered_output {
                    state.entered_output = None;
                    state.dirty = true;
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_output::WlOutput, usize> for Runtime {
    fn event(
        state: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        index: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(output) = state
            .outputs
            .iter_mut()
            .find(|output| output.index == *index)
        else {
            return;
        };
        match event {
            wl_output::Event::Mode {
                flags,
                width,
                height,
                ..
            } => {
                let is_current = matches!(
                    flags,
                    WEnum::Value(flags)
                        if flags.contains(wl_output::Mode::Current)
                            || flags.contains(wl_output::Mode::Preferred)
                );
                if is_current {
                    output.mode_size = Some((width, height));
                    state.dirty = true;
                }
            }
            wl_output::Event::Scale { factor } => {
                if factor > 0 {
                    output.scale = factor;
                    state.dirty = true;
                }
            }
            wl_output::Event::Name { name } => {
                output.name = Some(name);
                state.dirty = true;
            }
            wl_output::Event::Done => {
                state.dirty = true;
            }
            _ => {}
        }
    }
}

impl Dispatch<zxdg_output_v1::ZxdgOutputV1, usize> for Runtime {
    fn event(
        state: &mut Self,
        _: &zxdg_output_v1::ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        index: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(output) = state
            .outputs
            .iter_mut()
            .find(|output| output.index == *index)
        else {
            return;
        };
        match event {
            zxdg_output_v1::Event::LogicalSize { width, height } => {
                output.logical_size = Some((width, height));
                state.dirty = true;
            }
            zxdg_output_v1::Event::Name { name } => {
                output.name = Some(name);
                state.dirty = true;
            }
            zxdg_output_v1::Event::Done => {
                state.dirty = true;
            }
            _ => {}
        }
    }
}

impl Dispatch<wp_fractional_scale_v1::WpFractionalScaleV1, ()> for Runtime {
    fn event(
        state: &mut Self,
        _: &wp_fractional_scale_v1::WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            state.preferred_scale = scale as f32 / 120.0;
            state.last_frame = None;
            state.dirty = true;
        }
    }
}

impl Dispatch<zwlr_layer_surface_v1::ZwlrLayerSurfaceV1, ()> for Runtime {
    fn event(
        state: &mut Self,
        layer: &zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_layer_surface_v1::Event::Configure {
                serial,
                width,
                height,
            } => {
                layer.ack_configure(serial);
                let width = if width > 0 {
                    width
                } else {
                    state.requested_size.0
                };
                let height = if height > 0 {
                    height
                } else {
                    state.requested_size.1
                };
                if std::env::var_os("FOTO_DEBUG").is_some() {
                    eprintln!(
                        "foto: configure {}x{} (requested {}x{})",
                        width, height, state.requested_size.0, state.requested_size.1
                    );
                }
                state.configured_size = Some((width, height));
                state.last_frame = None;
                state.dirty = true;
            }
            zwlr_layer_surface_v1::Event::Closed => {
                state.outcome = Some(WindowOutcome::Cancelled);
                state.running = false;
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_buffer::WlBuffer, u64> for Runtime {
    fn event(
        state: &mut Self,
        _: &wl_buffer::WlBuffer,
        event: wl_buffer::Event,
        id: &u64,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_buffer::Event::Release = event {
            state.on_buffer_release(*id);
        }
    }
}

delegate_noop!(Runtime: ignore wl_compositor::WlCompositor);
delegate_noop!(Runtime: ignore wl_shm::WlShm);
delegate_noop!(Runtime: ignore wl_shm_pool::WlShmPool);
delegate_noop!(Runtime: ignore zwlr_layer_shell_v1::ZwlrLayerShellV1);
delegate_noop!(Runtime: ignore zxdg_output_manager_v1::ZxdgOutputManagerV1);
delegate_noop!(Runtime: ignore wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1);
delegate_noop!(Runtime: ignore wp_viewporter::WpViewporter);
delegate_noop!(Runtime: ignore wp_viewport::WpViewport);
delegate_noop!(Runtime: ignore wp_cursor_shape_manager_v1::WpCursorShapeManagerV1);
delegate_noop!(Runtime: ignore wp_cursor_shape_device_v1::WpCursorShapeDeviceV1);

/// Run a window until the user accepts, cancels, or the compositor closes it.
pub fn run_window(
    app: App,
    layout: Layout,
    colors: Colors,
    stream: Option<Channel<DmenuBatch>>,
    image_layout: ImageLayout,
    media: Option<MediaSetup>,
) -> Result<(WindowOutcome, App), String> {
    let conn =
        Connection::connect_to_env().map_err(|err| format!("cannot connect to Wayland: {err}"))?;
    let mut event_queue: wayland_client::EventQueue<Runtime> = conn.new_event_queue();
    let qh = event_queue.handle();
    let mut state = Runtime::new(conn.clone(), qh.clone(), app, layout, colors, image_layout)?;

    let display = conn.display();
    display.get_registry(&qh, ());
    event_queue
        .roundtrip(&mut state)
        .map_err(|err| format!("Wayland registry roundtrip failed: {err}"))?;
    state.after_globals()?;
    event_queue
        .roundtrip(&mut state)
        .map_err(|err| format!("Wayland output roundtrip failed: {err}"))?;
    if state.window_mode {
        // Collect initial foreign-toplevel events before the first frame so the
        // window list is populated immediately.
        let _ = event_queue.roundtrip(&mut state);
        state.rebuild_window_entries();
    }
    state.start_script_initial();
    state.create_surface()?;

    let mut event_loop: EventLoop<Runtime> =
        EventLoop::try_new().map_err(|err| format!("cannot create event loop: {err}"))?;
    let handle = event_loop.handle();
    handle
        .insert_source(
            WaylandSource::new(conn.clone(), event_queue),
            |_, queue, data| queue.dispatch_pending(data),
        )
        .map_err(|err| format!("cannot register Wayland event source: {err}"))?;
    if let Some(channel) = stream {
        handle
            .insert_source(channel, |event, _, state| {
                if let calloop::channel::Event::Msg(batch) = event {
                    apply_dmenu_batch(&mut state.app, batch);
                    state.dirty = true;
                }
            })
            .map_err(|err| format!("cannot register input stream source: {err}"))?;
    }

    if let Some(media) = media {
        let MediaSetup {
            scheduler,
            channel,
            config,
        } = media;
        state.media = Some(MediaSession::new(config, scheduler));
        handle
            .insert_source(channel, |event, _, state| {
                if let calloop::channel::Event::Msg(result) = event {
                    state.on_thumb_result(result);
                }
            })
            .map_err(|err| format!("cannot register media source: {err}"))?;
    }

    while state.running {
        let timeout = state.next_timeout();
        if let Err(err) = event_loop.dispatch(timeout, &mut state) {
            state.fatal_error = Some(format!("event loop error: {err}"));
            break;
        }
        state.tick();
        if state.fatal_error.is_some() {
            break;
        }
    }
    if let Some(err) = state.fatal_error.take() {
        return Err(err);
    }
    let outcome = state.outcome.take().unwrap_or(WindowOutcome::Cancelled);
    Ok((outcome, state.app))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layer_anchor_maps_center_and_edges() {
        let margins = Margins {
            top: 10.0,
            right: 20.0,
            bottom: 30.0,
            left: 40.0,
        };
        let (flags, top, right, bottom, left) = layer_anchor(Anchor::Center, &margins);
        assert!(flags.is_empty());
        assert_eq!((top, right, bottom, left), (0, 0, 0, 0));

        let (flags, top, right, bottom, left) = layer_anchor(Anchor::TopRight, &margins);
        assert!(flags.contains(zwlr_layer_surface_v1::Anchor::Top));
        assert!(flags.contains(zwlr_layer_surface_v1::Anchor::Right));
        assert!(!flags.contains(zwlr_layer_surface_v1::Anchor::Left));
        assert_eq!((top, right, bottom, left), (10, 20, 0, 0));

        let (flags, top, right, bottom, left) = layer_anchor(Anchor::Bottom, &margins);
        assert!(flags.contains(zwlr_layer_surface_v1::Anchor::Bottom));
        assert!(!flags.contains(zwlr_layer_surface_v1::Anchor::Left));
        assert!(!flags.contains(zwlr_layer_surface_v1::Anchor::Right));
        assert_eq!((top, right, bottom, left), (0, 0, 30, 0));
    }

    #[test]
    fn damage_covers_only_changed_pixels() {
        let width = 4;
        let height = 3;
        let previous = vec![0u8; width * height * 4];
        let mut current = previous.clone();
        // Change pixels at (1,0) and (2,1).
        current[4] = 255;
        current[(4 + 2) * 4 + 1] = 255;
        let rects = damage_rects(&previous, &current, width as u32, height as u32);
        // Rows 0 and 1 are contiguous, covering x=1..=2, height 2.
        assert_eq!(rects, vec![(1, 0, 2, 2)]);

        // Unchanged frames produce no damage.
        assert!(damage_rects(&previous, &previous, width as u32, height as u32).is_empty());

        // Size mismatch falls back to full damage.
        assert_eq!(
            damage_rects(&[0u8; 4], &previous, width as u32, height as u32),
            vec![(0, 0, width as i32, height as i32)]
        );
    }

    #[test]
    fn damage_groups_separated_rows_separately() {
        let width = 3;
        let height = 4;
        let previous = vec![0u8; width * height * 4];
        let mut current = previous.clone();
        current[3 * 4] = 1;
        current[(3 * 3 + 2) * 4] = 1;
        let rects = damage_rects(&previous, &current, width as u32, height as u32);
        assert_eq!(rects, vec![(0, 1, 1, 1), (2, 3, 1, 1)]);
    }

    #[test]
    fn custom_input_data_header_does_not_keep_the_script_open() {
        let data_only = ScriptOutput {
            data: Some("opaque state".to_string()),
            ..ScriptOutput::default()
        };
        assert!(custom_input_should_finish(&data_only));

        let with_prompt = ScriptOutput {
            prompt: Some("Pick".to_string()),
            data: Some("opaque state".to_string()),
            ..ScriptOutput::default()
        };
        assert!(!custom_input_should_finish(&with_prompt));

        let with_rows = ScriptOutput {
            entries: vec![Entry::simple("row", ModeId::Script)],
            ..ScriptOutput::default()
        };
        assert!(!custom_input_should_finish(&with_rows));
    }

    #[test]
    fn dmenu_batch_applies_headers_and_appends_entries() {
        let mut app = App::new(ModeId::Dmenu, Vec::new(), crate::app::Settings::default());
        apply_dmenu_batch(
            &mut app,
            DmenuBatch {
                entries: vec![Entry::simple("alpha", ModeId::Dmenu)],
                prompt: Some("Pick".to_string()),
                no_custom: true,
            },
        );
        assert_eq!(app.prompt, "Pick");
        assert!(app.only_match);
        assert_eq!(app.rows.len(), 1);
        assert_eq!(app.selected_entry().unwrap().text, "alpha");
        // A header-only batch updates the prompt without touching rows.
        apply_dmenu_batch(
            &mut app,
            DmenuBatch {
                prompt: Some("Next".to_string()),
                ..DmenuBatch::default()
            },
        );
        assert_eq!(app.prompt, "Next");
        assert_eq!(app.rows.len(), 1);
    }

    // --- P4-D: window MRU, icons, request errors, entry building ---------

    fn window_info(
        key: &str,
        title: Option<&str>,
        app_id: Option<&str>,
        active: bool,
        minimized: bool,
        fullscreen: bool,
    ) -> WindowInfo {
        WindowInfo {
            key: key.to_string(),
            title: title.map(str::to_string),
            app_id: app_id.map(str::to_string),
            active,
            minimized,
            fullscreen,
        }
    }

    #[test]
    fn window_mru_touch_remove_clear_and_rank() {
        let mut mru = WindowMru::default();
        assert_eq!(mru.rank("wlr:1"), 0);
        mru.touch("wlr:1");
        mru.touch("wlr:2");
        mru.touch("wlr:3");
        assert_eq!(mru.0, vec!["wlr:3", "wlr:2", "wlr:1"]);
        assert_eq!(mru.rank("wlr:3"), 0);
        assert_eq!(mru.rank("wlr:2"), 1);
        assert_eq!(mru.rank("wlr:1"), 2);
        // Touching an existing key moves it to the front without duplicating.
        mru.touch("wlr:1");
        assert_eq!(mru.0, vec!["wlr:1", "wlr:3", "wlr:2"]);
        assert_eq!(mru.rank("wlr:2"), 2);
        // Unknown keys rank after every known key.
        assert_eq!(mru.rank("wlr:9"), mru.0.len());
        mru.remove("wlr:3");
        assert_eq!(mru.0, vec!["wlr:1", "wlr:2"]);
        mru.remove("missing");
        assert_eq!(mru.0, vec!["wlr:1", "wlr:2"]);
        mru.clear();
        assert!(mru.0.is_empty());
    }

    #[test]
    fn lookup_window_icon_falls_back_through_app_id_segments() {
        let mut icons = HashMap::new();
        icons.insert(
            "org.gnome.nautilus".to_string(),
            "nautilus-icon".to_string(),
        );
        icons.insert("kitty".to_string(), "kitty-icon".to_string());
        icons.insert("firefox-esr".to_string(), "esr-icon".to_string());
        icons.insert("org.example.app".to_string(), "app-icon".to_string());
        icons.insert("example".to_string(), "segment-icon".to_string());

        assert_eq!(
            lookup_window_icon(&icons, "org.gnome.nautilus"),
            "nautilus-icon"
        );
        // The .desktop suffix is stripped before lookup.
        assert_eq!(
            lookup_window_icon(&icons, "org.gnome.nautilus.desktop"),
            "nautilus-icon"
        );
        // Case-insensitive keys.
        assert_eq!(lookup_window_icon(&icons, "Kitty"), "kitty-icon");
        // Exact dotted app_id wins over the last-segment fallback.
        assert_eq!(lookup_window_icon(&icons, "org.example.app"), "app-icon");
        // Last dot-separated segment is tried before the fallback.
        assert_eq!(lookup_window_icon(&icons, "x.y.example"), "segment-icon");
        // Empty, unknown and unmatched ids fall back to the executable icon.
        assert_eq!(lookup_window_icon(&icons, ""), "application-x-executable");
        assert_eq!(
            lookup_window_icon(&icons, "   "),
            "application-x-executable"
        );
        assert_eq!(
            lookup_window_icon(&icons, "unknown.app"),
            "application-x-executable"
        );
        // The suffix is only stripped when it is literally .desktop.
        assert_eq!(
            lookup_window_icon(&icons, "firefox-esr.desktop"),
            "esr-icon"
        );
        assert_eq!(
            lookup_window_icon(&icons, "firefox"),
            "application-x-executable"
        );
    }

    #[test]
    fn window_request_errors_cover_wlr_ext_and_missing_windows() {
        // wlr: activate needs a seat, close/minimize do not.
        assert_eq!(
            window_request_error(WindowRequest::Activate, true, false, false).as_deref(),
            Some("no wl_seat available to activate the window")
        );
        assert_eq!(
            window_request_error(WindowRequest::Activate, true, false, true),
            None
        );
        assert_eq!(
            window_request_error(WindowRequest::Close, true, false, false),
            None
        );
        assert_eq!(
            window_request_error(WindowRequest::Minimize, true, false, false),
            None
        );
        // ext-only: every request explains the missing wlr protocol.
        for (kind, verb) in [
            (WindowRequest::Activate, "activation"),
            (WindowRequest::Close, "close"),
            (WindowRequest::Minimize, "minimize"),
        ] {
            assert_eq!(
                window_request_error(kind, false, true, false).as_deref(),
                Some(
                    format!(
                        "window {verb} requires zwlr_foreign_toplevel_manager_v1; this compositor exposes only ext-foreign-toplevel-list-v1"
                    )
                    .as_str()
                )
            );
        }
        // Neither protocol or a vanished window.
        assert_eq!(
            window_request_error(WindowRequest::Close, false, false, false).as_deref(),
            Some("the selected window is no longer available")
        );
        assert_eq!(WindowRequest::Activate.verb(), "activation");
        assert_eq!(WindowRequest::Close.verb(), "close");
        assert_eq!(WindowRequest::Minimize.verb(), "minimize");
    }

    #[test]
    fn window_title_fallback_prefers_title_then_app_id_then_untitled() {
        assert_eq!(
            window_title_fallback(&Some("Editor".to_string()), &Some("app".to_string())),
            "Editor"
        );
        assert_eq!(
            window_title_fallback(&Some(String::new()), &Some("app".to_string())),
            "app"
        );
        assert_eq!(
            window_title_fallback(&None, &Some("app".to_string())),
            "app"
        );
        assert_eq!(window_title_fallback(&None, &None), "(untitled)");
        assert_eq!(
            window_title_fallback(&Some(String::new()), &Some(String::new())),
            "(untitled)"
        );
    }

    #[test]
    fn session_power_entries_are_refused_for_close() {
        for text in [
            "Logout",
            "Log Out",
            "log-off",
            "logoff",
            "Reboot",
            "Shutdown",
            "Power Off",
            "poweroff",
            "Restart",
        ] {
            assert!(is_session_power_entry(text), "expected refusal for {text}");
        }
        for text in ["firefox", "terminal", "Files", "close terminal"] {
            assert!(
                !is_session_power_entry(text),
                "unexpected refusal for {text}"
            );
        }
        // Operates on the whole entry text, which may include markers.
        assert!(is_session_power_entry("● [min] Logout"));
        assert!(!is_session_power_entry("● [min] Firefox"));
    }

    #[test]
    fn build_window_entries_orders_active_then_mru_and_sets_badges() {
        let mut icons = HashMap::new();
        icons.insert("org.gnome.nautilus".to_string(), "nautilus".to_string());
        let mut mru = WindowMru::default();
        mru.touch("wlr:1");
        mru.touch("wlr:2");
        mru.touch("wlr:3");
        let wlr = vec![
            window_info(
                "wlr:1",
                Some("Terminal"),
                Some("kitty"),
                false,
                false,
                false,
            ),
            window_info(
                "wlr:2",
                Some("Files"),
                Some("org.gnome.nautilus"),
                true,
                true,
                false,
            ),
            window_info("wlr:3", None, Some("org.example.app"), false, false, true),
        ];
        let entries = build_window_entries(Some(&wlr), None, &icons, &mru, ModeId::Window);
        assert_eq!(entries.len(), 3);
        // `build_window_entries` keeps the compositor order and encodes
        // ranking in `bias`; App sorting turns that into active->MRU order.
        let by_key = |key: &str| {
            entries
                .iter()
                .find(|entry| entry.action == Action::Window(key.to_string()))
                .expect("window entry")
        };
        let active = by_key("wlr:2");
        assert_eq!(active.text, "● [min] Files");
        assert_eq!(active.info.as_deref(), Some("org.gnome.nautilus"));
        assert_eq!(active.extra.as_deref(), Some("org.gnome.nautilus"));
        assert_eq!(active.icon.as_deref(), Some("nautilus"));
        assert_eq!(active.origin, ModeId::Window);
        // MRU: wlr:3 was touched last (recency 3), wlr:1 first (recency 1).
        let recent = by_key("wlr:3");
        assert_eq!(recent.text, "[full] org.example.app");
        assert_eq!(recent.info.as_deref(), Some("org.example.app"));
        assert_eq!(recent.icon.as_deref(), Some("application-x-executable"));
        let oldest = by_key("wlr:1");
        assert_eq!(oldest.text, "Terminal");
        assert_eq!(oldest.bias, 1);
        assert!(active.bias > recent.bias);
        assert!(recent.bias > oldest.bias);
        // The App sorts by bias: active first, then MRU order.
        let app = App::new(ModeId::Window, entries, crate::app::Settings::default());
        let order: Vec<String> = app
            .rows
            .iter()
            .map(|row| app.entries[row.entry].text.clone())
            .collect();
        assert_eq!(
            order,
            vec!["● [min] Files", "[full] org.example.app", "Terminal"]
        );
        // No app_id -> no info/extra, fallback icon, title fallback chain.
        let wlr = vec![window_info("wlr:7", None, None, false, false, false)];
        let entries = build_window_entries(
            Some(&wlr),
            None,
            &HashMap::new(),
            &WindowMru::default(),
            ModeId::Window,
        );
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].text, "(untitled)");
        assert_eq!(entries[0].info, None);
        assert_eq!(entries[0].extra, None);
        assert_eq!(entries[0].icon.as_deref(), Some("application-x-executable"));
        assert!(entries[0].selectable);
        assert_eq!(entries[0].source_index, 0);
    }

    #[test]
    fn build_window_entries_wlr_empty_shows_notice() {
        let entries = build_window_entries(
            Some(&[]),
            None,
            &HashMap::new(),
            &WindowMru::default(),
            ModeId::Window,
        );
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].text, "No open windows");
        assert!(!entries[0].selectable);
        assert_eq!(entries[0].action, Action::None);
        assert_eq!(entries[0].bias, 0);
        assert_eq!(entries[0].source_index, 0);
        assert_eq!(entries[0].origin, ModeId::Window);
    }

    #[test]
    fn build_window_entries_ext_only_is_mru_ordered_and_appends_notice() {
        let mut icons = HashMap::new();
        icons.insert("firefox".to_string(), "ff".to_string());
        let mut mru = WindowMru::default();
        mru.touch("ext:1");
        mru.touch("ext:2");
        let ext = vec![
            window_info("ext:1", Some("Docs"), Some("firefox"), false, false, false),
            window_info("ext:2", Some("Chat"), Some("slack"), false, false, false),
        ];
        let entries = build_window_entries(None, Some(&ext), &icons, &mru, ModeId::Window);
        assert_eq!(entries.len(), 3, "two windows plus the activation notice");
        // ext:2 is the most recently used, ext:1 the oldest.
        let recent = &entries[1];
        assert_eq!(recent.action, Action::Window("ext:2".to_string()));
        assert_eq!(recent.text, "Chat");
        assert_eq!(recent.info.as_deref(), Some("slack"));
        assert_eq!(recent.bias, 2);
        let oldest = &entries[0];
        assert_eq!(oldest.action, Action::Window("ext:1".to_string()));
        assert_eq!(oldest.text, "Docs");
        assert_eq!(oldest.icon.as_deref(), Some("ff"));
        assert_eq!(oldest.bias, 1);
        // App sorting puts the most recent ext window first and the notice last.
        let app = App::new(
            ModeId::Window,
            entries.clone(),
            crate::app::Settings::default(),
        );
        let order: Vec<String> = app
            .rows
            .iter()
            .map(|row| app.entries[row.entry].text.clone())
            .collect();
        assert_eq!(order[0], "Chat");
        assert!(order[1] == "Docs");
        assert!(order[2].starts_with("Activation needs"));
        // ext list has no active/minimized/fullscreen markers.
        let ext = vec![window_info(
            "ext:3",
            Some("Max"),
            Some("app"),
            true,
            true,
            true,
        )];
        let entries = build_window_entries(
            None,
            Some(&ext),
            &HashMap::new(),
            &WindowMru::default(),
            ModeId::Window,
        );
        assert_eq!(entries[0].text, "Max");
        // Notice row is non-selectable and comes last.
        let notice = entries.last().expect("notice");
        assert_eq!(
            notice.text,
            "Activation needs zwlr_foreign_toplevel_manager_v1; this compositor exposes only ext-foreign-toplevel-list-v1"
        );
        assert!(!notice.selectable);
        assert_eq!(notice.action, Action::None);
        assert_eq!(notice.source_index, entries.len() - 1);
    }

    #[test]
    fn build_window_entries_ext_empty_and_no_protocol_notices() {
        let entries = build_window_entries(
            None,
            Some(&[]),
            &HashMap::new(),
            &WindowMru::default(),
            ModeId::Window,
        );
        assert_eq!(entries.len(), 1);
        assert_eq!(
            entries[0].text,
            "No open windows (compositor exposes ext-foreign-toplevel-list only)"
        );
        assert!(!entries[0].selectable);
        let entries = build_window_entries(
            None,
            None,
            &HashMap::new(),
            &WindowMru::default(),
            ModeId::Window,
        );
        assert_eq!(entries.len(), 1);
        assert_eq!(
            entries[0].text,
            "Window switching is unavailable: the compositor exposes neither zwlr_foreign_toplevel_manager_v1 nor ext_foreign_toplevel_list_v1"
        );
        assert!(!entries[0].selectable);
        assert_eq!(entries[0].source_index, 0);
    }
}
