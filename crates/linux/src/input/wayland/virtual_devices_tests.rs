use super::VirtualDevices;
use agent_desktop_core::{Deadline, DeliverySemantics, KeyCombo, Modifier, MouseButton, Point};

use crate::input::held_scope::runtime_root;
use crate::input::keyboard::key_plan::plan_keysyms;
use crate::input::keyboard::text_plan::plan_text_keysyms;
use crate::input::wayland::edge_send::{send_chunks_via, send_pointer};
use crate::input::wayland::pointer_send::click_edges;
use crate::input::wayland::sink::{PointerTarget, SinkKind};

fn live() -> Deadline {
    Deadline::after(10_000).expect("a deadline")
}

#[test]
fn no_compositor_socket_is_refused_before_anything_is_sent() {
    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        return;
    }
    let chunks = plan_text_keysyms("a");
    let error = send_chunks_via(SinkKind::VirtualDevices, &chunks, &mut || Ok(()), live())
        .expect_err("no socket");
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    assert_eq!(
        error.details.expect("details")["physical_delivery_started"],
        false
    );
}

#[test]
#[ignore = "needs a live wlroots compositor and an independent logger"]
fn live_types_text_and_a_chord_and_leaves_no_record() {
    let chunks = plan_text_keysyms("Hello, World! 123\n");
    let typed = send_chunks_via(SinkKind::VirtualDevices, &chunks, &mut || Ok(()), live()).unwrap();
    assert_eq!(typed.delivered_events, 36);
    let select_all = KeyCombo {
        key: "a".into(),
        modifiers: vec![Modifier::LeftCtrl],
    };
    let chord = plan_keysyms(&select_all).unwrap();
    send_chunks_via(SinkKind::VirtualDevices, &[chord], &mut || Ok(()), live()).unwrap();
    let outside = plan_text_keysyms("\u{20ac}");
    let error = send_chunks_via(SinkKind::VirtualDevices, &outside, &mut || Ok(()), live())
        .expect_err("outside the layout");
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    assert_eq!(
        std::fs::read_dir(runtime_root().unwrap()).map_or(0, |dir| dir.count()),
        0
    );
}

#[test]
#[ignore = "needs a live wlroots compositor and an independent logger"]
fn live_a_failed_gate_after_a_down_releases_the_key_and_clears_the_record() {
    let chunks = plan_text_keysyms("ab");
    let mut gates = 0;
    let error = send_chunks_via(
        SinkKind::VirtualDevices,
        &chunks,
        &mut || {
            gates += 1;
            if gates > 2 {
                return Err(agent_desktop_core::AdapterError::new(
                    agent_desktop_core::ErrorCode::ActionFailed,
                    "window lost",
                ));
            }
            Ok(())
        },
        live(),
    )
    .expect_err("the gate refuses the second key");
    assert_eq!(error.disposition, DeliverySemantics::uncertain());
    assert_eq!(
        std::fs::read_dir(runtime_root().unwrap()).map_or(0, |dir| dir.count()),
        0
    );
}

#[test]
#[ignore = "needs a live wlroots compositor and an independent logger"]
fn live_clicks_a_point_and_scrolls() {
    let output = std::env::var("AGENT_DESKTOP_LIVE_OUTPUT")
        .expect("AGENT_DESKTOP_LIVE_OUTPUT names the output");
    let batches = click_edges(&output, &Point { x: 100., y: 100. }, &MouseButton::Left);
    send_pointer(
        SinkKind::VirtualDevices,
        PointerTarget::named(output),
        &batches,
        &mut || Ok(()),
        live(),
    )
    .unwrap();
}

#[test]
#[ignore = "holds a virtual keyboard so the seat has one; run it by hand in a live session"]
fn live_holds_a_virtual_keyboard_open_for_the_seat() {
    use crate::input::wayland::sink::{SinkNeed, WaylandSink};
    let mut devices = VirtualDevices::default();
    let need = SinkNeed {
        keyboard: true,
        pointer_output: None,
        sole_output_size: None,
        keysyms: Vec::new(),
    };
    devices
        .open(&need, live())
        .expect("a virtual keyboard opens");
    std::thread::sleep(std::time::Duration::from_secs(150));
    devices.finish(false, live()).expect("the keyboard closes");
}

#[test]
fn a_key_the_embedded_map_cannot_produce_is_refused_before_any_connect_or_edge() {
    let f5 = KeyCombo {
        key: "f5".into(),
        modifiers: Vec::new(),
    };
    let chunk = plan_keysyms(&f5).unwrap();
    let error = send_chunks_via(SinkKind::VirtualDevices, &[chunk], &mut || Ok(()), live())
        .expect_err("F5 has no key on the map");
    assert_eq!(
        error.code,
        agent_desktop_core::ErrorCode::ActionNotSupported
    );
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    let details = error.details.expect("details");
    assert_eq!(details["cause"], "character_outside_layout");
    assert_eq!(details["physical_delivery_started"], false);
}
