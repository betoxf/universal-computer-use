use agent_desktop_core::{Deadline, DeliverySemantics, WindowOp};

use super::fixture::{Mode, Rig, facts};
use super::headed;
use crate::system::x11::control::control_send::WindowWrite;
use crate::system::x11::control::window_facts::WindowFacts;
use crate::tree::Extents;

fn place() -> Extents {
    Extents {
        x: 120,
        y: 90,
        width: 500,
        height: 380,
    }
}

fn maximized() -> WindowFacts {
    let mut full = facts(0, 21, 640, 459);
    full.maximized_vertical = true;
    full.maximized_horizontal = true;
    full
}

fn move_to(x: i32, y: i32) -> WindowWrite {
    WindowWrite::MoveResize {
        x: Some(x),
        y: Some(y),
        width: None,
        height: None,
    }
}

fn unmaximized_then_placed(written: &[WindowWrite]) -> WindowFacts {
    if written.contains(&move_to(120, 90)) {
        facts(120, 90, 500, 380)
    } else {
        facts(121, 112, 500, 380)
    }
}

#[test]
fn a_restore_gives_back_the_remembered_place_with_a_move_of_the_client() {
    let rig = Rig::new(Mode::React(unmaximized_then_placed), maximized());
    rig.remember(place());
    headed(&rig, &WindowOp::Restore).expect("a restore");
    let writes = rig.written();
    assert_eq!(writes.len(), 2);
    assert_eq!(writes[0], WindowWrite::SetMaximized(false));
    assert_eq!(writes[1], move_to(120, 90));
    assert_eq!(rig.remembered(), None);
}

fn never_placed(_: &[WindowWrite]) -> WindowFacts {
    facts(121, 112, 500, 380)
}

#[test]
fn a_place_the_manager_did_not_give_back_is_unverified_and_stays_remembered() {
    let rig = Rig::new(Mode::React(never_placed), maximized());
    rig.remember(place());
    let error = headed(&rig, &WindowOp::Restore).expect_err("a miss");
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
    assert_eq!(rig.remembered(), Some(place()));
}

fn skips_a_move_to_the_place_it_believes_current(written: &[WindowWrite]) -> WindowFacts {
    match written.last() {
        Some(last) if *last == move_to(160, 90) => facts(160, 90, 500, 380),
        Some(last) if *last == move_to(120, 90) && written.contains(&move_to(160, 90)) => {
            facts(120, 90, 500, 380)
        }
        _ => facts(121, 112, 500, 380),
    }
}

#[test]
fn a_manager_that_skips_a_move_to_the_place_it_believes_is_current_is_nudged_away_and_back() {
    let rig = Rig::new(
        Mode::React(skips_a_move_to_the_place_it_believes_current),
        maximized(),
    );
    rig.remember(place());
    headed(&rig, &WindowOp::Restore).expect("a restore");
    let writes = rig.written();
    assert_eq!(writes.len(), 4);
    assert!(matches!(
        &writes[2],
        WindowWrite::MoveResize {
            x: Some(160),
            y: Some(90),
            ..
        }
    ));
}

#[test]
fn a_restore_without_time_to_confirm_keeps_the_remembered_place() {
    let rig = Rig::new(Mode::Obey, facts(120, 90, 500, 380));
    rig.remember(place());
    let frames = rig.frames(&[true]);
    let txn = rig.txn(
        &frames,
        0,
        Deadline::after(60_000).expect("a deadline builds"),
    );
    let error = crate::system::window::window_op::run(
        &txn,
        &rig.window_info(),
        &WindowOp::Restore,
        agent_desktop_core::InteractionPolicy::headed(),
        Deadline::after(100).expect("a deadline builds"),
    )
    .expect_err("the give-back needs a full confirmation pause");
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
    assert_eq!(rig.remembered(), Some(place()));
}

fn slide_through_then_placed(written: &[WindowWrite]) -> Vec<(u64, WindowFacts)> {
    if written.contains(&move_to(120, 90)) {
        vec![(0, facts(120, 90, 500, 380))]
    } else {
        vec![
            (0, facts(80, 40, 500, 380)),
            (20, facts(121, 112, 500, 380)),
        ]
    }
}

#[test]
fn a_place_the_unmaximize_slide_only_passed_through_is_still_written_to() {
    let rig = Rig::new(Mode::Steps(slide_through_then_placed), maximized());
    rig.remember(place());
    headed(&rig, &WindowOp::Restore).expect("the give-back lands");
    let writes = rig.written();
    assert_eq!(writes.len(), 2);
    assert_eq!(writes[1], move_to(120, 90));
}

fn placed_by_the_write(written: &[WindowWrite]) -> WindowFacts {
    if written.contains(&move_to(120, 90)) {
        facts(120, 90, 500, 380)
    } else {
        facts(160, 90, 500, 380)
    }
}

#[test]
fn a_retried_restore_of_an_unmaximized_window_still_gives_back_the_place_that_was_kept() {
    let rig = Rig::new(Mode::React(placed_by_the_write), facts(160, 90, 500, 380));
    rig.remember(place());
    headed(&rig, &WindowOp::Restore).expect("the retry applies the place");
    let writes = rig.written();
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0], move_to(120, 90));
    assert_eq!(rig.remembered(), None);
}
