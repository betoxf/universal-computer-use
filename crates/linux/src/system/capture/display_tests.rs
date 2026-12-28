use agent_desktop_core::ErrorCode;
use std::sync::Arc;

use super::*;
use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};
use crate::system::x11::seam::Seam;
use crate::tree::test_support::helpers::deadline;

fn display_at(id: &str, x: f64, width: f64, scale: f64, primary: bool) -> DisplayInfo {
    DisplayInfo {
        id: id.to_owned(),
        bounds: Rect {
            x,
            y: 0.0,
            width,
            height: 1080.0,
        },
        scale,
        is_primary: primary,
    }
}

fn two() -> Vec<DisplayInfo> {
    vec![
        display_at("left", 0.0, 1920.0, 1.0, false),
        display_at("right", 1920.0, 2560.0, 2.0, true),
    ]
}

#[test]
fn full_screen_picks_the_primary_when_it_is_not_first() {
    let (index, display) = select(&two(), &ScreenshotTarget::FullScreen).expect("a display");
    assert_eq!((index, display.id.as_str()), (1, "right"));
}

#[test]
fn full_screen_with_no_primary_picks_the_first() {
    let mut displays = two();
    displays[1].is_primary = false;
    let (index, _) = select(&displays, &ScreenshotTarget::FullScreen).expect("a display");
    assert_eq!(index, 0);
}

#[test]
fn a_screen_out_of_range_is_invalid_with_the_display_count() {
    let error = select(&two(), &ScreenshotTarget::Screen(5)).expect_err("out of range");
    assert_eq!(error.code, ErrorCode::InvalidArgs);
    assert_eq!(
        error
            .details
            .as_ref()
            .and_then(|d| d["display_count"].as_u64()),
        Some(2)
    );
}

#[test]
fn a_display_that_differs_from_what_the_caller_saw_is_invalid() {
    let mut expected = two()[1].clone();
    expected.bounds.width = 1280.0;
    let target = ScreenshotTarget::Display { index: 1, expected };
    let error = select(&two(), &target).expect_err("changed");
    assert_eq!(error.code, ErrorCode::InvalidArgs);
    let same = ScreenshotTarget::Display {
        index: 1,
        expected: two()[1].clone(),
    };
    assert!(select(&two(), &same).is_ok());
}

#[test]
fn the_scale_of_the_display_with_the_largest_overlap_wins() {
    let rect = Rect {
        x: 1800.0,
        y: 0.0,
        width: 400.0,
        height: 100.0,
    };
    assert!((scale_for(&two(), rect) - 2.0).abs() < f64::EPSILON);
    let leftmost = Rect { x: 1000.0, ..rect };
    assert!((scale_for(&two(), leftmost) - 1.0).abs() < f64::EPSILON);
}

#[test]
fn a_rectangle_on_no_display_has_scale_one() {
    let rect = Rect {
        x: 9000.0,
        y: 9000.0,
        width: 10.0,
        height: 10.0,
    };
    assert!((scale_for(&two(), rect) - 1.0).abs() < f64::EPSILON);
}

#[test]
fn a_display_that_changes_during_the_grab_discards_the_bytes() {
    let before = two();
    assert!(unchanged(&before, 0, &before[0]).is_ok());
    let mut moved = two();
    moved[0].bounds.width = 1280.0;
    let error = unchanged(&moved, 0, &before[0]).expect_err("changed");
    assert_eq!(error.code, ErrorCode::InvalidArgs);
    let error = unchanged(&before[1..], 1, &before[1]).expect_err("gone");
    assert_eq!(error.code, ErrorCode::InvalidArgs);
}

fn capturer_caps(seam: &Seam) -> Arc<SessionCapabilities> {
    Arc::new(SessionCapabilities::for_test(
        DesktopTransport::X11Native(seam.server.display.clone()),
        None,
    ))
}

#[test]
fn a_display_capture_grabs_exactly_the_display_rectangle_from_the_root() {
    let seam = Seam::start();
    seam.paint_root(0x00_c8_32_14);
    let caps = capturer_caps(&seam);
    let bus = crate::system::SharedBus::default();
    let cx = Capturer::new(&caps, &bus);
    let shown = cx
        .displays(deadline(10_000))
        .expect("the display is listed");
    let image = capture(&cx, &ScreenshotTarget::Screen(0), deadline(10_000)).expect("captured");
    assert_eq!((image.width, image.height), (640, 480));
    assert!((shown[0].bounds.width - 640.0).abs() < f64::EPSILON);
    assert!((image.scale_factor - shown[0].scale).abs() < f64::EPSILON);
    let decoded = png::Decoder::new(std::io::Cursor::new(&image.data));
    let mut reader = decoded.read_info().expect("a png");
    let mut pixels = vec![0; reader.output_buffer_size().expect("a size")];
    reader.next_frame(&mut pixels).expect("pixels");
    assert_eq!(&pixels[..3], &[0xc8, 0x32, 0x14]);
}

#[test]
fn an_expected_display_that_differs_before_the_grab_issues_no_grab() {
    let seam = Seam::start();
    let caps = capturer_caps(&seam);
    let bus = crate::system::SharedBus::default();
    let cx = Capturer::new(&caps, &bus);
    let mut expected = cx.displays(deadline(10_000)).expect("listed")[0].clone();
    expected.id = "gone".to_owned();
    let target = ScreenshotTarget::Display { index: 0, expected };
    let error = capture(&cx, &target, deadline(10_000)).expect_err("changed");
    assert_eq!(error.code, ErrorCode::InvalidArgs);
}

#[test]
fn a_display_set_that_cannot_be_listed_is_the_listers_error() {
    let caps = Arc::new(SessionCapabilities::for_test(
        DesktopTransport::X11Native("127.0.0.1:59".to_owned()),
        None,
    ));
    let bus = crate::system::SharedBus::default();
    let cx = Capturer::new(&caps, &bus);
    let error = capture(&cx, &ScreenshotTarget::FullScreen, deadline(10_000)).expect_err("none");
    assert_ne!(error.code, ErrorCode::InvalidArgs);
}
