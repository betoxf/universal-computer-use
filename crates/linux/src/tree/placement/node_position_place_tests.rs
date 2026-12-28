use super::*;
use crate::system::window::native_correlation::NativeCorrelation;
use crate::tree::placement::transform::{Space, Transform};
use crate::tree::test_support::helpers::read_of;

fn state_with(correlation: NativeCorrelation, visible: Extents) -> SurfaceState {
    let mut state = SurfaceState::for_test(correlation);
    state.placement = Placement::Known {
        visible,
        shadow: (0, 0, 0, 0),
        transform: Transform::at_for_test(4, (visible.x, visible.y), Space::Window),
    };
    state
}

#[test]
fn a_frame_with_one_client_is_placed_at_the_client_it_draws() {
    let drawn = Extents {
        x: 120,
        y: 80,
        width: 400,
        height: 300,
    };
    let state = state_with(NativeCorrelation::UniqueBijection(7), drawn);
    let place = place_from(&state).expect("a unique client places the frame");
    assert_eq!(place.origin, (120, 80));
    assert_eq!(place.drawn, Some(drawn));
    assert_eq!(place.scale, Quarter::UNIT);
}

#[test]
fn a_frame_two_clients_or_none_could_be_has_no_place_even_with_a_rectangle() {
    let drawn = Extents {
        x: 120,
        y: 80,
        width: 400,
        height: 300,
    };
    for correlation in [
        NativeCorrelation::Ambiguous(vec![7, 8]),
        NativeCorrelation::Incomplete,
    ] {
        assert_eq!(place_from(&state_with(correlation, drawn)), None);
    }
}

#[test]
fn a_unique_client_without_a_known_placement_has_no_place() {
    let state = SurfaceState::for_test(NativeCorrelation::UniqueBijection(7));
    assert_eq!(place_from(&state), None);
}

fn read_at(
    rect: (i32, i32, i32, i32),
    children: Vec<WalkedNode<ObservedRead>>,
) -> WalkedNode<ObservedRead> {
    let mut payload = read_of(1, "n", &[]);
    payload.node.extents = Field::Present(Extents {
        x: rect.0,
        y: rect.1,
        width: rect.2,
        height: rect.3,
    });
    WalkedNode {
        payload,
        children,
        truncated: false,
        child_count: None,
        source_index: 0,
        in_web_document: false,
    }
}

fn rect(node: &WalkedNode<ObservedRead>) -> Option<(i32, i32, i32, i32)> {
    let extents = node.payload.node.extents.present()?;
    Some((extents.x, extents.y, extents.width, extents.height))
}

#[test]
fn a_global_toolkit_at_one_and_a_half_is_placed_in_device_pixels_by_its_frame_transform() {
    let button = read_at((36, 55, 382, 22), Vec::new());
    let mut frame = read_at((27, 46, 400, 748), vec![button]);
    place_global(
        &mut frame,
        Some(Calibration::for_test(6, (0, 0), Space::Screen)),
    );
    assert_eq!(rect(&frame), Some((41, 69, 600, 1122)));
    assert_eq!(rect(&frame.children[0]), Some((54, 83, 573, 33)));
}

#[test]
fn a_global_toolkit_without_a_measured_frame_keeps_its_own_rectangles() {
    let mut frame = read_at((27, 46, 400, 748), Vec::new());
    place_global(&mut frame, None);
    assert_eq!(rect(&frame), Some((27, 46, 400, 748)));
}
