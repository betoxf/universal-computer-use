use agent_desktop_core::{ErrorCode, ProcessId, WindowState};

use super::*;
use crate::system::x11::MonitorFault;
use crate::tree::test_support::helpers::deadline;

fn extents(x: i32, y: i32, width: i32, height: i32) -> Extents {
    Extents {
        x,
        y,
        width,
        height,
    }
}

fn drawable(rect: Extents, parent: Option<u32>, map_state: MapState) -> DrawableInfo {
    DrawableInfo {
        rect,
        parent,
        depth: 24,
        map_state,
        override_redirect: false,
        shadow: None,
    }
}

const CLIENT: u32 = 10;
const FRAME: u32 = 20;

fn framed() -> Geometry {
    let client = drawable(extents(1, 38, 1000, 700), Some(FRAME), MapState::Viewable);
    let frame = drawable(extents(100, 100, 1002, 739), None, MapState::Viewable);
    geometry_of(&client, Some((FRAME, &frame)), false).expect("a geometry")
}

fn bare() -> Geometry {
    let client = drawable(extents(100, 138, 1000, 700), None, MapState::Viewable);
    geometry_of(&client, None, false).expect("a geometry")
}

fn bounds(x: f64, y: f64, width: f64, height: f64) -> Option<Rect> {
    Some(Rect {
        x,
        y,
        width,
        height,
    })
}

fn reason_of(error: &AdapterError) -> Option<&str> {
    error
        .details
        .as_ref()
        .and_then(|details| details["reason"].as_str())
}

fn window(instance: Option<&str>) -> WindowInfo {
    WindowInfo {
        id: "w1".to_owned(),
        title: "Editor".to_owned(),
        app: "editor".to_owned(),
        pid: ProcessId::new(4),
        process_instance: instance.map(str::to_owned),
        bounds: None,
        state: WindowState::default(),
    }
}

#[test]
fn a_window_without_a_process_instance_is_invalid_and_not_delivered() {
    let error = needs_instance(&window(None)).expect_err("refused");
    assert_eq!(error.code, ErrorCode::InvalidArgs);
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    assert!(needs_instance(&window(Some("instance"))).is_ok());
}

#[test]
fn a_stopped_process_is_app_unresponsive_and_names_the_process() {
    let error = stopped(&window(Some("instance")));
    assert_eq!(error.code, ErrorCode::AppUnresponsive);
    assert!(error.message.contains("editor"), "{}", error.message);
    let details = error.details.expect("details");
    assert_eq!(details["pid"].as_u64(), Some(4));
    assert_eq!(details["process_instance"].as_str(), Some("instance"));
}

#[test]
fn a_client_side_shadow_is_cropped_from_the_captured_client_area() {
    let mut client = drawable(extents(1, 38, 1000, 700), Some(FRAME), MapState::Viewable);
    client.shadow = Some(FrameExtents {
        left: 14,
        right: 14,
        top: 10,
        bottom: 24,
    });
    let frame = drawable(extents(100, 100, 1002, 739), None, MapState::Viewable);
    let geometry = geometry_of(&client, Some((FRAME, &frame)), false).expect("a geometry");
    let plan = plan_of(&geometry, bounds(15.0, 48.0, 972.0, 666.0), false, CLIENT).expect("a plan");
    assert_eq!(plan.drawable, CLIENT);
    assert_eq!(
        (plan.area.x, plan.area.y, plan.area.width, plan.area.height),
        (14, 10, 972, 666)
    );
}

#[test]
fn an_invalid_shadow_is_ignored() {
    let rect = extents(0, 0, 20, 20);
    for shadow in [
        FrameExtents {
            left: 10,
            right: 10,
            top: 0,
            bottom: 0,
        },
        FrameExtents {
            left: 1_000,
            right: i32::MAX as u32,
            top: 0,
            bottom: 0,
        },
        FrameExtents {
            left: 0,
            right: 0,
            top: 1_000,
            bottom: i32::MAX as u32,
        },
    ] {
        assert_eq!(inside_shadow(rect, Some(shadow)), (rect, (0, 0)));
    }
}

