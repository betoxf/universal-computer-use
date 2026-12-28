use agent_desktop_core::{ProcessId, ProcessIdentity};

use super::*;
use crate::system::window::native_correlation::fixture::{Shape, frame};

fn listed() -> ListedWindow {
    frame(4, "Editor", Shape::Shown, false)
}

fn state_of(owner: Owner) -> SurfaceState {
    let mut state = SurfaceState::for_test(NativeCorrelation::UniqueBijection(7));
    state.owner = owner;
    state
}

#[test]
fn a_frame_that_is_no_longer_listed_is_a_window_that_is_not_found() {
    let error = settle(None).expect_err("a missing frame is not a window");
    assert_eq!(error.code, ErrorCode::WindowNotFound);
    assert!(
        error.message.contains("no longer open"),
        "{}",
        error.message
    );
}

#[test]
fn a_frame_now_owned_by_another_process_is_a_window_that_is_not_found() {
    let error = settle(Some((listed(), state_of(Owner::Replaced)))).expect_err("another process");
    assert_eq!(error.code, ErrorCode::WindowNotFound);
    assert!(
        error.message.contains("different process"),
        "{}",
        error.message
    );
}

#[test]
fn a_frame_of_the_same_process_gives_its_listed_window_and_its_state() {
    let owner = Owner::Same(ProcessIdentity::new(ProcessId::new(4), "boot:1"));
    let (window, state) = settle(Some((listed(), state_of(owner)))).expect("the same process");
    assert_eq!(window.title, "Editor");
    assert_eq!(state.unique_client(), Some(7));
}

#[test]
fn every_outcome_of_the_read_keeps_the_error_a_caller_acts_on() {
    let cases = [
        (
            X11Read::Ready(NativeCorrelation::Ambiguous(vec![7, 8])),
            ErrorCode::AmbiguousTarget,
        ),
        (
            X11Read::Ready(NativeCorrelation::Incomplete),
            ErrorCode::ActionFailed,
        ),
        (X11Read::NoManager, ErrorCode::PlatformNotSupported),
        (X11Read::Unavailable, ErrorCode::PlatformNotSupported),
        (X11Read::NotX11, ErrorCode::PlatformNotSupported),
    ];
    for (correlation, code) in cases {
        assert_eq!(xid_or_error(correlation).expect_err("refused").code, code);
    }
    assert_eq!(
        xid_or_error(X11Read::Ready(NativeCorrelation::UniqueBijection(9))).expect("the id"),
        9
    );
}
