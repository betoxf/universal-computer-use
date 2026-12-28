use super::*;
use crate::system::window::native_correlation::fixture::{Shape, client, frame, list};
use crate::system::x11::protocol::DesktopPlacement;
use crate::tree::Field;
use crate::tree::test_support::helpers::words;

fn ready(active: Option<u32>, hidden: &[u32]) -> X11Read<ClientList> {
    let clients = [7, 8]
        .into_iter()
        .map(|id| {
            let mut client = client(id, 1, "A");
            client.hidden = hidden.contains(&id);
            client
        })
        .collect();
    X11Read::Ready(list(active, clients))
}

fn on_desktops(current: u32, placements: &[(u32, u32)]) -> Desktops {
    Desktops {
        current: Some(current),
        placements: placements
            .iter()
            .map(|(id, on)| (*id, DesktopPlacement::On(*on)))
            .collect(),
    }
}

const ONE: NativeCorrelation = NativeCorrelation::UniqueBijection(7);

#[test]
fn a_gtk3_window_reports_minimized_through_iconified_with_no_display_evidence() {
    let window = frame(1, "A", Shape::Iconified, false);
    assert_eq!(
        mapping_of(
            &window,
            &NativeCorrelation::Incomplete,
            &X11Read::Unavailable,
            None
        ),
        Mapping::Minimized
    );
}

#[test]
fn a_gtk4_or_qt_window_that_shows_while_its_client_is_hidden_is_minimized() {
    let window = frame(1, "A", Shape::Shown, false);
    assert_eq!(
        mapping_of(&window, &ONE, &ready(None, &[7]), None),
        Mapping::Minimized
    );
}

#[test]
fn a_showing_window_with_no_display_evidence_is_unknown_never_shown() {
    let window = frame(1, "A", Shape::Shown, false);
    for state in [X11Read::Unavailable, X11Read::NoManager, X11Read::NotX11] {
        assert_eq!(
            mapping_of(&window, &NativeCorrelation::Incomplete, &state, None),
            Mapping::Unknown
        );
    }
    assert_eq!(
        mapping_of(&window, &ONE, &ready(None, &[]), None),
        Mapping::Unknown
    );
}

#[test]
fn a_window_in_neither_state_is_unshown() {
    let window = frame(1, "A", Shape::Unshown, false);
    assert_eq!(
        mapping_of(
            &window,
            &NativeCorrelation::Incomplete,
            &ready(None, &[]),
            None
        ),
        Mapping::Unshown
    );
}

#[test]
fn a_showing_window_is_shown_only_when_its_client_is_visible_on_the_current_desktop() {
    let window = frame(1, "A", Shape::Shown, false);
    let desktops = on_desktops(0, &[(7, 0), (8, 1)]);
    assert_eq!(
        mapping_of(&window, &ONE, &ready(None, &[]), Some(&desktops)),
        Mapping::Shown
    );
    let elsewhere = NativeCorrelation::UniqueBijection(8);
    assert_eq!(
        mapping_of(&window, &elsewhere, &ready(None, &[]), Some(&desktops)),
        Mapping::OtherDesktop
    );
}

#[test]
fn tied_clients_decide_only_when_they_agree() {
    let window = frame(1, "A", Shape::Shown, false);
    let tied = NativeCorrelation::Ambiguous(vec![7, 8]);
    assert_eq!(
        mapping_of(&window, &tied, &ready(None, &[7, 8]), None),
        Mapping::Minimized
    );
    assert_eq!(
        mapping_of(&window, &tied, &ready(None, &[7]), None),
        Mapping::Unknown
    );
}

#[test]
fn a_frame_whose_state_set_was_unread_is_never_shown() {
    let window = frame(1, "A", Shape::Unread, false);
    let desktops = on_desktops(0, &[(7, 0)]);
    assert_eq!(
        mapping_of(&window, &ONE, &ready(None, &[]), Some(&desktops)),
        Mapping::Unknown
    );
}

#[test]
fn active_needs_the_frame_and_the_manager_to_name_the_same_client() {
    let active = frame(1, "A", Shape::Shown, true);
    let idle = frame(1, "A", Shape::Shown, false);
    assert_eq!(active_of(&active, &ONE, &ready(Some(7), &[])), Active::Yes);
    assert_eq!(active_of(&active, &ONE, &ready(Some(8), &[])), Active::No);
    assert_eq!(active_of(&idle, &ONE, &ready(None, &[])), Active::No);
    assert_eq!(
        active_of(&idle, &ONE, &ready(Some(7), &[])),
        Active::Unknown
    );
    assert_eq!(
        active_of(
            &active,
            &NativeCorrelation::Ambiguous(vec![7, 8]),
            &ready(Some(7), &[])
        ),
        Active::Unknown
    );
    assert_eq!(
        active_of(&active, &ONE, &X11Read::NoManager),
        Active::Unknown
    );
}

#[test]
fn stacking_is_the_position_of_the_unique_client_in_the_stack() {
    assert_eq!(stacking_of(&ONE, &[3, 7, 9]), Stacking::Height(1));
    assert_eq!(stacking_of(&ONE, &[3, 9]), Stacking::Unknown);
    assert_eq!(
        stacking_of(&NativeCorrelation::Ambiguous(vec![7]), &[7]),
        Stacking::Unknown
    );
}

#[test]
fn a_test_record_keeps_the_correlation_and_knows_nothing_else() {
    let state = SurfaceState::for_test(ONE);
    assert_eq!(state.correlation, X11Read::Ready(ONE));
    assert_eq!(state.mapping, Mapping::Unknown);
}

#[test]
fn state_bits_become_visible_minimized_and_active() {
    let shown = frame_state(&Field::Present(words(&[25, 1])));
    assert_eq!(
        shown,
        FrameState {
            visible: Some(true),
            minimized: Some(false),
            active: Some(true),
            modal: Some(false)
        }
    );
    let hidden = frame_state(&Field::Present(words(&[15])));
    assert_eq!(hidden.visible, Some(false));
    assert_eq!(hidden.minimized, Some(true));
}

pub(super) fn place_windows(
    listed: &mut [ListedWindow],
    state: &X11Read<ClientList>,
    desktops: Option<&Desktops>,
) {
    let evidence = SurfaceEvidence {
        native: state,
        desktops,
        stack: None,
        endpoint: Endpoint::Unknown,
        generation: 0,
    };
    let states = surface_states(listed, &evidence);
    crate::system::window::window_listing::project(listed, &states, state);
}

#[test]
fn only_a_unique_bijection_names_a_client() {
    assert_eq!(
        SurfaceState::for_test(NativeCorrelation::UniqueBijection(7)).unique_client(),
        Some(7)
    );
    for correlation in [
        X11Read::Ready(NativeCorrelation::Ambiguous(vec![7, 8])),
        X11Read::Ready(NativeCorrelation::Incomplete),
        X11Read::NoManager,
        X11Read::Unavailable,
        X11Read::NotX11,
    ] {
        assert_eq!(SurfaceState::unread(correlation).unique_client(), None);
    }
}
