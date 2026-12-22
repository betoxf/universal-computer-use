use super::*;
use crate::system::window::stack_window::StackWindow;

fn record(number: i64, pid: i32, bounds: Rect, visible: bool) -> StackWindow {
    StackWindow {
        pid,
        window_number: number,
        bounds,
        visible,
        alpha: 1.0,
    }
}

fn rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn point(x: f64, y: f64) -> Point {
    Point { x, y }
}

const FRAME: fn() -> Rect = || rect(100.0, 100.0, 200.0, 100.0);

#[test]
fn a_window_missing_from_the_on_screen_stack_is_not_on_screen() {
    let stack = [record(2, 20, FRAME(), true)];
    assert_eq!(
        admit(&stack, 1, &FRAME(), &point(150.0, 150.0)),
        Err(Refusal::NotOnScreen)
    );
}

#[test]
fn a_window_off_screen_is_refused() {
    let stack = [record(1, 10, FRAME(), false)];
    assert_eq!(
        admit(&stack, 1, &FRAME(), &point(150.0, 150.0)),
        Err(Refusal::NotOnScreen)
    );
}

#[test]
fn a_frame_that_moved_since_the_read_is_refused() {
    let stack = [record(1, 10, rect(110.0, 100.0, 200.0, 100.0), true)];
    assert_eq!(
        admit(&stack, 1, &FRAME(), &point(150.0, 150.0)),
        Err(Refusal::FrameChanged)
    );
}

#[test]
fn another_process_above_the_point_covers_the_target() {
    let stack = [
        record(2, 20, rect(140.0, 140.0, 50.0, 50.0), true),
        record(1, 10, FRAME(), true),
    ];
    assert_eq!(
        admit(&stack, 1, &FRAME(), &point(150.0, 150.0)),
        Err(Refusal::CoveredByOtherProcess {
            pid: 20,
            window_number: 2
        })
    );
}

#[test]
fn a_higher_sibling_of_the_same_app_refuses_the_click() {
    let stack = [
        record(2, 10, rect(140.0, 140.0, 50.0, 50.0), true),
        record(1, 10, FRAME(), true),
    ];
    assert_eq!(
        admit(&stack, 1, &FRAME(), &point(150.0, 150.0)),
        Err(Refusal::LowerSibling { window_number: 2 })
    );
}

#[test]
fn windows_above_that_miss_the_point_or_are_hidden_do_not_block() {
    let stack = [
        record(2, 20, rect(0.0, 0.0, 50.0, 50.0), true),
        record(3, 30, rect(140.0, 140.0, 50.0, 50.0), false),
        record(1, 10, FRAME(), true),
        record(4, 40, rect(140.0, 140.0, 50.0, 50.0), true),
    ];
    assert_eq!(admit(&stack, 1, &FRAME(), &point(150.0, 150.0)), Ok(()));
}

#[test]
fn a_transparent_window_above_the_point_does_not_cover_the_target() {
    let mut clear = record(2, 20, rect(140.0, 140.0, 50.0, 50.0), true);
    clear.alpha = 0.0;
    let stack = [clear, record(1, 10, FRAME(), true)];
    assert_eq!(admit(&stack, 1, &FRAME(), &point(150.0, 150.0)), Ok(()));
}

#[test]
fn every_refusal_is_not_delivered() {
    for refusal in [
        Refusal::UnknownWindow,
        Refusal::NotOnScreen,
        Refusal::FrameChanged,
        Refusal::CoveredByOtherProcess {
            pid: 1,
            window_number: 2,
        },
        Refusal::LowerSibling { window_number: 2 },
    ] {
        let error = refusal.clone().into_error("w-1");
        assert_eq!(
            error.disposition,
            DeliverySemantics::not_delivered(),
            "{refusal:?}"
        );
    }
    assert_eq!(
        Refusal::UnknownWindow.into_error("w-1").code,
        ErrorCode::WindowNotFound
    );
}

use std::cell::Cell;

#[test]
fn a_press_never_reaches_the_pid_event() {
    let events = Cell::new(0);
    let landed = run(
        true,
        || Ok(Some(DeliveryObservation::Verified)),
        || {
            events.set(events.get() + 1);
            Ok(())
        },
    );
    assert_eq!(
        landed.unwrap(),
        Landed::Pressed(DeliveryObservation::Verified)
    );
    assert_eq!(events.get(), 0);
}

#[test]
fn nothing_pressable_falls_to_the_pid_event_once() {
    let events = Cell::new(0);
    let landed = run(
        true,
        || Ok(None),
        || {
            events.set(events.get() + 1);
            Ok(())
        },
    );
    assert_eq!(landed.unwrap(), Landed::PidEvent);
    assert_eq!(events.get(), 1);
}

#[test]
fn a_press_failure_stops_the_ladder_without_a_second_send() {
    let events = Cell::new(0);
    let landed = run(
        true,
        || Err(AdapterError::new(ErrorCode::ActionFailed, "press")),
        || {
            events.set(events.get() + 1);
            Ok(())
        },
    );
    assert!(landed.is_err());
    assert_eq!(events.get(), 0);
}

#[test]
fn a_richer_click_skips_the_press_rung() {
    let presses = Cell::new(0);
    let landed = run(
        false,
        || {
            presses.set(presses.get() + 1);
            Ok(Some(DeliveryObservation::Unverified))
        },
        || Ok(()),
    );
    assert_eq!(landed.unwrap(), Landed::PidEvent);
    assert_eq!(presses.get(), 0);
}

#[test]
fn an_unavailable_pid_event_ends_the_ladder_with_its_error() {
    let landed = run(
        true,
        || Ok(None),
        || Err(AdapterError::new(ErrorCode::ActionNotSupported, "x").unsent()),
    );
    assert_eq!(landed.unwrap_err().code, ErrorCode::ActionNotSupported);
}
