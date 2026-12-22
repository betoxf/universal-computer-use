use agent_desktop_core::{
    AdapterError, Deadline, DeliverySemantics, ErrorCode, InteractionPolicy, OperationReport,
    WindowInfo, WindowOp,
};

use crate::system::window::window_op::run;
use crate::system::x11::control::control_send::WindowWrite;
use crate::system::x11::control::window_facts::WindowFacts;
use fixture::{Mode, Rig, Script, facts};

#[path = "window_op_wm_tests.rs"]
mod wm;

#[path = "window_op_fixture_tests.rs"]
mod fixture;

#[path = "window_op_refusal_tests.rs"]
mod refusals;

#[path = "window_op_twin_tests.rs"]
mod twin;

#[path = "window_op_wayland_tests.rs"]
mod wayland;

#[path = "window_op_hold_tests.rs"]
mod hold;

#[path = "window_op_place_tests.rs"]
mod place;

#[path = "window_op_settle_tests.rs"]
mod settle;

#[path = "window_op_shadow_tests.rs"]
mod shadow;

#[path = "window_op_restore_tests.rs"]
mod restore;

pub(super) fn budget() -> Deadline {
    Deadline::after(3_000).expect("a deadline builds")
}

pub(super) fn resize(width: f64, height: f64) -> WindowOp {
    WindowOp::Resize { width, height }
}

fn go(
    rig: &Rig,
    win: &WindowInfo,
    op: &WindowOp,
    policy: InteractionPolicy,
) -> Result<OperationReport, AdapterError> {
    let frames = rig.frames(&[true]);
    let txn = rig.txn(&frames, 0, budget());
    run(&txn, win, op, policy, budget())
}

fn headed(rig: &Rig, op: &WindowOp) -> Result<OperationReport, AdapterError> {
    go(rig, &rig.window_info(), op, InteractionPolicy::headed())
}

fn wide(width: i32, height: i32) -> WindowFacts {
    facts(10, 10, width, height)
}

#[test]
fn a_read_back_in_transition_is_waited_out_not_judged() {
    let rig = Rig::new(Mode::Late(60), wide(400, 300));
    headed(&rig, &resize(562.0, 693.0)).expect("the settled read holds");
}

fn clamped(_: &[WindowWrite]) -> WindowFacts {
    wide(982, 797)
}

#[test]
fn a_clamped_resize_is_unverified_with_requested_observed_and_display_bounds() {
    let rig = Rig::new(Mode::React(clamped), wide(400, 300));
    let win = rig.window_info();
    let error = headed(&rig, &resize(982.0, 802.0)).expect_err("a clamp");
    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
    let details = error.details.expect("details");
    assert_eq!(details["requested"]["height"], 802);
    assert_eq!(details["observed"]["height"], 797);
    assert_eq!(details["display_bounds"][0]["width"], 1280.0);
    assert_eq!(details["display_bounds"][0]["height"], 800.0);
    assert_eq!(details["target"]["id"], win.id);
    assert_eq!(details["target"]["process"]["instance"], rig.instance);
    assert_eq!(details["steps"][0]["label"], "window_resize");
    assert_eq!(details["steps"][0]["outcome"], "succeeded");
    assert_eq!(details["steps"][0]["verified"], false);
}

#[test]
fn a_state_request_the_manager_ignored_is_unverified_without_display_bounds() {
    let rig = Rig::new(Mode::Ignore, wide(300, 200));
    let error = headed(&rig, &WindowOp::Maximize).expect_err("ignored");
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
    let details = error.details.expect("details");
    assert_eq!(details["requested"]["maximized"], true);
    assert!(details.get("display_bounds").is_none());
}

#[test]
fn a_process_that_changed_after_the_write_is_not_found_and_unverified() {
    let rig = Rig::new(Mode::Obey, wide(400, 300));
    let frames = rig.frames(&[true]);
    let script = Script {
        replaced_after_reads: Some(1),
        ..Script::default()
    };
    let txn = rig.scripted(&frames, 0, budget(), script);
    let error = run(
        &txn,
        &rig.window_info(),
        &resize(562.0, 693.0),
        InteractionPolicy::headed(),
        budget(),
    )
    .expect_err("replaced");
    assert_eq!(error.code, ErrorCode::WindowNotFound);
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
    assert_eq!(rig.written().len(), 1);
}

#[test]
fn a_destroyed_window_is_not_found_and_not_delivered() {
    let rig = Rig::new(Mode::Obey, wide(400, 300));
    let frames = rig.frames(&[true]);
    let script = Script {
        destroy_after_first_read: true,
        ..Script::default()
    };
    let txn = rig.scripted(&frames, 0, budget(), script);
    let error = run(
        &txn,
        &rig.window_info(),
        &resize(5.0, 5.0),
        InteractionPolicy::headed(),
        budget(),
    )
    .expect_err("gone");
    assert_eq!(error.code, ErrorCode::WindowNotFound);
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    assert_eq!(error.details.expect("details")["cause"], "window_destroyed");
}

#[test]
fn a_stopped_application_is_unresponsive_and_nothing_is_written_or_read() {
    let rig = Rig::new(Mode::Obey, wide(300, 200));
    std::process::Command::new("kill")
        .args(["-STOP", &rig.child.id().to_string()])
        .status()
        .expect("kill runs");
    let stopped_at = std::time::Instant::now();
    while !crate::system::process::proc_stat::is_stopped(rig.child.id()) {
        assert!(
            stopped_at.elapsed() < std::time::Duration::from_secs(10),
            "the child never reached the stopped state"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    for op in [
        resize(500.0, 400.0),
        WindowOp::Move { x: 1.0, y: 2.0 },
        WindowOp::Minimize,
        WindowOp::Maximize,
        WindowOp::Restore,
    ] {
        let error = headed(&rig, &op).expect_err("stopped");
        assert_eq!(error.code, ErrorCode::AppUnresponsive);
        assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    }
    assert!(rig.written().is_empty());
    std::process::Command::new("kill")
        .args(["-CONT", &rig.child.id().to_string()])
        .status()
        .expect("kill runs");
}

#[test]
fn a_follow_up_write_is_authorized_by_a_read_taken_after_the_write_before_it() {
    fn shifted(written: &[WindowWrite]) -> WindowFacts {
        match written.len() {
            1 => facts(40, 60, 520, 380),
            _ => facts(10, 10, 520, 380),
        }
    }
    let rig = Rig::new(Mode::React(shifted), wide(400, 300));
    let frames = rig.frames(&[true]);
    let txn = rig.txn(&frames, 0, budget());
    run(
        &txn,
        &rig.window_info(),
        &resize(520.0, 380.0),
        InteractionPolicy::headed(),
        budget(),
    )
    .expect("the place is given back");
    assert_eq!(rig.written().len(), 2);
}
