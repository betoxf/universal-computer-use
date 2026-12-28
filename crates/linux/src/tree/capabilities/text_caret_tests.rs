use super::*;
use crate::tree::test_support::helpers::rect;

fn caret(x: i32, y: i32, height: i32) -> Extents {
    rect(x, y, CARET_WIDTH, height)
}

#[test]
fn the_character_at_the_offset_marks_the_caret() {
    let at = Some(rect(40, 12, 9, 18));
    assert_eq!(
        caret_from(at, Some(rect(0, 0, 5, 5))),
        Some(caret(40, 12, 18))
    );
}

#[test]
fn at_the_end_of_the_text_the_edge_of_the_previous_character_marks_it() {
    let before = Some(rect(31, 12, 9, 18));
    assert_eq!(
        caret_from(Some(rect(0, 0, 0, 0)), before),
        Some(caret(40, 12, 18))
    );
    assert_eq!(caret_from(None, before), Some(caret(40, 12, 18)));
}

#[test]
fn a_short_line_still_draws_the_shortest_caret() {
    assert_eq!(
        caret_from(Some(rect(5, 5, 4, 3)), None),
        Some(caret(5, 5, MIN_CARET_HEIGHT))
    );
}

#[test]
fn unplaced_characters_place_no_caret() {
    let sentinel = Some(rect(i32::MIN, i32::MIN, 0, 0));
    assert_eq!(caret_from(sentinel, sentinel), None);
    assert_eq!(caret_from(None, None), None);
}
