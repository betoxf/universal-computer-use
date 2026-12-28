use super::*;
use agent_desktop_core::Rect;

const POINT: Point = Point { x: 5.0, y: 5.0 };

fn bounds(x: f64, width: f64) -> Rect {
    Rect {
        x,
        y: 0.0,
        width,
        height: 10.0,
    }
}

fn record(window_number: i64, x: f64, width: f64) -> WindowRecord {
    WindowRecord {
        app_name: "Notes".into(),
        pid: 7,
        title: None,
        window_number,
        bounds: bounds(x, width),
        visible: true,
        process_instance: None,
    }
}

fn shown(window_number: i64) -> StackWindow {
    StackWindow {
        pid: 7,
        window_number,
        bounds: bounds(0.0, 20.0),
        visible: true,
        alpha: 1.0,
    }
}

fn target(records: &[WindowRecord], front_to_back: &[i64], wanted: Option<i64>) -> Option<i64> {
    let stack: Vec<_> = front_to_back.iter().map(|number| shown(*number)).collect();
    let showing: Vec<_> = stack.iter().collect();
    target_window(records, &showing, &POINT, wanted).map(|window| window.window_number)
}

#[test]
fn the_frontmost_window_at_the_point_wins_whatever_the_inventory_order() {
    let records = [
        record(1, 100.0, 10.0),
        record(2, 0.0, 10.0),
        record(3, 0.0, 20.0),
    ];
    assert_eq!(target(&records, &[9, 3, 2, 1], None), Some(3));
    assert_eq!(target(&records, &[2, 3], None), Some(2));
    assert_eq!(target(&records[..1], &[1], None), None);
}

#[test]
fn a_named_window_gets_the_click_under_another_of_the_app() {
    let records = [record(2, 0.0, 10.0), record(3, 0.0, 20.0)];
    assert_eq!(target(&records, &[3, 2], Some(2)), Some(2));
    assert_eq!(target(&records, &[3, 2], Some(3)), Some(3));
}

#[test]
fn a_named_window_that_is_not_at_the_point_gets_no_click() {
    let records = [record(2, 0.0, 10.0), record(3, 100.0, 10.0)];
    assert_eq!(target(&records, &[3, 2], Some(3)), None);
    assert_eq!(target(&records, &[3, 2], Some(7)), None);
}

#[test]
fn a_window_that_does_not_show_lies_behind_those_that_do() {
    let records = [record(2, 0.0, 10.0), record(3, 0.0, 20.0)];
    assert_eq!(target(&records, &[3], None), Some(3));
    assert_eq!(target(&records, &[], None), Some(2));
}

#[test]
fn only_the_topmost_window_owns_the_element_under_the_point() {
    let (front, back) = (shown(3), shown(2));
    let mut clear = shown(9);
    clear.alpha = 0.0;
    let showing = [&clear, &front, &back];

    assert!(is_topmost(&showing, &POINT, None));
    assert!(is_topmost(&showing, &POINT, Some(3)));
    assert!(!is_topmost(&showing, &POINT, Some(2)));
    assert!(!is_topmost(&[], &POINT, Some(2)));
}

#[test]
fn a_window_id_is_w_and_a_number() {
    assert_eq!(window_number("w-42").ok(), Some(42));
    for bad in ["42", "w-", "w-0", "w--3", "w-x"] {
        assert_eq!(
            window_number(bad).map_err(|error| error.code),
            Err(ErrorCode::InvalidArgs)
        );
    }
}
