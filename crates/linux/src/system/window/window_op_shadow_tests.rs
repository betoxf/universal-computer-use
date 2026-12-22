use agent_desktop_core::{InteractionPolicy, WindowOp};

use super::fixture::{Mode, Rig, facts};
use super::{budget, resize};
use crate::system::window::window_op::run;
use crate::system::x11::control::control_send::WindowWrite;
use crate::system::x11::control::window_facts::WindowFacts;
use crate::tree::Extents;

const SHADOW: (i32, i32, i32, i32) = (26, 23, 26, 29);

fn client_rectangle(written: &[WindowWrite]) -> WindowFacts {
    let mut at = (206, 72, 866, 629);
    for write in written {
        if let WindowWrite::MoveResize {
            x,
            y,
            width,
            height,
        } = write
        {
            at = (
                x.unwrap_or(at.0),
                y.unwrap_or(at.1),
                width.map_or(at.2, |side| side as i32),
                height.map_or(at.3, |side| side as i32),
            );
        }
    }
    facts(at.0, at.1, at.2, at.3)
}

fn shadowed(mode: Mode) -> Rig {
    let rig = Rig::new(mode, facts(206, 72, 866, 629));
    rig.set_shadow(SHADOW);
    rig
}

fn go(
    rig: &Rig,
    op: &WindowOp,
) -> Result<agent_desktop_core::OperationReport, agent_desktop_core::AdapterError> {
    let mut frames = rig.frames(&[true]);
    frames[0].frame.extents = Some(Extents {
        x: 0,
        y: 0,
        width: 10,
        height: 10,
    });
    let txn = rig.txn(&frames, 0, budget());
    run(
        &txn,
        &rig.window_info(),
        op,
        InteractionPolicy::headed(),
        budget(),
    )
}

#[test]
fn a_move_of_a_shadowed_window_reads_back_where_it_was_asked() {
    let rig = shadowed(Mode::React(client_rectangle));
    go(&rig, &WindowOp::Move { x: 300.0, y: 200.0 }).expect("the move holds");
    assert_eq!(
        rig.written()[0],
        WindowWrite::MoveResize {
            x: Some(274),
            y: Some(177),
            width: None,
            height: None,
        }
    );
}

#[test]
fn a_resize_of_a_shadowed_window_reads_back_the_size_it_was_asked() {
    let rig = shadowed(Mode::React(client_rectangle));
    let report = go(&rig, &resize(814.0, 577.0)).expect("the resize holds");
    let details = report.result.details.expect("details");
    assert_eq!(details["observed"]["x"], 232);
    assert_eq!(details["observed"]["width"], 814);
    assert_eq!(
        rig.written()[0],
        WindowWrite::MoveResize {
            x: None,
            y: None,
            width: Some(866),
            height: Some(629),
        }
    );
}

fn clamped(_: &[WindowWrite]) -> WindowFacts {
    facts(206, 72, 696, 431)
}

#[test]
fn a_resize_the_manager_clamped_reports_the_visible_size_it_held() {
    let rig = shadowed(Mode::React(clamped));
    let error = go(&rig, &resize(700.0, 450.0)).expect_err("a clamp");
    let details = error.details.expect("details");
    assert_eq!(details["requested"]["width"], 700);
    assert_eq!(details["requested"]["height"], 450);
    assert_eq!(details["observed"]["x"], 232);
    assert_eq!(details["observed"]["y"], 95);
    assert_eq!(details["observed"]["width"], 644);
    assert_eq!(details["observed"]["height"], 379);
}
