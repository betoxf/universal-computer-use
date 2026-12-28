use super::*;

fn size(width: i32, height: i32) -> Extents {
    Extents {
        x: 0,
        y: 0,
        width,
        height,
    }
}

fn bounds(width: f64, height: f64) -> Option<Rect> {
    Some(Rect {
        x: 0.0,
        y: 0.0,
        width,
        height,
    })
}

#[test]
fn a_frame_two_percent_off_fails_the_strict_check_but_the_client_check_is_looser() {
    let frame = size(1019, 737);
    assert_eq!(
        choose(size(500, 500), Some(frame), bounds(1000.0, 737.0)),
        Unit::Unproven
    );
    assert_eq!(choose(frame, None, bounds(1000.0, 737.0)), Unit::Client);
}

#[test]
fn a_thin_frame_within_its_tolerance_loses_to_the_client_that_is_the_bounds() {
    assert_eq!(
        choose(size(600, 900), Some(size(602, 902)), bounds(600.0, 900.0)),
        Unit::Client
    );
}

#[test]
fn a_frame_nearer_the_bounds_than_the_client_is_the_unit() {
    assert_eq!(
        choose(
            size(1000, 728),
            Some(size(1002, 739)),
            bounds(1000.0, 737.0)
        ),
        Unit::Frame
    );
}
