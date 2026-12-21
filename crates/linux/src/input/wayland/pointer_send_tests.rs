use agent_desktop_core::{DisplayInfo, MouseButton, Point, Rect};

use super::{click_edges, monitor_under};
use crate::input::wayland::sink::Edge;

fn display(id: &str, x: f64, y: f64) -> DisplayInfo {
    DisplayInfo {
        id: id.into(),
        bounds: Rect {
            x,
            y,
            width: 1280.,
            height: 800.,
        },
        is_primary: true,
        scale: 1.,
    }
}

#[test]
fn a_point_routes_to_the_monitor_under_it_in_that_monitors_coordinates() {
    let ds = [
        display("DP-1", 100., 50.),
        display("HDMI-1+DP-2", 1380., 50.),
    ];
    for (p, expected) in [
        (Point { x: 140., y: 70. }, ("DP-1", 40., 20.)),
        (Point { x: 1500., y: 70. }, ("HDMI-1", 120., 20.)),
    ] {
        let (c, q) = monitor_under(&p, &ds).unwrap();
        assert_eq!((c.as_str(), q.x, q.y), expected);
    }
    assert!(monitor_under(&Point { x: 1., y: 1. }, &ds).is_none());
}

#[test]
fn a_click_is_a_motion_and_sync_then_a_press_then_a_release() {
    let batches = click_edges("DP-1", &Point { x: 77., y: 21. }, &MouseButton::Right);
    let edges: Vec<&[Edge]> = batches.iter().map(|batch| batch.edges.as_slice()).collect();
    assert_eq!(
        edges,
        [
            &[
                Edge::MotionAbsolute {
                    output: "DP-1".into(),
                    x: 77.,
                    y: 21.
                },
                Edge::Sync
            ][..],
            &[Edge::Button {
                code: 273,
                down: true
            }][..],
            &[Edge::Button {
                code: 273,
                down: false
            }][..],
        ]
    );
}
