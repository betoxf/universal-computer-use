use agent_desktop_core::{DeliverySemantics, ErrorCode, Point};

use super::*;
use crate::system::display::wayland_outputs::OutputInfo;
use crate::tree::placement::transform::Uncalibrated;

fn output(name: &str, x: i32, y: i32, width: i32, height: i32) -> OutputInfo {
    OutputInfo {
        name: name.into(),
        x,
        y,
        width,
        height,
        scale: 1.0,
        transform: 0,
    }
}

fn two_outputs() -> OutputLayout {
    OutputLayout {
        outputs: vec![
            output("DP-1", -1920, 0, 1920, 1080),
            output("HDMI-A-1", 0, 0, 1280, 720),
        ],
        positioned: true,
    }
}

fn cause(error: &AdapterError) -> &str {
    error.details.as_ref().expect("details")["cause"]
        .as_str()
        .expect("a cause")
}

#[test]
fn a_point_maps_to_its_output_in_that_outputs_own_coordinates() {
    let layout = two_outputs();
    let on_second = aim_at(&layout, &Point { x: 100.0, y: 50.0 }).unwrap();
    assert_eq!(
        (
            on_second.output.as_str(),
            on_second.local.x,
            on_second.local.y
        ),
        ("HDMI-A-1", 100.0, 50.0)
    );
    let on_first = aim_at(
        &layout,
        &Point {
            x: -1820.0,
            y: 70.0,
        },
    )
    .unwrap();
    assert_eq!(
        (on_first.output.as_str(), on_first.local.x, on_first.local.y),
        ("DP-1", 100.0, 70.0)
    );
}

#[test]
fn a_layout_without_positions_refuses_before_delivery_and_names_the_mapping() {
    let layout = OutputLayout {
        outputs: vec![output("HEADLESS-1", 0, 0, 1280, 720)],
        positioned: false,
    };
    let error = aim_at(&layout, &Point { x: 5.0, y: 5.0 }).unwrap_err();
    assert_eq!(error.code, ErrorCode::ActionNotSupported);
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    assert_eq!(cause(&error), "no_output_positions");
    assert_eq!(error.details.as_ref().unwrap()["reason"], "display_mapping");
}

#[test]
fn a_point_outside_every_output_is_refused_unsent() {
    let error = aim_at(&two_outputs(), &Point { x: 1280.0, y: 10.0 }).unwrap_err();
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    assert_eq!(cause(&error), "point_outside_output");
}

#[test]
fn a_fractional_point_maps_to_the_output_of_the_pixel_it_lands_on() {
    let layout = OutputLayout {
        outputs: vec![
            output("DP-1", 0, 0, 1920, 1080),
            output("HDMI-A-1", 1920, 0, 1280, 720),
        ],
        positioned: true,
    };
    let landed = aim_at(
        &layout,
        &Point {
            x: 1919.5,
            y: 400.0,
        },
    )
    .unwrap();
    let dispatched = aim_at(
        &layout,
        &Point {
            x: 1920.0,
            y: 400.0,
        },
    )
    .unwrap();
    assert_eq!(landed, dispatched);
    assert_eq!(
        (landed.output.as_str(), landed.local.x, landed.local.y),
        ("HDMI-A-1", 0.0, 400.0)
    );
    let before = aim_at(
        &layout,
        &Point {
            x: 1919.4,
            y: 400.0,
        },
    )
    .unwrap();
    assert_eq!(
        (before.output.as_str(), before.local.x, before.local.y),
        ("DP-1", 1919.0, 400.0)
    );
}

#[test]
fn a_ref_click_on_an_uncalibrated_surface_names_the_sandbox() {
    let error = uncalibrated_surface("click", Uncalibrated::RatioUnmatched);
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    assert_eq!(cause(&error), "ratio_unmatched");
    assert_eq!(error.details.as_ref().unwrap()["reason"], "display_mapping");
    assert!(
        error
            .suggestion
            .as_deref()
            .unwrap_or_default()
            .contains("sandbox")
    );
}