#[test]
fn an_unmapped_window_names_the_missing_compositor_and_asks_for_a_restore() {
    for compositing in [false, true] {
        let client = drawable(extents(1, 38, 1000, 700), Some(FRAME), MapState::Unmapped);
        let error = geometry_of(&client, None, compositing).expect_err("minimised");
        assert_eq!(error.code, ErrorCode::InvalidArgs);
        assert_eq!(
            error.message.contains("does not composite"),
            !compositing,
            "{}",
            error.message
        );
        assert!(
            error
                .suggestion
                .as_deref()
                .is_some_and(|text| text.contains("restore")),
            "{:?}",
            error.suggestion
        );
    }
}

#[test]
fn a_window_that_closes_during_the_grab_is_stale() {
    let error = grab_failure(GrabError::Gone, deadline(5_000));
    assert_eq!(error.code, ErrorCode::StaleRef);
}

#[test]
fn a_viewable_window_the_server_cannot_read_is_off_screen_not_minimised() {
    let error = grab_failure(GrabError::OffScreen, deadline(5_000));
    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert_eq!(reason_of(&error), Some("off_screen"));
}

#[test]
fn the_grab_error_codes_match_the_table() {
    for (failure, code) in [
        (GrabError::Gone, ErrorCode::StaleRef),
        (GrabError::Resource, ErrorCode::ActionFailed),
        (GrabError::OffScreen, ErrorCode::ActionFailed),
        (GrabError::Timeout, ErrorCode::Timeout),
    ] {
        assert_eq!(grab_failure(failure, deadline(5_000)).code, code);
    }
}

#[test]
fn a_clear_window_is_read_plain_and_a_covered_or_unknown_one_through_the_redirect() {
    assert_eq!(route_of(false, Cover::Clear), Route::Plain);
    assert_eq!(route_of(false, Cover::Covered), Route::Redirect);
    assert_eq!(route_of(false, Cover::Unknown), Route::Redirect);
}

#[test]
fn the_same_cover_on_a_compositing_session_still_grabs_plain() {
    for cover in [Cover::Clear, Cover::Covered, Cover::Unknown] {
        assert_eq!(route_of(true, cover), Route::Plain);
    }
}

#[test]
fn an_unproven_redirect_refuses_as_covered() {
    let error = settled_grab(
        Route::Redirect,
        Err(GrabError::UnprovenPaint),
        deadline(5_000),
    )
    .err()
    .expect("covered");
    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert_eq!(reason_of(&error), Some("covered"));
    assert!(
        error
            .suggestion
            .as_deref()
            .unwrap_or_default()
            .contains("focus-window")
    );
}

#[test]
fn redirect_failures_preserve_the_cause_without_false_focus_advice() {
    for (failure, code, reason) in [
        (GrabError::Timeout, ErrorCode::Timeout, None),
        (GrabError::Resource, ErrorCode::ActionFailed, None),
        (GrabError::Unviewable, ErrorCode::ActionFailed, None),
        (
            GrabError::OffScreen,
            ErrorCode::ActionFailed,
            Some("off_screen"),
        ),
        (
            GrabError::Fault(MonitorFault::Unreadable),
            ErrorCode::ActionFailed,
            None,
        ),
        (
            GrabError::Fault(MonitorFault::Unreachable(":missing".to_owned())),
            ErrorCode::PlatformNotSupported,
            None,
        ),
        (
            GrabError::UnprovenPaint,
            ErrorCode::ActionFailed,
            Some("covered"),
        ),
    ] {
        let error = settled_grab(Route::Redirect, Err(failure), deadline(5_000))
            .err()
            .expect("no image");
        assert_eq!(error.code, code);
        assert_eq!(reason_of(&error), reason);
        assert_eq!(
            error
                .suggestion
                .as_deref()
                .unwrap_or_default()
                .contains("focus-window"),
            reason == Some("covered")
        );
    }
}

#[test]
fn an_unproven_paint_on_a_plain_grab_is_not_called_covered() {
    let error = settled_grab(Route::Plain, Err(GrabError::UnprovenPaint), deadline(5_000))
        .err()
        .expect("no image");
    assert_eq!(reason_of(&error), None);
}

fn unproven() -> Option<Rect> {
    bounds(100.0, 100.0, 1000.0, 900.0)
}

#[test]
fn bounds_no_drawable_matches_return_the_client_area_from_screenshot() {
    let plan = plan_of(&framed(), unproven(), false, CLIENT).expect("a plan");
    assert_eq!(plan.drawable, CLIENT);
    assert_eq!((plan.area.width, plan.area.height), (1000, 700));
}

