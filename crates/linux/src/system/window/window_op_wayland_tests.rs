use agent_desktop_core::{AdapterError, DeliverySemantics, ErrorCode, InteractionPolicy, WindowOp};

use super::fixture::{Mode, Rig, facts};
use super::{budget, headed};
use crate::system::window::surface_state::SurfaceTransport;
use crate::system::window::window_op::run;
use crate::system::x11::control::control_send::WindowWrite;

fn cause(error: &AdapterError) -> String {
    error.details.as_ref().expect("details")["cause"]
        .as_str()
        .expect("a cause")
        .to_owned()
}

#[test]
fn a_native_wayland_window_has_no_client_and_is_refused_as_a_wayland_session_before_any_write() {
    let mut rig = Rig::new(Mode::Obey, facts(0, 0, 400, 300));
    rig.wayland();
    let mut frames = rig.frames(&[true]);
    frames[0].frame.title = "Another title".to_owned();
    let txn = rig.txn(&frames, 0, budget());
    let error = run(
        &txn,
        &rig.window_info(),
        &WindowOp::Minimize,
        InteractionPolicy::headed(),
        budget(),
    )
    .expect_err("refused");
    assert_eq!(error.code, ErrorCode::ActionNotSupported);
    assert_eq!(cause(&error), "wayland_session");
    assert_eq!(
        error.details.as_ref().expect("details")["correlation"],
        "none"
    );
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    assert!(rig.written().is_empty());
}

#[test]
fn every_window_operation_on_a_wayland_session_reports_the_wayland_cause_with_no_manager() {
    for op in [
        WindowOp::Move { x: 10.0, y: 10.0 },
        WindowOp::Resize {
            width: 300.0,
            height: 200.0,
        },
        WindowOp::Minimize,
        WindowOp::Maximize,
        WindowOp::Restore,
    ] {
        let mut rig = Rig::unmanaged(facts(10, 10, 400, 300));
        rig.wayland();
        let error = headed(&rig, &op).expect_err("refused");
        assert_eq!(error.code, ErrorCode::ActionNotSupported, "{op:?}");
        assert_eq!(cause(&error), "wayland_session", "{op:?}");
        assert_eq!(error.disposition, DeliverySemantics::not_delivered());
        assert!(rig.written().is_empty(), "{op:?}");
    }
}

#[test]
fn a_frame_on_xwayland_reads_the_xwayland_transport_and_is_moved_through_the_x_endpoint() {
    let mut rig = Rig::new(Mode::Obey, facts(0, 0, 400, 300));
    rig.wayland();
    let frames = rig.frames(&[true]);
    let state = rig.txn(&frames, 0, budget()).read().expect("a read");
    assert_eq!(state.transport, SurfaceTransport::XWayland);
    headed(&rig, &WindowOp::Move { x: 30.0, y: 40.0 }).expect("a move through the X endpoint");
    assert_eq!(
        rig.written(),
        vec![WindowWrite::MoveResize {
            x: Some(30),
            y: Some(40),
            width: None,
            height: None
        }]
    );
}

#[test]
fn a_frame_on_xwayland_is_minimized_through_the_x_endpoint() {
    let mut rig = Rig::new(Mode::Obey, facts(0, 0, 400, 300));
    rig.wayland();
    headed(&rig, &WindowOp::Minimize).expect("a minimize through the X endpoint");
    assert_eq!(rig.written(), vec![WindowWrite::Iconify]);
}

#[test]
fn restoring_a_minimized_xwayland_window_is_refused_as_a_wayland_session_without_a_request() {
    let mut hidden = facts(0, 0, 400, 300);
    hidden.hidden = true;
    let mut rig = Rig::new(Mode::Obey, hidden);
    rig.wayland();
    let error = headed(&rig, &WindowOp::Restore).expect_err("refused");
    assert_eq!(cause(&error), "wayland_session");
    assert!(rig.written().is_empty());
}

#[test]
fn restoring_a_maximized_xwayland_window_still_unmaximizes() {
    let mut full = facts(0, 69, 640, 411);
    full.maximized_vertical = true;
    full.maximized_horizontal = true;
    let mut rig = Rig::new(Mode::Obey, full);
    rig.wayland();
    headed(&rig, &WindowOp::Restore).expect("a restore");
    assert_eq!(rig.written()[0], WindowWrite::SetMaximized(false));
}
