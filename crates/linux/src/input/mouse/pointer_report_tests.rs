use super::*;
use agent_desktop_core::{MouseButton, MouseEvent, MouseEventKind, Point};

#[test]
fn the_event_count_keeps_the_verification_scope_the_report_carried() {
    let event = MouseEvent {
        kind: MouseEventKind::Move,
        point: Point { x: 10.0, y: 20.0 },
        button: MouseButton::Left,
        modifiers: Vec::new(),
    };
    let report = with_event_count(
        OperationReport::pointer_dispatched(&event, true),
        &Delivery {
            delivered_events: 2,
            emergency_release_posted: false,
        },
    );
    let details = report.result.details.expect("details");
    assert_eq!(details["verification_scope"], "pointer_position");
    assert_eq!(details["delivered_events"], 2);
}

#[test]
fn a_call_that_swept_a_dead_holders_input_says_so_and_one_that_did_not_is_silent() {
    let event = MouseEvent {
        kind: MouseEventKind::Move,
        point: Point { x: 1.0, y: 2.0 },
        button: MouseButton::Left,
        modifiers: Vec::new(),
    };
    for swept in [false, true] {
        let report = with_event_count(
            OperationReport::pointer_dispatched(&event, true),
            &Delivery {
                delivered_events: 1,
                emergency_release_posted: swept,
            },
        );
        let details = report.result.details.expect("details");
        assert_eq!(details.get("emergency_release_posted").is_some(), swept);
        if swept {
            assert_eq!(details["emergency_release_posted"], true);
            assert_eq!(details["emergency_release_acknowledged"], true);
        }
    }
}
