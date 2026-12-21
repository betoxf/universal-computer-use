use super::*;

fn frame() -> Rect {
    Rect {
        x: 100.0,
        y: 100.0,
        width: 50.0,
        height: 50.0,
    }
}

#[test]
fn only_a_scroll_area_axis_with_no_bar_stops_clipping() {
    let states = [None, Some(false), Some(true)];
    for role in ["AXScrollArea", "AXGroup"] {
        for horizontal in states {
            for vertical in states {
                let clip = clip_bounds(role, Some(frame()), horizontal, vertical).unwrap();
                let open = role == "AXScrollArea";
                let x_free = open && horizontal == Some(false);
                let y_free = open && vertical == Some(false);
                assert_eq!(clip.x == frame().x, !x_free, "{role} {horizontal:?}");
                assert_eq!(
                    clip.width == frame().width,
                    !x_free,
                    "{role} {horizontal:?}"
                );
                assert_eq!(clip.y == frame().y, !y_free, "{role} {vertical:?}");
                assert_eq!(
                    clip.height == frame().height,
                    !y_free,
                    "{role} {vertical:?}"
                );
            }
        }
    }
    assert_eq!(
        clip_bounds("AXScrollArea", None, Some(false), Some(false)),
        None
    );
}
