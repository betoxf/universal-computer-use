use agent_desktop_core::{DisplayInfo, ErrorCode};

use super::*;
use crate::system::capture::wayland_crop::pixel_rect;
use crate::system::display::wayland_displays;

const DESKTOP: (u32, u32) = (6200, 2880);

fn mode(width: i32, height: i32) -> Mode {
    (
        format!("{width}x{height}"),
        width,
        height,
        60.0,
        1.0,
        Vec::new(),
        Properties::from([("is-current".to_owned(), OwnedValue::from(true))]),
    )
}

fn connector(name: &str) -> Spec {
    (name.to_owned(), String::new(), String::new(), String::new())
}

fn panel(name: &str, width: i32, height: i32) -> Physical {
    (
        connector(name),
        vec![mode(width, height)],
        Properties::new(),
    )
}

fn monitor(x: i32, y: i32, scale: f64, transform: u32, primary: bool, name: &str) -> Logical {
    (
        x,
        y,
        scale,
        transform,
        primary,
        vec![connector(name)],
        Properties::new(),
    )
}

fn state(layout: u32, panels: Vec<Physical>, monitors: Vec<Logical>) -> Reply {
    (
        0,
        panels,
        monitors,
        Properties::from([("layout-mode".to_owned(), OwnedValue::from(layout))]),
    )
}

fn one_monitor(transform: u32, layout: u32, scale: f64) -> LogicalMonitor {
    let reply = state(
        layout,
        vec![panel("eDP-1", 1920, 1080)],
        vec![monitor(0, 0, scale, transform, true, "eDP-1")],
    );
    let mut monitors = assemble(reply).expect("a transform this tool knows");
    assert_eq!(monitors.len(), 1);
    monitors.remove(0)
}

#[test]
fn a_quarter_turn_trades_the_dimensions_of_the_mode() {
    let turned = one_monitor(1, 1, 1.0);
    assert_eq!((turned.width, turned.height), (1080, 1920));
}

#[test]
fn a_half_turn_keeps_the_dimensions_of_the_mode() {
    let turned = one_monitor(2, 1, 1.0);
    assert_eq!((turned.width, turned.height), (1920, 1080));
}

#[test]
fn a_logical_layout_divides_the_turned_size_by_the_scale() {
    let turned = one_monitor(3, 1, 2.0);
    assert_eq!((turned.width, turned.height), (540, 960));
}

#[test]
fn a_physical_layout_keeps_the_turned_mode_size_unscaled() {
    let turned = one_monitor(5, 2, 2.0);
    assert_eq!((turned.width, turned.height), (1080, 1920));
}

#[test]
fn a_transform_this_tool_cannot_turn_is_refused() {
    let reply = state(
        1,
        vec![panel("eDP-1", 1920, 1080)],
        vec![monitor(0, 0, 1.0, 8, true, "eDP-1")],
    );
    let error = assemble(reply).expect_err("a transform Wayland does not define");
    assert_eq!(error.code, ErrorCode::PlatformNotSupported);
    let details = error.details.expect("a reason");
    assert_eq!(details["reason"], "monitor_transform");
    assert_eq!(details["transform"], 8);
}

#[test]
fn a_bad_transform_stays_an_error_and_a_known_one_yields_its_monitors() {
    let reply = state(
        1,
        vec![panel("eDP-1", 1920, 1080)],
        vec![monitor(0, 0, 1.0, 8, true, "eDP-1")],
    );
    let error = Some(assemble(reply))
        .transpose()
        .expect_err("a transform Wayland does not define");
    assert_eq!(error.code, ErrorCode::PlatformNotSupported);
    let reply = state(
        1,
        vec![panel("eDP-1", 1920, 1080)],
        vec![monitor(0, 0, 1.0, 1, true, "eDP-1")],
    );
    let monitors = Some(assemble(reply))
        .transpose()
        .expect("a transform this tool knows")
        .expect("one monitor");
    assert_eq!(monitors.len(), 1);
}

fn mixed_scale_desktop() -> Vec<DisplayInfo> {
    let reply = state(
        1,
        vec![panel("eDP-1", 1920, 1080), panel("DP-2", 2560, 1440)],
        vec![
            monitor(0, 0, 2.0, 1, true, "eDP-1"),
            monitor(540, 0, 1.0, 0, false, "DP-2"),
        ],
    );
    wayland_displays(assemble(reply).expect("two transforms this tool knows"))
}

#[test]
fn a_turned_monitor_of_two_scales_is_as_tall_as_its_mode_is_wide() {
    let all = mixed_scale_desktop();
    let turned = &all[0];
    assert_eq!((turned.bounds.width, turned.bounds.height), (540.0, 960.0));
    let (rect, scale) = pixel_rect(turned, &all, DESKTOP).expect("a proven rectangle");
    assert_eq!(
        (rect.x, rect.y, rect.width, rect.height),
        (0, 0, 1080, 1920)
    );
    assert_eq!(scale, 2.0);
}

#[test]
fn a_turned_monitor_among_two_scales_crops_no_pixel_of_its_neighbour() {
    let all = mixed_scale_desktop();
    let (turned, neighbour) = (&all[0], &all[1]);
    let (turned_rect, _) = pixel_rect(turned, &all, DESKTOP).expect("the turned monitor");
    let (neighbour_rect, _) = pixel_rect(neighbour, &all, DESKTOP).expect("the neighbour");
    assert_eq!(turned_rect.x + turned_rect.width, neighbour_rect.x);
    assert_eq!(neighbour_rect.x + neighbour_rect.width, DESKTOP.0);
    assert_eq!(neighbour_rect.y + neighbour_rect.height, DESKTOP.1);
}
