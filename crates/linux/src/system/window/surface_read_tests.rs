use agent_desktop_core::{Deadline, ErrorCode, ProcessIdentity};

use super::*;
use crate::system::display::display_error::DisplayCause;
use crate::system::registry::listed_window::ListedWindow;
use crate::system::window::native_correlation::fixture::{Shape, client, frame, list};
use crate::system::window::surface_state::Mapping;

const APP: u32 = 7;
const DECORATION_HOST: u32 = 500;

fn record(desktop: DesktopTransport, xwayland: Option<&str>) -> SessionCapabilities {
    SessionCapabilities::for_test(desktop, xwayland)
}

fn deadline() -> Deadline {
    Deadline::after(5_000).expect("a deadline")
}

#[test]
fn an_unreachable_display_is_reported_as_the_display_when_listing_windows() {
    let caps = record(
        DesktopTransport::BusOnly(DisplayCause::Missing {
            address: "DISPLAY=:999 names a server that is not running".to_owned(),
        }),
        None,
    );
    let error = read_reach(&caps, || {
        unreachable!("an unreachable display is not probed")
    })
    .expect_err("an unreachable display is not read");
    assert_eq!(error.code, ErrorCode::PlatformNotSupported);
}

#[test]
fn only_an_x11_display_that_is_not_an_xwayland_is_read_for_native_windows() {
    let x11 = || record(DesktopTransport::X11Native(":1".into()), None);
    let wayland = |xwayland| {
        record(
            DesktopTransport::Wayland("/run/user/1000/wayland-0".into()),
            xwayland,
        )
    };
    let reach = read_reach(&wayland(None), || unreachable!("not probed")).unwrap();
    assert_eq!(reach.endpoint, Endpoint::WaylandOnly);
    assert!(!reach.reads_x11);
    let reach = read_reach(&wayland(Some(":0")), || unreachable!("not probed")).unwrap();
    assert_eq!(reach.endpoint, Endpoint::XWayland);
    let plain = read_reach(&x11(), || Some(false)).unwrap();
    assert_eq!(
        (plain.endpoint, plain.reads_x11),
        (Endpoint::X11Native, true)
    );
    let behind = read_reach(&x11(), || Some(true)).unwrap();
    assert_eq!(
        (behind.endpoint, behind.reads_x11),
        (Endpoint::XWayland, false)
    );
}

#[test]
fn a_probe_that_does_not_answer_reads_x11_with_an_unknown_endpoint() {
    let caps = record(DesktopTransport::X11Native(":1".into()), None);
    let reach = read_reach(&caps, || None).unwrap();
    assert_eq!((reach.endpoint, reach.reads_x11), (Endpoint::Unknown, true));
}

#[test]
fn an_expired_window_read_is_timeout_instead_of_an_unsupported_surface() {
    let caps = record(DesktopTransport::X11Native(":1".into()), None);
    let window = frame(APP, "Document", Shape::Shown, false);
    let error = without_helpers(
        vec![window],
        &caps,
        &X11Read::Unavailable,
        Deadline::after(0).unwrap(),
    )
    .unwrap_err();
    assert_eq!(error.code, ErrorCode::Timeout);
}

#[test]
fn a_session_with_no_x11_display_answers_with_no_state_for_a_showing_frame_and_drops_a_husk() {
    let windows = vec![
        frame(APP, "Shown", Shape::Shown, true),
        frame(APP, "Husk", Shape::Unshown, false),
    ];
    for native in [X11Read::Unavailable, X11Read::NoManager, X11Read::NotX11] {
        let kept = without_ghosts(windows.clone(), &native);
        assert_eq!(kept.len(), 1, "{native:?}");
        let states = surface_states(
            &kept,
            &SurfaceEvidence {
                native: &native,
                desktops: None,
                stack: None,
                endpoint: Endpoint::Unknown,
                generation: 0,
            },
        );
        assert_eq!(states[0].mapping, Mapping::Unknown);
        assert_eq!(
            states[0].correlation,
            match &native {
                X11Read::NotX11 => X11Read::NotX11,
                X11Read::NoManager => X11Read::NoManager,
                _ => X11Read::Unavailable,
            }
        );
    }
}

#[test]
fn two_shown_same_titled_frames_on_one_client_are_both_listed_and_both_ambiguous() {
    let windows: Vec<ListedWindow> = vec![
        frame(APP, "Doc", Shape::Shown, false),
        frame(APP, "Doc", Shape::Shown, false),
    ];
    let native = X11Read::Ready(list(Some(1), vec![client(1, APP, "Doc")]));
    let kept = without_ghosts(windows, &native);
    assert_eq!(kept.len(), 2);
    let states = surface_states(
        &kept,
        &SurfaceEvidence {
            native: &native,
            desktops: None,
            stack: None,
            endpoint: Endpoint::X11Native,
            generation: 0,
        },
    );
    for state in &states {
        assert_eq!(
            state.correlation,
            X11Read::Ready(NativeCorrelation::Ambiguous(vec![1]))
        );
    }
}

#[test]
fn the_display_owners_frames_are_dropped_and_every_other_application_stays() {
    let windows = vec![
        frame(APP, "App", Shape::Shown, false),
        frame(DECORATION_HOST, "Shell", Shape::Shown, false),
    ];
    let kept = without_owner_frames(windows.clone(), |pid| pid == DECORATION_HOST, deadline())
        .expect("the owner's frames are dropped");
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].frame.pid, APP);
    let unproven = without_owner_frames(windows, |_| false, deadline())
        .expect("an owner that is not proven hides nothing");
    assert_eq!(unproven.len(), 2);
}

#[test]
fn the_owner_of_a_frame_is_the_stored_process_only_while_the_instance_matches() {
    let stored = ProcessIdentity::new(APP, "boot:1");
    let reused = ProcessIdentity::new(APP, "boot:2");
    assert_eq!(
        owner_of(Some(&stored), Some(&stored)),
        Owner::Same(stored.clone())
    );
    assert_eq!(owner_of(Some(&reused), Some(&stored)), Owner::Replaced);
    assert_eq!(owner_of(None, Some(&stored)), Owner::Gone);
    assert_eq!(owner_of(None, None), Owner::Unknown);
}

#[test]
fn an_unanswered_frame_read_is_a_timeout_not_a_closed_window() {
    let unanswered = [AppOutcome {
        app: 0,
        read: RootRead::TimedOut,
    }];
    let error = require_frame_or_answers::<()>(None, &unanswered)
        .expect_err("an unread frame cannot prove the window closed");
    assert_eq!(error.code, ErrorCode::Timeout);
    assert_eq!(error.details.unwrap()["kind"], "frames_unanswered");
    assert_eq!(
        error.disposition,
        agent_desktop_core::DeliverySemantics::not_delivered()
    );
}

#[test]
fn a_complete_read_without_the_frame_proves_the_window_closed() {
    let answered = [AppOutcome {
        app: 0,
        read: RootRead::Read,
    }];
    assert!(
        require_frame_or_answers::<()>(None, &answered)
            .expect("an answered read")
            .is_none()
    );
}

#[test]
fn an_unanswered_sibling_does_not_hide_a_listed_frame() {
    let unanswered = [AppOutcome {
        app: 0,
        read: RootRead::TimedOut,
    }];
    assert_eq!(
        require_frame_or_answers(Some(1), &unanswered).expect("the frame was read"),
        Some(1)
    );
}
