use super::*;
use std::convert::Infallible;

fn frame() -> Rect {
    Rect {
        x: 100.0,
        y: 50.0,
        width: 200.0,
        height: 100.0,
    }
}

fn click(button: MouseButton, count: u32, modifiers: Vec<crate::Modifier>) -> MouseEvent {
    MouseEvent {
        kind: MouseEventKind::Click { count },
        point: Point { x: 0.0, y: 0.0 },
        button,
        modifiers,
    }
}

#[test]
fn only_a_single_unmodified_left_click_is_plain() {
    assert!(is_plain_click(&click(MouseButton::Left, 1, vec![])));
    assert!(!is_plain_click(&click(MouseButton::Right, 1, vec![])));
    assert!(!is_plain_click(&click(MouseButton::Left, 2, vec![])));
    assert!(!is_plain_click(&click(
        MouseButton::Left,
        1,
        vec![crate::Modifier::Ctrl]
    )));
}

#[test]
fn a_point_is_inside_only_within_the_half_open_frame() {
    let at = |x, y| to_screen(&frame(), &Point { x, y });
    assert_eq!(at(0.0, 0.0).unwrap(), Point { x: 100.0, y: 50.0 });
    assert_eq!(at(199.5, 99.5).unwrap(), Point { x: 299.5, y: 149.5 });
    for (x, y) in [
        (200.0, 0.0),
        (0.0, 100.0),
        (-1.0, 5.0),
        (5.0, -0.5),
        (f64::NAN, 1.0),
    ] {
        let error = at(x, y).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidArgs);
        assert_eq!(error.disposition, crate::DeliverySemantics::not_delivered());
    }
}

fn climb(start: u32, target: u32) -> Option<u32> {
    find_actionable::<_, Infallible>(start, |n| Ok(*n == target), |n| Ok(n.checked_sub(1))).unwrap()
}

#[test]
fn the_search_takes_the_hit_first_and_climbs_at_most_the_ancestor_depth() {
    let top = 10;
    assert_eq!(climb(top, top), Some(top));
    assert_eq!(climb(top, top - ANCESTOR_DEPTH as u32), Some(top - 4));
    assert_eq!(climb(top, top - ANCESTOR_DEPTH as u32 - 1), None);
    assert_eq!(climb(0, 7), None);
}

#[test]
fn a_read_error_ends_the_search_with_that_error() {
    let result = find_actionable(1_u8, |_| Err("read failed"), |_| Ok(None));
    assert_eq!(result, Err("read failed"));
}

#[test]
fn every_refusal_is_unsent() {
    for error in [nothing_actionable(), covered("covered")] {
        assert_eq!(error.disposition, crate::DeliverySemantics::not_delivered());
    }
}
