//! Two windows of one process on a real X server: a window-scoped burst
//! goes to the window it names or to none.

use std::time::Duration;

use agent_desktop_core::{Deadline, DeliverySemantics};
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, EventMask, InputFocus, PropMode};
use x11rb::wrapper::ConnectionExt as WrapperExt;

use super::session::{CallEnv, run_journaled};
use super::xtest_sink::{Wire, WireHook, XtestSink};
use crate::input::plan::Plan;
use crate::input::step::Step;
use crate::input::x11::seam_log_tests::scratch_root;
use crate::system::x11::seam::Seam;

fn activate(connection: &impl Connection, root: u32, window: u32) {
    let atom = connection
        .intern_atom(false, b"_NET_ACTIVE_WINDOW")
        .expect("sent")
        .reply()
        .expect("atom")
        .atom;
    connection
        .change_property32(PropMode::REPLACE, root, atom, AtomEnum::WINDOW, &[window])
        .expect("active set");
    connection
        .set_input_focus(InputFocus::PARENT, window, x11rb::CURRENT_TIME)
        .expect("focus set");
    connection.flush().expect("flushed");
    connection
        .get_input_focus()
        .expect("sent")
        .reply()
        .expect("synced");
}

fn log_keys(seam: &Seam, window: u32) {
    seam.connection
        .change_window_attributes(
            window,
            &x11rb::protocol::xproto::ChangeWindowAttributesAux::new()
                .event_mask(EventMask::KEY_PRESS),
        )
        .expect("sent")
        .check()
        .expect("logger selected");
}

fn presses_on(seam: &Seam, window: u32) -> usize {
    seam.connection
        .get_input_focus()
        .expect("sent")
        .reply()
        .expect("synced");
    let mut count = 0;
    while let Some(event) = seam.connection.poll_for_event().expect("alive") {
        if matches!(event, Event::KeyPress(press) if press.event == window) {
            count += 1;
        }
    }
    count
}

fn burst(receiver: u32) -> Plan {
    Plan {
        steps: vec![
            Step::Key {
                code: 38,
                down: true,
            },
            Step::Key {
                code: 38,
                down: false,
            },
        ],
        release_origin: None,
        receiver: Some(receiver),
    }
}

fn run(
    seam: &Seam,
    plan: Plan,
    hook: WireHook,
) -> Result<crate::input::deliver::Delivery, agent_desktop_core::AdapterError> {
    let display = seam.server.display.clone();
    let deadline = Deadline::after(15_000).expect("a deadline");
    run_journaled(
        move || {
            XtestSink::connect(&display, deadline, Duration::from_secs(30))
                .map(|sink| sink.on_wire(hook))
        },
        vec![plan],
        &mut || Ok(()),
        CallEnv {
            deadline,
            journal_root: Some(scratch_root()),
            slot: std::sync::Arc::default(),
            release_on_signal: false,
            lease: None,
        },
    )
}

#[test]
fn another_window_of_the_process_that_is_active_gets_no_key_and_the_other_logs_none() {
    let seam = Seam::start();
    let (a, b) = (seam.window(77), seam.window(77));
    log_keys(&seam, a);
    log_keys(&seam, b);
    activate(&seam.connection, seam.root, b);

    let error = run(&seam, burst(a), Box::new(|_, _| Ok(()))).expect_err("B is active");

    assert_eq!(error.details.as_ref().unwrap()["check"], "window_active");
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    assert_eq!(presses_on(&seam, b), 0);
    assert_eq!(presses_on(&seam, a), 0);
}

#[test]
fn the_named_window_that_holds_the_focus_receives_the_keys() {
    let seam = Seam::start();
    let (a, b) = (seam.window(77), seam.window(77));
    log_keys(&seam, a);
    log_keys(&seam, b);
    activate(&seam.connection, seam.root, a);

    run(&seam, burst(a), Box::new(|_, _| Ok(()))).expect("A holds the focus");

    assert_eq!(presses_on(&seam, a), 1);
    assert_eq!(presses_on(&seam, b), 0);
}

#[test]
fn another_window_activated_during_the_burst_is_receiver_changed_and_uncertain() {
    let seam = Seam::start();
    let (a, b) = (seam.window(77), seam.window(77));
    activate(&seam.connection, seam.root, a);
    let display = seam.server.display.clone();
    let root = seam.root;
    let mut edges = 0;
    let hook: WireHook = Box::new(move |kind: Wire, _: &XtestSink| {
        if kind == Wire::Edge {
            edges += 1;
            if edges == 2 {
                let (other, _) = crate::system::x11::connect(&display).expect("connects");
                activate(&other, root, b);
            }
        }
        Ok(())
    });

    let error = run(&seam, burst(a), hook).expect_err("the receiver changed");

    assert_eq!(error.details.as_ref().unwrap()["cause"], "receiver_changed");
    assert_eq!(error.disposition, DeliverySemantics::uncertain());
}
