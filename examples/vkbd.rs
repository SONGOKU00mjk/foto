//! Test helper: inject keyboard input through zwp_virtual_keyboard_v1.
//!
//! Usage: vkbd [TOKEN...]
//!   text=hello      type lowercase ASCII text
//!   key=Return      press and release a named key
//!   chord=ctrl+p    press modifiers, key, then release
//!   sleep=200       sleep milliseconds

use std::ffi::CString;
use std::fs::File;
use std::io::Write;
use std::os::fd::{AsFd, FromRawFd};
use std::thread;
use std::time::Duration;
use wayland_client::delegate_noop;
use wayland_client::protocol::{wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, QueueHandle};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{
    zwp_virtual_keyboard_manager_v1, zwp_virtual_keyboard_v1,
};
use xkbcommon::xkb;

struct State {
    seat: Option<wl_seat::WlSeat>,
    manager: Option<zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1>,
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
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
            match interface.as_str() {
                "wl_seat" => {
                    state.seat = Some(registry.bind(name, version.min(5), qh, ()));
                }
                "zwp_virtual_keyboard_manager_v1" => {
                    state.manager = Some(registry.bind(name, version.min(1), qh, ()));
                }
                _ => {}
            }
        }
    }
}

delegate_noop!(State: ignore wl_seat::WlSeat);
delegate_noop!(State: ignore zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1);
delegate_noop!(State: ignore zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1);

fn key_code(name: &str) -> Option<u32> {
    let lower = name.to_ascii_lowercase();
    let code = match lower.as_str() {
        "escape" | "esc" => 1,
        "1" => 2,
        "2" => 3,
        "3" => 4,
        "4" => 5,
        "5" => 6,
        "6" => 7,
        "7" => 8,
        "8" => 9,
        "9" => 10,
        "0" => 11,
        "backspace" | "bs" => 14,
        "tab" => 15,
        "q" => 16,
        "w" => 17,
        "e" => 18,
        "r" => 19,
        "t" => 20,
        "y" => 21,
        "u" => 22,
        "i" => 23,
        "o" => 24,
        "p" => 25,
        "enter" | "return" => 28,
        "ctrl" | "control" => 29,
        "a" => 30,
        "s" => 31,
        "d" => 32,
        "f" => 33,
        "g" => 34,
        "h" => 35,
        "j" => 36,
        "k" => 37,
        "l" => 38,
        "shift" => 42,
        "z" => 44,
        "x" => 45,
        "c" => 46,
        "v" => 47,
        "b" => 48,
        "n" => 49,
        "m" => 50,
        "alt" => 56,
        "space" => 57,
        "home" => 102,
        "up" => 103,
        "pageup" => 104,
        "left" => 105,
        "right" => 106,
        "end" => 107,
        "down" => 108,
        "pagedown" => 109,
        "delete" | "del" => 111,
        "super" => 125,
        "plus" => 13,
        "minus" => 12,
        "comma" => 51,
        "period" => 52,
        "slash" => 53,
        _ => return None,
    };
    Some(code)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let conn = Connection::connect_to_env().expect("connect to wayland");
    let mut queue = conn.new_event_queue::<State>();
    let qh = queue.handle();
    conn.display().get_registry(&qh, ());
    let mut state = State {
        seat: None,
        manager: None,
    };
    queue.roundtrip(&mut state).expect("registry");
    let seat = state.seat.clone().expect("no wl_seat global");
    let manager = state.manager.clone().expect("no virtual keyboard manager");
    let keyboard = manager.create_virtual_keyboard(&seat, &qh, ());

    // Build a US keymap and upload it as a memfd.
    let ctx = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    let keymap =
        xkb::Keymap::new_from_names(&ctx, "", "", "us", "", None, xkb::KEYMAP_COMPILE_NO_FLAGS)
            .expect("compile keymap");
    let mut text = keymap
        .get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1)
        .into_bytes();
    text.push(0);
    let cname = CString::new("vkbd-keymap").unwrap();
    let fd = unsafe { libc::memfd_create(cname.as_ptr(), libc::MFD_CLOEXEC) };
    assert!(fd >= 0);
    let mut file = unsafe { File::from_raw_fd(fd) };
    file.write_all(&text).unwrap();
    let size = text.len() as u32;
    keyboard.keymap(xkb::KEYMAP_FORMAT_TEXT_V1, file.as_fd(), size);
    queue.roundtrip(&mut state).expect("keymap roundtrip");

    let mut time: u32 = 0;
    let mut press = |key: u32, down: bool| {
        keyboard.key(time, key, if down { 1 } else { 0 });
        time = time.wrapping_add(1);
    };
    for arg in &args {
        if let Some(text) = arg.strip_prefix("text=") {
            for ch in text.chars() {
                let name = if ch == ' ' {
                    "space".to_string()
                } else {
                    ch.to_string()
                };
                let Some(code) = key_code(&name) else {
                    eprintln!("unsupported character: {ch:?}");
                    continue;
                };
                press(code, true);
                press(code, false);
            }
        } else if let Some(name) = arg.strip_prefix("key=") {
            let code = key_code(name).unwrap_or_else(|| panic!("unknown key {name}"));
            press(code, true);
            press(code, false);
        } else if let Some(name) = arg.strip_prefix("down=") {
            let code = key_code(name).unwrap_or_else(|| panic!("unknown key {name}"));
            press(code, true);
        } else if let Some(name) = arg.strip_prefix("up=") {
            let code = key_code(name).unwrap_or_else(|| panic!("unknown key {name}"));
            press(code, false);
        } else if let Some(spec) = arg.strip_prefix("chord=") {
            let parts: Vec<&str> = spec.split('+').collect();
            let key = parts.last().copied().unwrap_or("");
            let mut mods = Vec::new();
            for modifier in &parts[..parts.len().saturating_sub(1)] {
                mods.push(
                    key_code(modifier).unwrap_or_else(|| panic!("unknown modifier {modifier}")),
                );
            }
            for m in &mods {
                press(*m, true);
            }
            let code = key_code(key).unwrap_or_else(|| panic!("unknown key {key}"));
            press(code, true);
            press(code, false);
            for m in mods.iter().rev() {
                press(*m, false);
            }
        } else if let Some(ms) = arg.strip_prefix("sleep=") {
            let ms: u64 = ms.parse().unwrap_or(100);
            conn.flush().unwrap();
            thread::sleep(Duration::from_millis(ms));
        } else {
            eprintln!("ignoring unknown token: {arg}");
        }
    }
    conn.flush().unwrap();
    // Give the compositor a moment to process the last events.
    thread::sleep(Duration::from_millis(100));
    queue.roundtrip(&mut state).ok();
}
