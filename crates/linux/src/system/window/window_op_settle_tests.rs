use agent_desktop_core::{AdapterError, Deadline, DeliverySemantics, ErrorCode, WindowOp};

use super::fixture::{Mode, Rig, Script, facts};
use super::{budget, headed, resize};
use crate::system::x11::control::control_send::WindowWrite;
use crate::system::x11::control::window_facts::WindowFacts;

fn drifting(_: &[WindowWrite]) -> Vec<(u64, WindowFacts)> {
    (1..=30)
        .map(|step| (15, facts(step * 10, 0, 520, 380)))
        .collect()
}

#[test]
fn a_resize_with_continuous_rectangle_drift_is_not_verified() {
    let rig = Rig::new(Mode::Steps(drifting), facts(0, 0, 400, 300));
    let error = headed(&rig, &resize(520.0, 380.0)).expect_err("a drift never settles");
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
}

fn maximized() -> WindowFacts {
    let mut full = facts(0, 0, 400, 300);
    full.maximized_vertical = true;
    full.maximized_horizontal = true;
    full
}

#[test]
fn unreadable_ownership_after_a_write_is_unverified_not_missing() {
    let rig = Rig::new(Mode::Obey, maximized());
    let frames = rig.frames(&[true]);
    let script = Script {
        unreadable_after_reads: Some(1),
        ..Script::default()
    };
    let txn = rig.scripted(&frames, 0, budget(), script);
    let error = crate::system::window::window_op::run(
        &txn,
        &rig.window_info(),
        &WindowOp::Maximize,
        agent_desktop_core::InteractionPolicy::headed(),
        budget(),
    )
    .expect_err("ownership cannot be verified");
    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
    assert_eq!(
        error.details.expect("cause")["cause"],
        "ownership_unverified"
    );
    assert_eq!(rig.written().len(), 1);
}

#[test]
fn a_replacement_client_cannot_confirm_the_original_windows_operation() {
    let rig = Rig::new(Mode::Obey, maximized());
    let frames = rig.frames(&[true]);
    let script = Script {
        other_client_after_reads: Some(1),
        ..Script::default()
    };
    let txn = rig.scripted(&frames, 0, budget(), script);
    let error = crate::system::window::window_op::run(
        &txn,
        &rig.window_info(),
        &WindowOp::Maximize,
        agent_desktop_core::InteractionPolicy::headed(),
        budget(),
    )
    .expect_err("a replacement's matching state is not delivery proof");
    assert_eq!(error.code, ErrorCode::WindowNotFound);
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
    let current = Rig::new(Mode::Obey, maximized());
    headed(&current, &WindowOp::Maximize).expect("the current owner confirms");
}

fn seen_in_passing(_: &[WindowWrite]) -> Vec<(u64, WindowFacts)> {
    vec![
        (0, facts(300, 200, 400, 300)),
        (70, facts(60, 90, 400, 300)),
    ]
}

#[test]
fn a_move_seen_only_in_passing_is_not_the_held_result() {
    let rig = Rig::new(Mode::Steps(seen_in_passing), facts(10, 10, 400, 300));
    let error: AdapterError = headed(&rig, &WindowOp::Move { x: 300.0, y: 200.0 })
        .expect_err("the slide kept going past the asked place");
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
    let details = error.details.expect("details");
    assert_eq!(details["observed"]["x"], 60);
    assert_eq!(details["observed"]["y"], 90);
}

#[test]
fn a_move_without_time_for_the_confirmation_pause_is_unverified() {
    let rig = Rig::new(Mode::Obey, facts(300, 200, 400, 300));
    let frames = rig.frames(&[true]);
    let short = Deadline::after(100).expect("a deadline builds");
    let txn = rig.txn(&frames, 0, short);
    let error = crate::system::window::window_op::run(
        &txn,
        &rig.window_info(),
        &WindowOp::Move { x: 300.0, y: 200.0 },
        agent_desktop_core::InteractionPolicy::headed(),
        short,
    )
    .expect_err("two immediate reads cannot prove the place held");
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
    assert_eq!(rig.written().len(), 1);
}

fn shifted_by_the_frame(written: &[WindowWrite]) -> WindowFacts {
    let back = written.iter().any(|write| {
        matches!(
            write,
            WindowWrite::MoveResize {
                x: Some(300),
                y: Some(200),
                ..
            }
        )
    });
    if back {
        facts(300, 200, 520, 380)
    } else {
        facts(301, 222, 520, 380)
    }
}

#[test]
fn no_follow_up_write_follows_a_read_that_cannot_name_the_owner_after_the_first_write() {
    let rig = Rig::new(Mode::React(shifted_by_the_frame), facts(300, 200, 400, 300));
    let frames = rig.frames(&[true]);
    let script = Script {
        unreadable_after_reads: Some(1),
        ..Script::default()
    };
    let txn = rig.scripted(&frames, 0, budget(), script);
    let error = crate::system::window::window_op::run(
        &txn,
        &rig.window_info(),
        &resize(520.0, 380.0),
        agent_desktop_core::InteractionPolicy::headed(),
        budget(),
    )
    .expect_err("the give-back is not authorized");
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
    assert_eq!(
        rig.written().len(),
        1,
        "the move back needs a read that names the owner"
    );
}

#[test]
fn a_replaced_owner_after_the_first_write_stops_the_follow_up_write() {
    let rig = Rig::new(Mode::React(shifted_by_the_frame), facts(300, 200, 400, 300));
    let frames = rig.frames(&[true]);
    let script = Script {
        replaced_after_reads: Some(1),
        ..Script::default()
    };
    let txn = rig.scripted(&frames, 0, budget(), script);
    let error = crate::system::window::window_op::run(
        &txn,
        &rig.window_info(),
        &resize(520.0, 380.0),
        agent_desktop_core::InteractionPolicy::headed(),
        budget(),
    )
    .expect_err("the owner was replaced");
    assert_eq!(error.code, ErrorCode::WindowNotFound);
    assert_eq!(rig.written().len(), 1);
}
