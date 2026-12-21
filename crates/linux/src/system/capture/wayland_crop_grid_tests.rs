use agent_desktop_core::Rect;

use super::*;

const SCALES: [f64; 8] = [1.0, 1.25, 1.5, 1.6666666269302368, 1.75, 2.0, 2.5, 3.0];
const WIDTHS: [f64; 5] = [1280.0, 1371.0, 1920.0, 2304.0, 2560.0];
const HEIGHTS: [f64; 4] = [800.0, 1080.0, 1296.0, 1440.0];

#[derive(Clone, Copy)]
enum Placement {
    Beside,
    Below,
    BesideLowered,
}

fn display(id: &str, x: f64, y: f64, size: (f64, f64), scale: f64) -> DisplayInfo {
    DisplayInfo {
        id: id.into(),
        bounds: Rect {
            x,
            y,
            width: size.0,
            height: size.1,
        },
        is_primary: x == 0.0 && y == 0.0,
        scale,
    }
}

fn layout(
    placement: Placement,
    first: (f64, f64, f64),
    second: (f64, f64, f64),
) -> [DisplayInfo; 2] {
    let one = display("one", 0.0, 0.0, (first.0, first.1), first.2);
    let (x, y) = match placement {
        Placement::Beside => (first.0, 0.0),
        Placement::Below => (0.0, first.1),
        Placement::BesideLowered => (first.0, 144.0),
    };
    [one, display("two", x, y, (second.0, second.1), second.2)]
}

fn nearest_pixel(value: f64) -> u32 {
    value.round() as u32
}

fn image_of(all: &[DisplayInfo]) -> (u32, u32, f64) {
    let largest = all.iter().map(|display| display.scale).fold(0.0, f64::max);
    let left = all
        .iter()
        .map(|display| display.bounds.x)
        .fold(f64::MAX, f64::min);
    let top = all
        .iter()
        .map(|display| display.bounds.y)
        .fold(f64::MAX, f64::min);
    let right = all
        .iter()
        .map(|display| display.bounds.x + display.bounds.width)
        .fold(0.0, f64::max);
    let bottom = all
        .iter()
        .map(|display| display.bounds.y + display.bounds.height)
        .fold(0.0, f64::max);
    (
        nearest_pixel((right - left) * largest),
        nearest_pixel((bottom - top) * largest),
        largest,
    )
}

fn every_layout() -> Vec<[DisplayInfo; 2]> {
    let mut layouts = Vec::new();
    for placement in [
        Placement::Beside,
        Placement::Below,
        Placement::BesideLowered,
    ] {
        for first_scale in SCALES {
            for second_scale in SCALES {
                for width in WIDTHS {
                    for height in HEIGHTS {
                        layouts.push(layout(
                            placement,
                            (width, height, first_scale),
                            (WIDTHS[0], HEIGHTS[0], second_scale),
                        ));
                        layouts.push(layout(
                            placement,
                            (WIDTHS[3], HEIGHTS[3], first_scale),
                            (width, height, second_scale),
                        ));
                    }
                }
            }
        }
    }
    layouts
}

#[test]
fn every_layout_of_two_scales_crops_inside_the_image_at_nearest_edges() {
    let layouts = every_layout();
    let mut checked = 0_usize;
    for all in &layouts {
        let (width, height, largest) = image_of(all);
        let left = all.iter().map(|d| d.bounds.x).fold(f64::MAX, f64::min);
        let top = all.iter().map(|d| d.bounds.y).fold(f64::MAX, f64::min);
        for display in all {
            let found = pixel_rect(display, all, (width, height));
            let (rect, scale) = found.unwrap_or_else(|_| {
                panic!(
                    "refused {:?} scale {} in {width}x{height}",
                    display.bounds, display.scale
                )
            });
            let x = nearest_pixel((display.bounds.x - left) * largest);
            let y = nearest_pixel((display.bounds.y - top) * largest);
            let right = nearest_pixel((display.bounds.x + display.bounds.width - left) * largest);
            let bottom = nearest_pixel((display.bounds.y + display.bounds.height - top) * largest);
            assert_eq!((rect.x, rect.y), (x, y));
            assert_eq!((rect.x + rect.width, rect.y + rect.height), (right, bottom));
            assert!(rect.width > 0 && rect.height > 0);
            assert!(rect.x + rect.width <= width && rect.y + rect.height <= height);
            assert_eq!(scale, largest);
            checked += 1;
        }
    }
    assert_eq!(checked, layouts.len() * 2);
}

#[test]
fn every_layout_refuses_an_image_one_pixel_off_in_either_direction() {
    for all in every_layout() {
        let (width, height, _) = image_of(&all);
        for image in [
            (width + 1, height),
            (width - 1, height),
            (width, height + 1),
            (width, height - 1),
        ] {
            for display in &all {
                assert!(
                    pixel_rect(display, &all, image).is_err(),
                    "{:?} {image:?}",
                    display.bounds
                );
            }
        }
    }
}
