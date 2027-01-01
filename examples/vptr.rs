//! Test helper: inject pointer input through zwlr_virtual_pointer_v1.
//!
//! Usage: vptr [TOKEN...]
//!   abs=X,Y        move pointer to output logical coordinates
//!   click          press and release the left button
//!   rclick         press and release the right button
//!   scroll=STEPS   scroll down (positive) or up (negative) in wheel steps
//!   sleep=MILLIS   wait between events

use std::thread;
use std::time::Duration;
use wayland_client::delegate_noop;
use wayland_client::protocol::wl_pointer::{Axis, ButtonState};
use wayland_client::protocol::{wl_output, wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, QueueHandle};
use wayland_protocols_wlr::virtual_pointer::v1::client::{
    zwlr_virtual_pointer_manager_v1, zwlr_virtual_pointer_v1,
};

struct State {
    seat: Option<wl_seat::WlSeat>,
    output: Option<wl_output::WlOutput>,
    manager: Option<zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1>,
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
                "wl_output" => {
                    state.output = Some(registry.bind(name, version.min(4), qh, ()));
                }
                "zwlr_virtual_pointer_manager_v1" => {
                    state.manager = Some(registry.bind(name, version.min(2), qh, ()));
                }
                _ => {}
            }
        }
    }
}

delegate_noop!(State: ignore wl_seat::WlSeat);
delegate_noop!(State: ignore wl_output::WlOutput);
delegate_noop!(State: ignore zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1);
delegate_noop!(State: ignore zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1);

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let conn = Connection::connect_to_env().expect("connect to wayland");
    let mut queue = conn.new_event_queue::<State>();
    let qh = queue.handle();
    conn.display().get_registry(&qh, ());
    let mut state = State {
        seat: None,
        output: None,
        manager: None,
    };
    queue.roundtrip(&mut state).expect("registry");
    let manager = state.manager.clone().expect("no virtual pointer manager");
    let pointer = if let Some(seat) = state.seat.clone() {
        manager.create_virtual_pointer(Some(&seat), &qh, ())
    } else {
        manager.create_virtual_pointer(None, &qh, ())
    };
    queue.roundtrip(&mut state).expect("virtual pointer");

    let mut time: u32 = 0;
    for arg in &args {
        if let Some(coords) = arg.strip_prefix("abs=") {
            let (x, y) = coords
                .split_once(',')
                .unwrap_or_else(|| panic!("abs expects X,Y: {arg}"));
            let x: u32 = x.parse().expect("x coordinate");
            let y: u32 = y.parse().expect("y coordinate");
            pointer.motion_absolute(time, x, y, 1920, 1080);
            pointer.frame();
            time = time.wrapping_add(1);
        } else if arg == "click" {
            pointer.button(time, 272, ButtonState::Pressed);
            pointer.frame();
            time = time.wrapping_add(1);
            pointer.button(time, 272, ButtonState::Released);
            pointer.frame();
            time = time.wrapping_add(1);
        } else if arg == "rclick" {
            pointer.button(time, 273, ButtonState::Pressed);
            pointer.frame();
            time = time.wrapping_add(1);
            pointer.button(time, 273, ButtonState::Released);
            pointer.frame();
            time = time.wrapping_add(1);
        } else if let Some(steps) = arg.strip_prefix("scroll=") {
            let steps: f32 = steps.parse().expect("scroll steps");
            // One wl_pointer axis unit is 1/256 of a scroll step.
            let value = steps * 15.0 * 256.0;
            pointer.axis(time, Axis::VerticalScroll, value as f64);
            pointer.frame();
            time = time.wrapping_add(1);
        } else if let Some(ms) = arg.strip_prefix("sleep=") {
            let ms: u64 = ms.parse().unwrap_or(100);
            conn.flush().unwrap();
            thread::sleep(Duration::from_millis(ms));
        } else {
            eprintln!("ignoring unknown token: {arg}");
        }
    }
    conn.flush().unwrap();
    thread::sleep(Duration::from_millis(100));
    queue.roundtrip(&mut state).ok();
}
