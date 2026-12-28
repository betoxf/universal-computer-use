use agent_desktop_core::Point;

use super::validate;
use crate::system::x11::protocol::WindowX11State;
use crate::tree::placement::Placement;
use crate::tree::placement::transform::{Space, Transform};
use crate::tree::test_support::helpers::rect;

fn placed(scale: u8) -> Placement {
    Placement {
        node: Some(rect(30, 10, 50, 20)),
        frame: Some(rect(0, 0, 400, 300)),
        x11: Some(WindowX11State {
            client_id: 7,
            hidden: false,
            client_origin: (100, 100),
            shadow: (0, 0, 0, 0),
        }),
        transform: Some(Transform::at_for_test(scale * 4, (100, 100), Space::Window)),
        ..Placement::default()
    }
}

#[test]
fn a_point_is_judged_in_window_coordinates_at_every_scale() {
    let point = Point { x: 180.0, y: 140.0 };
    assert!(validate(&point, &placed(2), false).is_ok());
    assert!(validate(&point, &placed(1), false).is_err());
    let at_one = Point { x: 140.0, y: 115.0 };
    assert!(validate(&at_one, &placed(1), false).is_ok());
    assert!(validate(&at_one, &placed(2), false).is_err());
}

#[test]
fn a_point_just_outside_the_scaled_node_is_refused() {
    for point in [
        Point { x: 159.0, y: 140.0 },
        Point { x: 261.0, y: 140.0 },
        Point { x: 180.0, y: 119.0 },
        Point { x: 180.0, y: 161.0 },
    ] {
        assert!(validate(&point, &placed(2), false).is_err(), "{point:?}");
    }
    assert!(validate(&Point { x: 160.0, y: 120.0 }, &placed(2), false).is_ok());
}

#[test]
fn an_uncalibrated_frame_is_refused_as_display_mapping_before_any_point_is_judged() {
    use crate::tree::placement::transform::{Transform, Uncalibrated};
    for reason in [Uncalibrated::RatioUnmatched, Uncalibrated::OriginDisagrees] {
        let mut placement = placed(1);
        placement.transform = Some(Transform::Uncalibrated(reason));
        let inside = Point { x: 140.0, y: 115.0 };
        let error = validate(&inside, &placement, false).expect_err("no calibration, no aim");
        let details = error.details.expect("details");
        assert_eq!(details["reason"], "display_mapping");
        assert_eq!(details["cause"], reason.as_str());
        assert_eq!(details["physical_delivery_started"], false);
    }
}

#[test]
fn a_window_space_frame_is_aimed_through_its_calibration() {
    let point = Point { x: 180.0, y: 140.0 };
    let mut placement = placed(2);
    assert!(validate(&point, &placement, false).is_ok());
    placement.transform = Some(Transform::at_for_test(8, (130, 100), Space::Window));
    assert!(validate(&point, &placement, false).is_err());
}

#[test]
fn a_window_that_changed_since_the_aim_refuses_the_point() {
    use super::require_aimed_epoch;
    let aimed = Transform::at_for_test(8, (100, 100), Space::Window);
    let moved = Transform::at_for_test(8, (140, 100), Space::Window);
    let aimed_epoch = aimed.calibration().expect("calibrated").epoch();
    assert!(require_aimed_epoch(Some(&aimed_epoch), Some(&aimed)).is_ok());
    assert!(require_aimed_epoch(None, Some(&moved)).is_ok());
    assert!(require_aimed_epoch(Some(&aimed_epoch), Some(&moved)).is_err());
}

#[test]
fn a_popup_frame_drawn_at_another_scale_is_refused_as_display_mapping() {
    let mut placement = Placement {
        node: Some(rect(0, 0, 50, 20)),
        frame: Some(rect(0, 0, 120, 40)),
        transform: Some(Transform::Uncalibrated(
            crate::tree::placement::transform::Uncalibrated::PopupUnmeasured,
        )),
        ..Placement::default()
    };
    let error = validate(&Point { x: 10.0, y: 10.0 }, &placement, false).expect_err("refused");
    assert_eq!(error.details.expect("details")["cause"], "popup_unmeasured");
    placement.transform = None;
    assert!(validate(&Point { x: 10.0, y: 10.0 }, &placement, false).is_err());
}
