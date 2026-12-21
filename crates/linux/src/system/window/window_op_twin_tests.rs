use agent_desktop_core::{DeliverySemantics, ErrorCode, InteractionPolicy, WindowOp};

use super::fixture::{Mode, Rig, facts};
use super::{budget, resize};
use crate::system::window::window_op::run;

fn rig() -> Rig {
    Rig::with_windows(Mode::Obey, facts(10, 10, 400, 300), 2, true)
}

#[test]
fn an_operation_on_the_inactive_twin_acts_on_the_other_client() {
    let rig = rig();
    rig.set_active(rig.windows[1]);
    let frames = rig.frames(&[false, true]);
    let txn = rig.txn(&frames, 0, budget());
    run(
        &txn,
        &rig.window_info(),
        &resize(520.0, 380.0),
        InteractionPolicy::headed(),
        budget(),
    )
    .expect("the other client is this window");
    assert_eq!(rig.targets()[0], rig.windows[0]);
}

#[test]
fn an_operation_on_the_active_twin_acts_on_the_active_client() {
    let rig = rig();
    rig.set_active(rig.windows[1]);
    let frames = rig.frames(&[true, false]);
    let txn = rig.txn(&frames, 0, budget());
    run(
        &txn,
        &rig.window_info(),
        &resize(520.0, 380.0),
        InteractionPolicy::headed(),
        budget(),
    )
    .expect("the active client is this window");
    assert_eq!(rig.targets()[0], rig.windows[1]);
}

#[test]
fn twins_the_manager_does_not_separate_stay_a_refusal_before_any_write() {
    let rig = rig();
    let frames = rig.frames(&[false, true]);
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
fn three_same_titled_windows_refuse_even_the_active_one() {
    let rig = Rig::with_windows(Mode::Obey, facts(10, 10, 400, 300), 3, true);
    rig.set_active(rig.windows[1]);
    let frames = rig.frames(&[false, true, false]);
    let txn = rig.txn(&frames, 1, budget());
    let error = run(
        &txn,
        &rig.window_info(),
        &WindowOp::Minimize,
        InteractionPolicy::headed(),
        budget(),
    )
    .expect_err("three twins stay ambiguous");
    assert_eq!(error.code, ErrorCode::AmbiguousTarget);
    assert!(rig.written().is_empty());
}
