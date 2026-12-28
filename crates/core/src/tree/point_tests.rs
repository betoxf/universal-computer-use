use super::Point;

#[test]
fn a_pixel_is_the_whole_coordinate_pointer_delivery_lands_on() {
    for (given, pixel) in [
        ((99.4, 175.4), (99.0, 175.0)),
        ((99.5, 175.5), (100.0, 176.0)),
        ((99.75, 249.5), (100.0, 250.0)),
        ((-0.5, -99.5), (-1.0, -100.0)),
        ((100.0, 251.0), (100.0, 251.0)),
    ] {
        assert_eq!(
            Point {
                x: given.0,
                y: given.1
            }
            .pixel(),
            Point {
                x: pixel.0,
                y: pixel.1
            }
        );
    }
}
