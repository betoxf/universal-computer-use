use agent_desktop_core::{AdapterError, DeliverySemantics, ErrorCode, InteractionPolicy, WindowOp};
use x11rb::connection::Connection;

use super::fixture::{Mode, Rig, facts};
use super::{budget, headed, resize};
use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};
use crate::system::window::window_filter::is_unproven;
use crate::system::window::window_op::run;

fn cause(error: &AdapterError) -> String {
    error.details.as_ref().expect("details")["cause"]
        .as_str()
        .expect("a cause")
        .to_owned()
}

fn refusal(rig: &Rig, op: &WindowOp) -> AdapterError {
    let error = headed(rig, op).expect_err("a refusal");
    assert!(rig.written().is_empty(), "a refusal sends nothing");
    error
}

fn rig() -> Rig {
    Rig::new(Mode::Obey, facts(0, 0, 400, 300))
}

#[test]
fn a_wayland_session_with_no_xwayland_is_not_supported_before_any_write() {
    let mut rig = rig();
    rig.caps = std::sync::Arc::new(SessionCapabilities::for_test(
        DesktopTransport::Wayland("/run/user/1000/wayland-0".into()),
        None,
    ));
    let error = refusal(&rig, &WindowOp::Minimize);
    assert_eq!(error.code, ErrorCode::ActionNotSupported);
    assert_eq!(cause(&error), "wayland_session");
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
}

#[test]
fn no_window_manager_leaves_the_window_unproven_before_any_write() {
    let rig = Rig::unmanaged(facts(0, 0, 400, 300));
    let error = refusal(&rig, &WindowOp::Maximize);
    assert_eq!(error.code, ErrorCode::ActionNotSupported);
    assert!(is_unproven(&error), "{error:?}");
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
}

#[test]
fn an_unreadable_display_is_not_delivered_before_any_write() {
    let mut rig = rig();
    rig.caps = std::sync::Arc::new(SessionCapabilities::for_test(
        DesktopTransport::X11Native(":9999".into()),
        None,
    ));
    let error = refusal(&rig, &WindowOp::Restore);
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
}

#[test]
fn a_window_with_no_x11_client_is_not_supported_before_any_write() {
    let rig = rig();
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
    .expect_err("no client");
    assert_eq!(error.code, ErrorCode::ActionNotSupported);
    assert_eq!(cause(&error), "window_not_mapped");
    assert!(rig.written().is_empty());
}

#[test]
fn an_ambiguous_mapping_is_an_ambiguous_target_before_any_write() {
    let rig = Rig::with_windows(Mode::Obey, facts(0, 0, 400, 300), 2, true);
    let frames = rig.frames(&[true, false]);
    let txn = rig.txn(&frames, 0, budget());
    let error = run(
        &txn,
        &rig.window_info(),
        &WindowOp::Minimize,
        InteractionPolicy::headed(),
        budget(),
    )
    .expect_err("a tie");
    assert_eq!(error.code, ErrorCode::AmbiguousTarget);
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    assert!(rig.written().is_empty());
}

#[test]
fn sizes_that_are_not_sizes_are_invalid_args_before_any_write() {
    let rig = rig();
    for (width, height) in [
        (f64::NAN, 10.0),
        (10.0, f64::INFINITY),
        (0.0, 10.0),
        (0.4, 10.0),
        (10.0, 0.49),
        (10.0, -5.0),
        (1_000_001.0, 10.0),
    ] {
        let error = refusal(&rig, &resize(width, height));
        assert_eq!(error.code, ErrorCode::InvalidArgs);
        assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    }
}

#[test]
fn coordinates_that_are_not_places_are_invalid_args_before_any_write() {
    let rig = rig();
    for (x, y) in [
        (f64::NAN, 0.0),
        (0.0, f64::NEG_INFINITY),
        (1_000_001.0, 0.0),
        (0.0, -1_000_001.0),
    ] {
        let error = refusal(&rig, &WindowOp::Move { x, y });
        assert_eq!(error.code, ErrorCode::InvalidArgs);
    }
}

#[test]
fn a_window_listed_without_its_process_instance_is_stale_before_any_write() {
    let rig = rig();
    let mut win = rig.window_info();
    win.process_instance = None;
    let frames = rig.frames(&[true]);
    let txn = rig.txn(&frames, 0, budget());
    let error = run(
        &txn,
        &win,
        &WindowOp::Minimize,
        InteractionPolicy::headed(),
        budget(),
    )
    .expect_err("stale");
    assert_eq!(error.code, ErrorCode::StaleRef);
    assert!(rig.written().is_empty());
}

#[test]
fn a_different_instance_of_the_pid_is_stale_before_any_write() {
    let rig = rig();
    let mut frames = rig.frames(&[true]);
    frames[0].info.process_instance = Some("other:1".to_owned());
    let txn = rig.txn(&frames, 0, budget());
    let error = run(
        &txn,
        &rig.window_info(),
        &WindowOp::Minimize,
        InteractionPolicy::headed(),
        budget(),
    )
    .expect_err("stale");
    assert_eq!(error.code, ErrorCode::StaleRef);
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    assert!(rig.written().is_empty());
}

#[test]
fn an_exited_process_is_stale_before_any_write() {
    let mut rig = rig();
    let _ = rig.child.kill();
    let _ = rig.child.wait();
    let error = refusal(&rig, &WindowOp::Minimize);
    assert_eq!(error.code, ErrorCode::StaleRef);
    let _ = rig.seam.connection.flush();
}

#[test]
fn restore_of_a_visible_window_that_is_not_maximized_is_ok_without_a_write() {
    let rig = Rig::new(Mode::Obey, facts(0, 0, 400, 300));
    headed(&rig, &WindowOp::Restore).expect("nothing to restore");
    assert!(rig.written().is_empty());
}
