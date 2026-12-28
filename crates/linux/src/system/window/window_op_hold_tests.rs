use agent_desktop_core::{DeliverySemantics, WindowOp};

use super::fixture::{Mode, Rig, facts};
use super::{headed, resize};
use crate::system::x11::control::control_send::WindowWrite;
use crate::system::x11::control::window_facts::WindowFacts;

fn move_to(x: i32, y: i32) -> WindowWrite {
    WindowWrite::MoveResize {
        x: Some(x),
        y: Some(y),
        width: None,
        height: None,
    }
}

fn moved_back(written: &[WindowWrite]) -> bool {
    written.iter().any(|write| *write == move_to(300, 200))
}

fn shifted_by_the_frame(written: &[WindowWrite]) -> WindowFacts {
    if moved_back(written) {
        facts(300, 200, 520, 380)
    } else {
        facts(301, 222, 520, 380)
    }
}

#[test]
fn a_resize_that_shifts_the_client_gives_the_place_back() {
    let rig = Rig::new(Mode::React(shifted_by_the_frame), facts(300, 200, 400, 300));
    headed(&rig, &resize(520.0, 380.0)).expect("a resize that holds place");
    let writes = rig.written();
    assert_eq!(writes.len(), 2);
    assert_eq!(writes[1], move_to(300, 200));
}

fn fits_only_for_a_moment(_: &[WindowWrite]) -> Vec<(u64, WindowFacts)> {
    vec![(0, facts(0, 0, 5000, 5000)), (60, facts(0, 0, 1280, 800))]
}

#[test]
fn a_size_that_fits_only_for_a_moment_is_not_a_success() {
    let rig = Rig::new(Mode::Steps(fits_only_for_a_moment), facts(0, 0, 400, 300));
    let error = headed(&rig, &resize(5000.0, 5000.0)).expect_err("the toolkit clamped the size");
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
    let details = error.details.expect("details");
    assert_eq!(details["observed"]["width"], 1280);
    assert_eq!(details["observed"]["height"], 800);
}

fn clamped_and_shifted(written: &[WindowWrite]) -> WindowFacts {
    if moved_back(written) {
        facts(300, 200, 900, 500)
    } else {
        facts(301, 222, 900, 500)
    }
}

#[test]
fn a_clamped_resize_that_also_shifted_the_client_still_gives_the_place_back() {
    let rig = Rig::new(Mode::React(clamped_and_shifted), facts(300, 200, 400, 300));
    let error = headed(&rig, &resize(5000.0, 5000.0)).expect_err("clamped");
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
    assert_eq!(rig.written().len(), 2);
    let details = error.details.expect("details");
    assert_eq!(details["observed"]["x"], 300);
    assert_eq!(details["observed"]["y"], 200);
    assert_eq!(details["observed"]["width"], 900);
    assert_eq!(details["observed"]["height"], 500);
}

fn oversize_and_shifted(_: &[WindowWrite]) -> WindowFacts {
    facts(-1200, 0, 5000, 5000)
}

#[test]
fn a_resize_beyond_every_display_is_not_judged_by_the_place_the_manager_gave_it() {
    let rig = Rig::new(Mode::React(oversize_and_shifted), facts(300, 200, 400, 300));
    headed(&rig, &resize(5000.0, 5000.0)).expect("the size was taken");
    assert_eq!(rig.written().len(), 1);
}

fn kept_on_the_display(_: &[WindowWrite]) -> WindowFacts {
    facts(400, 201, 804, 599)
}

#[test]
fn a_resize_the_manager_moved_to_keep_it_on_the_display_is_judged_by_its_size() {
    let rig = Rig::new(Mode::React(kept_on_the_display), facts(400, 450, 494, 291));
    let report = headed(&rig, &resize(804.0, 599.0)).expect("the size held");
    assert_eq!(rig.written().len(), 1);
    assert_eq!(
        report.disposition(),
        DeliverySemantics::delivered_verified()
    );
    let details = report.result.details.expect("details");
    assert_eq!(details["verification_scope"], "window_size");
    assert_eq!(details["observed"]["x"], 400);
    assert_eq!(details["observed"]["y"], 201);
    assert_eq!(details["observed"]["width"], 804);
    assert_eq!(details["observed"]["height"], 599);
}

fn shifted_and_not_given_back(_: &[WindowWrite]) -> WindowFacts {
    facts(301, 222, 520, 380)
}

#[test]
fn a_resize_whose_origin_the_manager_will_not_give_back_still_holds_its_size() {
    let rig = Rig::new(
        Mode::React(shifted_and_not_given_back),
        facts(300, 200, 400, 300),
    );
    let report = headed(&rig, &resize(520.0, 380.0)).expect("the size held");
    assert_eq!(
        report.disposition(),
        DeliverySemantics::delivered_verified()
    );
    let details = report.result.details.expect("details");
    assert_eq!(details["observed"]["x"], 301);
    assert_eq!(details["observed"]["y"], 222);
}

fn clamps_the_vertical_axis(written: &[WindowWrite]) -> WindowFacts {
    match written.last() {
        Some(last) if *last == move_to(340, 200) => facts(340, 190, 520, 380),
        Some(last) if *last == move_to(300, 200) => facts(300, 190, 520, 380),
        _ => facts(0, 190, 520, 380),
    }
}

#[test]
fn a_manager_that_clamps_one_axis_of_the_place_still_gets_the_other_given_back() {
    let rig = Rig::new(
        Mode::React(clamps_the_vertical_axis),
        facts(0, 21, 520, 380),
    );
    rig.remember(crate::tree::Extents {
        x: 300,
        y: 200,
        width: 520,
        height: 380,
    });
    let error = headed(&rig, &WindowOp::Restore).expect_err("y is clamped");
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
    let writes = rig.written();
    assert_eq!(writes.len(), 3);
    assert_eq!(writes[2], move_to(300, 200));
}
