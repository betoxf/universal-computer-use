use super::*;
use crate::tree::test_support::helpers::rect;

const SCREEN: Extents = Extents {
    x: 0,
    y: 0,
    width: 1280,
    height: 800,
};

#[test]
fn only_positive_area_overlap_with_any_known_display_counts_as_on_screen() {
    let right = rect(1280, 0, 800, 600);
    let displays = [SCREEN, right];
    let cases = [
        (Some(rect(-308, -156, 100, 40)), Some(&[SCREEN][..]), true),
        (Some(rect(-100, 10, 100, 40)), Some(&[SCREEN][..]), true),
        (Some(rect(1280, 10, 100, 40)), Some(&[SCREEN][..]), true),
        (Some(rect(10, 800, 100, 40)), Some(&[SCREEN][..]), true),
        (Some(rect(1260, 10, 100, 40)), Some(&[SCREEN][..]), false),
        (Some(rect(-50, -20, 100, 40)), Some(&[SCREEN][..]), false),
        (Some(rect(10, 10, 100, 40)), Some(&[SCREEN][..]), false),
        (Some(rect(1500, 10, 50, 20)), Some(&displays[..]), false),
        (Some(rect(2200, 10, 50, 20)), Some(&displays[..]), true),
        (None, Some(&[SCREEN][..]), false),
        (Some(rect(-500, 0, 10, 10)), None, false),
        (Some(rect(-500, 0, 10, 10)), Some(&[][..]), false),
        (Some(rect(-500, 0, 0, 10)), Some(&[SCREEN][..]), false),
        (Some(rect(-500, 0, -10, 10)), Some(&[SCREEN][..]), false),
        (Some(rect(0, 0, 10, 0)), Some(&[SCREEN][..]), false),
        (
            Some(rect(i32::MIN, i32::MIN, 10, 10)),
            Some(&[SCREEN][..]),
            false,
        ),
    ];
    for (node, displays, expected_off) in cases {
        assert_eq!(off_every_display(node, displays), expected_off, "{node:?}");
    }
}

#[test]
fn rectangle_boundaries_use_widened_half_open_coordinates() {
    let button = rect(100, 100, 80, 24);
    for point in [(100, 100), (140, 112), (179, 123)] {
        assert!(admits(button, point), "{point:?} lies inside");
    }
    for point in [(220, 110), (180, 110), (99, 110), (110, 124)] {
        assert!(!admits(button, point), "{point:?} lies outside");
    }

    assert!(admits(rect(i32::MAX - 3, 0, 10, 1), (i32::MAX, 0)));
    assert!(!admits(rect(i32::MAX - 3, 0, 10, 1), (i32::MIN, 0)));
}

#[test]
fn pixels_floor_and_reject_non_finite_values() {
    assert_eq!(pixel(310.9, 154.0), Some((310, 154)));
    assert_eq!(pixel(-0.5, 2.0), Some((-1, 2)));
    assert_eq!(pixel(f64::NAN, 1.0), None);
    assert_eq!(pixel(1.0, f64::INFINITY), None);
    assert_eq!(pixel(1e12, 1.0), None);
}
