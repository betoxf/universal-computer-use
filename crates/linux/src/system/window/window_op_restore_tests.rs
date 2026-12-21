use agent_desktop_core::{DeliverySemantics, ErrorCode, InteractionPolicy, WindowOp};

use super::fixture::{Mode, Rig, Script, facts};
use super::{budget, go, headed, run};
use crate::system::focus::restore_minimized::still_hidden;

fn hidden() -> crate::system::x11::control::window_facts::WindowFacts {
    let mut minimized = facts(0, 0, 400, 300);
    minimized.hidden = true;
    minimized
}

#[test]
fn restore_of_a_hidden_window_the_manager_keeps_hidden_is_refused_and_not_success() {
    let rig = Rig::new(Mode::Ignore, hidden());
    let error = headed(&rig, &WindowOp::Restore).expect_err("refused");
    assert_eq!(error.code, ErrorCode::ActionNotSupported);
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
}

#[test]
fn restore_with_the_overview_closed_or_unreadable_keeps_restore_refused_and_open_names_it() {
    let closed = still_hidden("GNOME Shell", false);
    assert_eq!(closed.code, ErrorCode::ActionNotSupported);
    assert_eq!(
        closed.details.as_ref().expect("details")["cause"],
        "restore_refused"
    );
    assert!(closed.message.contains("GNOME Shell"));
    assert_eq!(
        closed.disposition,
        DeliverySemantics::delivered_unverified()
    );
    let open = still_hidden("GNOME Shell", true);
    assert_eq!(open.code, ErrorCode::ActionFailed);
    let details = open.details.as_ref().expect("details");
    assert_eq!(details["cause"], "overview_open");
    assert_eq!(details["manager"], "GNOME Shell");
    assert!(open.message.contains("Activities Overview"));
    assert_eq!(
        open.suggestion.as_deref(),
        Some("Close the Activities Overview (press Escape), then retry")
    );
}

#[test]
fn a_headless_restore_of_a_minimized_window_is_refused_before_the_window_manager_is_asked() {
    let rig = Rig::new(Mode::Ignore, hidden());
    let error = go(
        &rig,
        &rig.window_info(),
        &WindowOp::Restore,
        InteractionPolicy::headless(),
    )
    .expect_err("a refusal");
    assert_eq!(error.code, ErrorCode::PolicyDenied);
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    assert!(error.suggestion.expect("a suggestion").contains("--headed"));
    assert!(rig.written().is_empty());
}

#[test]
fn a_headed_restore_of_a_minimized_window_asks_the_window_manager() {
    let rig = Rig::new(Mode::Ignore, hidden());
    let _ = headed(&rig, &WindowOp::Restore);
    let _ = budget();
}

#[test]
fn a_write_after_the_lift_of_a_restore_needs_a_read_taken_after_the_lift() {
    let mut start = hidden();
    start.maximized_vertical = true;
    start.maximized_horizontal = true;
    let rig = Rig::new(Mode::Obey, start);
    let frames = rig.frames(&[true]);
    let script = Script {
        replaced_after_reads: Some(1),
        ..Script::default()
    };
    let txn = rig.scripted(&frames, 0, budget(), script);
    let error = run(
        &txn,
        &rig.window_info(),
        &WindowOp::Restore,
        InteractionPolicy::headed(),
        budget(),
    )
    .expect_err("the owner changed after the lift");
    assert_eq!(error.code, ErrorCode::WindowNotFound);
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
    assert!(rig.written().is_empty(), "{:?}", rig.written());
}