#[test]
fn a_window_manager_frame_with_invisible_borders_is_not_captured_when_bounds_name_the_client() {
    let client = drawable(extents(14, 49, 600, 900), Some(FRAME), MapState::Viewable);
    let frame = drawable(extents(26, 20, 628, 966), None, MapState::Viewable);
    let geometry = geometry_of(&client, Some((FRAME, &frame)), false).expect("a geometry");
    for strict in [false, true] {
        let plan =
            plan_of(&geometry, bounds(40.0, 69.0, 600.0, 900.0), strict, CLIENT).expect("a plan");
        assert_eq!(plan.drawable, CLIENT);
        assert_eq!(
            (plan.area.x, plan.area.y, plan.area.width, plan.area.height),
            (0, 0, 600, 900)
        );
    }
}

#[test]
fn bounds_no_drawable_matches_refuse_the_debug_frame() {
    let error = plan_of(&framed(), unproven(), true, CLIENT).expect_err("unproven");
    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert_eq!(
        error.message,
        "No drawable of the window matches the bounds the window reports"
    );
    assert_eq!(
        error.suggestion.as_deref(),
        Some("Capture the window with 'screenshot --window-id' instead")
    );
    assert_eq!(reason_of(&error), None);
}

#[test]
fn missing_bounds_refuse_the_debug_frame_but_not_screenshot() {
    for geometry in [framed(), bare()] {
        let plan = plan_of(&geometry, None, false, CLIENT).expect("a plan");
        assert_eq!(plan.drawable, CLIENT);
        let error = plan_of(&geometry, None, true, CLIENT).expect_err("unproven");
        assert_eq!(error.code, ErrorCode::ActionFailed);
    }
}

#[test]
fn bounds_that_fit_the_frame_return_the_frame_and_bounds_that_fit_the_client_the_client() {
    let frame =
        plan_of(&framed(), bounds(100.0, 100.0, 1000.0, 737.0), true, CLIENT).expect("a plan");
    assert_eq!(frame.drawable, FRAME);
    assert_eq!(
        (
            frame.area.x,
            frame.area.y,
            frame.area.width,
            frame.area.height
        ),
        (0, 0, 1002, 739)
    );
    let client =
        plan_of(&framed(), bounds(100.0, 138.0, 1000.0, 700.0), true, CLIENT).expect("a plan");
    assert_eq!(client.drawable, CLIENT);
}

fn square(side: i32) -> Geometry {
    let client = drawable(extents(0, 0, side, side), None, MapState::Viewable);
    geometry_of(&client, None, false).expect("a geometry")
}

#[test]
fn an_image_over_the_pixel_cap_is_refused_before_the_grab() {
    let side = 9_000;
    let error = plan_of(
        &square(side),
        bounds(0.0, 0.0, f64::from(side), f64::from(side)),
        false,
        CLIENT,
    )
    .expect_err("too large");
    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert_eq!(error.message, "The window is too large to capture");
    assert_eq!(
        error.suggestion.as_deref(),
        Some("Make the window smaller, then retry")
    );
    let at_cap = plan_of(
        &square(8_192),
        bounds(0.0, 0.0, 8_192.0, 8_192.0),
        false,
        CLIENT,
    )
    .expect("a plan at the cap");
    assert_eq!((at_cap.area.width, at_cap.area.height), (8_192, 8_192));
}

fn two_displays() -> Vec<DisplayInfo> {
    let display = |id: &str, x: f64, scale: f64, primary: bool| DisplayInfo {
        id: id.to_owned(),
        bounds: Rect {
            x,
            y: 0.0,
            width: 1920.0,
            height: 1080.0,
        },
        scale,
        is_primary: primary,
    };
    vec![
        display("left", 0.0, 1.0, true),
        display("right", 1920.0, 2.0, false),
    ]
}

#[test]
fn the_scale_comes_from_the_display_with_the_largest_overlap_and_is_one_without_displays() {
    let straddling = bounds(1800.0, 100.0, 1000.0, 737.0);
    let scale = scale_of(Some(&two_displays()), straddling, extents(0, 0, 1, 1));
    assert!((scale - 2.0).abs() < f64::EPSILON);
    let none = scale_of(None, straddling, extents(0, 0, 1, 1));
    assert!((none - 1.0).abs() < f64::EPSILON);
}
