use agent_desktop_core::{
    AdapterError, DragParams, ErrorCode, MAX_DRAG_DURATION_MS, MouseButton, MouseEvent,
    MouseEventKind, Point,
};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, InputFocus, PropMode};
use x11rb::wrapper::ConnectionExt;

use super::tests::{own_backend_name, refused};
use super::topmost_at;
use super::x11_tests::{lease, x11};
use crate::system::display::session_capabilities::SessionCapabilities;
use crate::system::x11::identity::ClientTitles;
use crate::system::x11::seam::Seam;
use crate::system::x11::{ClientList, X11Client};
use crate::tree::Extents;
use crate::tree::test_support::atspi_seam::{AtspiSeam, Scene, drive};

const TEST: &str = "system::process::consent_surface::pixel_tests::";

const LEFT: i16 = 100;
const TOP: i16 = 100;
const WIDTH: i32 = 200;
const HEIGHT: i32 = 150;

const BESIDE: Point = Point { x: 400.0, y: 300.0 };

fn consent_window_at_100(seam: &AtspiSeam) -> ((zbus::Connection, Seam), Vec<(String, String)>) {
    let (owner, _) = own_backend_name(seam);
    let display = Seam::start();
    display.declare_manager();
    let window = display.window_at(std::process::id(), (LEFT, TOP), 0x00_20_40_60);
    for name in [
        "_NET_CLIENT_LIST",
        "_NET_CLIENT_LIST_STACKING",
        "_NET_ACTIVE_WINDOW",
    ] {
        display
            .connection
            .change_property32(
                PropMode::REPLACE,
                display.root,
                display.atom(name),
                AtomEnum::WINDOW,
                &[window],
            )
            .expect("published");
    }
    display
        .connection
        .set_input_focus(InputFocus::PARENT, window, x11rb::CURRENT_TIME)
        .expect("focused");
    display.connection.flush().expect("flushed");
    let variable = ("DISPLAY".to_owned(), display.server.display.clone());
    ((owner, display), vec![variable])
}

/// A drag from beside the dialog to `to`. Its duration cannot fit the lease, so
/// a point the consent filter accepts still stops in the plan, and the outcome
/// tells the two apart without dispatching anything.
fn drag_to(scene: &Scene, caps: &SessionCapabilities, to: Point) -> Result<(), AdapterError> {
    crate::input::deliver::drag(
        caps,
        &DragParams {
            from: BESIDE,
            to,
            duration_ms: Some(MAX_DRAG_DURATION_MS),
            drop_delay_ms: None,
        },
        &lease(scene),
    )
    .map(|_| ())
}

#[test]
fn a_fractional_point_inside_a_consent_frame_is_refused_at_the_pixel_it_lands_on() {
    drive(
        &format!(
            "{TEST}a_fractional_point_inside_a_consent_frame_is_refused_at_the_pixel_it_lands_on"
        ),
        &[],
        consent_window_at_100,
        |scene: &Scene| {
            let caps = x11(scene);
            for point in [
                Point { x: 99.75, y: 175.0 },
                Point { x: 99.5, y: 175.0 },
                Point { x: 175.0, y: 99.75 },
                Point { x: 175.0, y: 99.5 },
                Point { x: 299.4, y: 175.0 },
                Point { x: 175.0, y: 249.4 },
            ] {
                refused(
                    drag_to(scene, &caps, point)
                        .expect_err("a point that lands on the dialog's frame is refused"),
                );
            }
        },
    );
}

#[test]
fn a_fractional_point_that_lands_outside_a_consent_frame_passes_the_filter() {
    drive(
        &format!("{TEST}a_fractional_point_that_lands_outside_a_consent_frame_passes_the_filter"),
        &[],
        consent_window_at_100,
        |scene: &Scene| {
            let caps = x11(scene);
            for point in [
                Point { x: 99.4, y: 175.0 },
                Point { x: 175.0, y: 99.4 },
                Point { x: 299.5, y: 175.0 },
                Point { x: 299.6, y: 175.0 },
                Point { x: 175.0, y: 249.5 },
                Point { x: 175.0, y: 250.4 },
            ] {
                let error = drag_to(scene, &caps, point.clone())
                    .expect_err("a drag that cannot fit the lease stops in the plan");
                assert_eq!(error.code, ErrorCode::Timeout, "{point:?}");
                assert_eq!(
                    error.details.as_ref().unwrap()["physical_delivery_started"],
                    false,
                    "{point:?}"
                );
            }
        },
    );
}

#[test]
fn a_fractional_click_point_inside_a_consent_frame_is_refused_before_dispatch() {
    drive(
        &format!(
            "{TEST}a_fractional_click_point_inside_a_consent_frame_is_refused_before_dispatch"
        ),
        &[],
        consent_window_at_100,
        |scene: &Scene| {
            let event = MouseEvent {
                kind: MouseEventKind::Click { count: 1 },
                point: Point { x: 99.5, y: 175.0 },
                button: MouseButton::Left,
                modifiers: Vec::new(),
            };
            refused(
                crate::input::deliver::mouse_event(&x11(scene), &event, &lease(scene))
                    .expect_err("the click lands on the dialog's first pixel"),
            );
        },
    );
}

#[test]
fn the_filter_reads_the_pixel_when_a_caller_passes_a_fractional_point() {
    drive(
        &format!("{TEST}the_filter_reads_the_pixel_when_a_caller_passes_a_fractional_point"),
        &[],
        consent_window_at_100,
        |scene: &Scene| {
            let caps = x11(scene);
            refused(
                super::refuse_consent_surface_at(
                    &caps,
                    &[&Point { x: 99.75, y: 175.0 }],
                    scene.deadline(),
                )
                .expect_err("an unquantized point is still read at the pixel it lands on"),
            );
            super::refuse_consent_surface_at(
                &caps,
                &[&Point { x: 99.4, y: 175.0 }],
                scene.deadline(),
            )
            .expect("a point that lands outside the frame stays allowed");
        },
    );
}

#[test]
fn a_frame_holds_exactly_the_pixels_it_covers() {
    let client = X11Client {
        id: 1,
        pid: Some(7),
        title: ClientTitles::from("dialog"),
        extents: None,
        bounds: Some(Extents {
            x: i32::from(LEFT),
            y: i32::from(TOP),
            width: WIDTH,
            height: HEIGHT,
        }),
        hidden: false,
        shadow: (0, 0, 0, 0),
    };
    let list = ClientList {
        active: None,
        clients: vec![client],
    };
    let stack = [1];
    for (point, inside) in [
        (Point { x: 100.0, y: 100.0 }, true),
        (Point { x: 99.75, y: 175.0 }, true),
        (Point { x: 99.4, y: 175.0 }, false),
        (Point { x: 299.4, y: 175.0 }, true),
        (Point { x: 299.5, y: 175.0 }, false),
        (Point { x: 175.0, y: 249.4 }, true),
        (Point { x: 175.0, y: 249.5 }, false),
    ] {
        let landed = point.clone().pixel();
        assert_eq!(
            topmost_at(&list, &stack, &landed).is_some(),
            inside,
            "{point:?}"
        );
    }
}
