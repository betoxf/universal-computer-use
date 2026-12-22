use agent_desktop_core::{DeliverySemantics, ErrorCode, ProcessId, ProcessIdentity, WindowState};

use super::*;
use crate::system::display::display_error::DisplayCause;
use crate::system::process::process_facts::ProcessFacts;
use crate::system::window::native_correlation::NativeCorrelation;
use crate::system::x11::stacking::types::StackedWindow;
use crate::system::x11::{FrameExtents, protocol::WindowFlags, protocol::WindowKind};

const CLIENT: u32 = 0x0040_0003;
const OTHER: u32 = 0x0060_0001;
const INSTANCE: &str = "0123456789abcdef0123456789abcdef:99";

fn window() -> WindowInfo {
    WindowInfo {
        id: "w".to_owned(),
        title: "Doc".to_owned(),
        app: "app".to_owned(),
        pid: ProcessId::new(100),
        process_instance: Some(INSTANCE.to_owned()),
        bounds: None,
        state: WindowState::default(),
    }
}

fn facts(instance: &str) -> ProcessFacts {
    ProcessFacts {
        executable: None,
        comm: "app".to_owned(),
        exe_basename: None,
        instance: instance.to_owned(),
    }
}

fn state(owner: Owner, correlation: X11Read<NativeCorrelation>) -> SurfaceState {
    let mut state = SurfaceState::unread(correlation);
    state.owner = owner;
    state
}

fn same() -> Owner {
    Owner::Same(ProcessIdentity::new(100, INSTANCE))
}

fn unique(client: u32) -> X11Read<NativeCorrelation> {
    X11Read::Ready(NativeCorrelation::UniqueBijection(client))
}

fn cause_of(error: &AdapterError) -> Option<&str> {
    error.details.as_ref()?["cause"].as_str()
}

#[test]
fn another_process_instance_or_an_exited_process_ends_the_ref_and_an_unreadable_one_does_not() {
    let changed = process_verdict(Lookup::Found(facts("ffff0000:1")), &window());
    assert_eq!(changed.expect_err("changed").code, ErrorCode::StaleRef);
    let gone = process_verdict(Lookup::Gone, &window());
    assert_eq!(gone.expect_err("gone").code, ErrorCode::StaleRef);
    assert!(process_verdict(Lookup::Unreadable, &window()).is_ok());
    assert!(process_verdict(Lookup::Found(facts(INSTANCE)), &window()).is_ok());
}

#[test]
fn wayland_and_no_display_are_refused_before_any_write() {
    let wayland =
        gate_of(&DesktopTransport::Wayland("/run/wayland-0".into())).expect_err("wayland");
    assert_eq!(wayland.code, ErrorCode::ActionNotSupported);
    assert_eq!(cause_of(&wayland), Some("wayland_session"));
    assert_eq!(wayland.disposition, DeliverySemantics::not_delivered());
    let none = gate_of(&DesktopTransport::BusOnly(DisplayCause::NotConfigured)).expect_err("none");
    assert_eq!(none.code, ErrorCode::PlatformNotSupported);
    assert!(gate_of(&DesktopTransport::X11Native(":0".into())).is_ok());
}

#[test]
fn a_client_list_that_cannot_be_read_names_its_cause() {
    assert_eq!(
        cause_of(&active_of(X11Read::NoManager).expect_err("bare")),
        Some("no_window_manager")
    );
    assert_eq!(
        active_of(X11Read::Unavailable).expect_err("dark").code,
        ErrorCode::Timeout
    );
    let listed = ClientList {
        active: Some(OTHER),
        clients: Vec::new(),
    };
    assert_eq!(
        active_of(X11Read::Ready(listed)).expect("a list"),
        Some(OTHER)
    );
}

#[test]
fn the_first_read_names_one_client_or_refuses_with_its_cause() {
    assert_eq!(
        first_client(&state(same(), unique(CLIENT))).expect("one"),
        CLIENT
    );
    let ambiguous = X11Read::Ready(NativeCorrelation::Ambiguous(vec![1, 2]));
    assert_eq!(
        cause_of(&first_client(&state(same(), ambiguous)).expect_err("two")),
        Some("ambiguous_window")
    );
    let none = X11Read::Ready(NativeCorrelation::Incomplete);
    assert_eq!(
        cause_of(&first_client(&state(same(), none)).expect_err("none")),
        Some("window_not_mapped")
    );
    for owner in [Owner::Replaced, Owner::Gone, Owner::Unknown] {
        let error = first_client(&state(owner, unique(CLIENT))).expect_err("unproven");
        assert_eq!(error.code, ErrorCode::StaleRef);
        assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    }
}

#[test]
fn a_read_that_failed_keeps_its_own_cause_before_and_after_a_write() {
    let failed = SurfaceState::unread(X11Read::Unavailable);
    let unlisted = SurfaceState::unread(X11Read::Ready(NativeCorrelation::Incomplete));
    for (state, cause) in [
        (&failed, Cause::X11Unavailable),
        (&unlisted, Cause::WindowNotMapped),
    ] {
        let expected = refusal(cause);
        let first = first_client(state).expect_err("unread");
        assert_eq!(
            (&first.code, &first.details),
            (&expected.code, &expected.details)
        );
        let later = stamped(
            authorize(state, CLIENT).expect_err("unread"),
            DeliverySemantics::delivered_unverified(),
        );
        assert_eq!(
            (&later.code, &later.details),
            (&expected.code, &expected.details)
        );
        assert_eq!(later.disposition, DeliverySemantics::delivered_unverified());
    }
    let unlisted = X11Read::Ready(NativeCorrelation::Incomplete);
    for owner in [Owner::Replaced, Owner::Gone] {
        let changed = first_client(&state(owner, unlisted.clone())).expect_err("changed");
        assert_eq!(changed.code, ErrorCode::StaleRef);
    }
}

#[test]
fn a_later_write_needs_the_same_owner_and_the_same_one_client() {
    assert!(authorize(&state(same(), unique(CLIENT)), CLIENT).is_ok());
    for owner in [Owner::Replaced, Owner::Gone, Owner::Unknown] {
        let error = authorize(&state(owner, unique(CLIENT)), CLIENT).expect_err("owner");
        assert_eq!(error.code, ErrorCode::StaleRef);
    }
    let other = authorize(&state(same(), unique(OTHER)), CLIENT).expect_err("client");
    assert_eq!(other.code, ErrorCode::StaleRef);
    let twin = X11Read::Ready(NativeCorrelation::Ambiguous(vec![CLIENT, OTHER]));
    let error = authorize(&state(same(), twin), CLIENT).expect_err("twin");
    assert_eq!(cause_of(&error), Some("ambiguous_window"));
}

fn stacked(flags: WindowFlags, desktop: DesktopPlacement) -> StackedWindow {
    StackedWindow {
        shadow: (0, 0, 0, 0),
        id: CLIENT,
        flags,
        desktop,
        kind: WindowKind::Normal,
        client: crate::tree::Extents {
            x: 0,
            y: 0,
            width: 100,
            height: 100,
        },
        extents: FrameExtents {
            left: 0,
            right: 0,
            top: 0,
            bottom: 0,
        },
    }
}

fn snapshot(window: StackedWindow, current: Option<u32>) -> StackingSnapshot {
    StackingSnapshot {
        current_desktop: current,
        stack: vec![window],
        override_redirect_above: Vec::new(),
        override_redirect_receiving: Vec::new(),
        override_redirect_names: Vec::new(),
        layers: Vec::new(),
    }
}

const SHOWN: WindowFlags = WindowFlags {
    hidden: false,
    above: false,
    mapped: true,
};

#[test]
fn an_unmapped_window_is_refused_and_a_hidden_one_is_a_lift() {
    let unmapped = WindowFlags {
        mapped: false,
        ..SHOWN
    };
    let missing = view_of(
        &snapshot(stacked(unmapped, DesktopPlacement::On(0)), Some(0)),
        CLIENT,
    );
    assert_eq!(missing.expect_err("unmapped").as_str(), "window_not_mapped");
    let absent = view_of(
        &snapshot(stacked(SHOWN, DesktopPlacement::On(0)), Some(0)),
        OTHER,
    );
    assert_eq!(
        absent.expect_err("absent").as_str(),
        "manager_evidence_missing"
    );
    let hidden = WindowFlags {
        hidden: true,
        ..SHOWN
    };
    let view = view_of(
        &snapshot(stacked(hidden, DesktopPlacement::On(0)), Some(0)),
        CLIENT,
    )
    .expect("a view");
    assert!(view.hidden && view.other_desktop.is_none());
}

#[test]
fn only_a_known_other_desktop_is_switched_to_and_a_window_hidden_by_it_is_not_lifted() {
    for (placement, current, switch) in [
        (DesktopPlacement::On(0), Some(0), None),
        (DesktopPlacement::Sticky, Some(0), None),
        (DesktopPlacement::Unknown, Some(0), None),
        (DesktopPlacement::On(3), None, None),
        (DesktopPlacement::On(1), Some(0), Some(1)),
    ] {
        let view = view_of(&snapshot(stacked(SHOWN, placement), current), CLIENT).expect("a view");
        assert_eq!(view.other_desktop, switch, "{placement:?} {current:?}");
    }
    let hidden_there = WindowFlags {
        hidden: true,
        mapped: false,
        ..SHOWN
    };
    let view = view_of(
        &snapshot(stacked(hidden_there, DesktopPlacement::On(1)), Some(0)),
        CLIENT,
    )
    .expect("a view");
    assert_eq!((view.hidden, view.other_desktop), (false, Some(1)));
}

fn frame(minimized: Option<bool>, active: Option<bool>) -> FrameView {
    FrameView {
        minimized,
        active,
        modal: None,
        dialog: false,
    }
}

fn plain() -> ClientView {
    ClientView {
        hidden: false,
        other_desktop: None,
    }
}

#[test]
fn a_minimized_frame_or_a_hidden_client_is_a_lift_and_the_frame_wins() {
    assert_eq!(
        lift_cause(&frame(Some(true), None), &plain()),
        Some(Cause::WindowMinimized)
    );
    let hidden = ClientView {
        hidden: true,
        ..plain()
    };
    assert_eq!(
        lift_cause(&frame(Some(false), None), &hidden),
        Some(Cause::WindowHidden)
    );
    assert_eq!(
        lift_cause(&frame(Some(true), None), &hidden),
        Some(Cause::WindowMinimized)
    );
    assert_eq!(lift_cause(&frame(None, None), &plain()), None);
}

#[test]
fn a_window_may_already_be_active_only_with_no_switch_no_lift_and_the_display_naming_it() {
    let quiet = frame(Some(false), Some(true));
    assert!(may_be_active(&plain(), &quiet, Some(CLIENT), CLIENT));
    assert!(!may_be_active(&plain(), &quiet, Some(OTHER), CLIENT));
    assert!(!may_be_active(&plain(), &quiet, None, CLIENT));
    let elsewhere = ClientView {
        other_desktop: Some(1),
        ..plain()
    };
    assert!(!may_be_active(&elsewhere, &quiet, Some(CLIENT), CLIENT));
    assert!(!may_be_active(
        &plain(),
        &frame(Some(true), None),
        Some(CLIENT),
        CLIENT
    ));
}

#[test]
fn a_dialog_that_never_reports_active_is_silent_and_a_plain_or_strict_frame_is_not() {
    let dialog = |modal, dialog, active| FrameView {
        modal,
        dialog,
        active,
        minimized: None,
    };
    assert!(silent_dialog(Some(&dialog(Some(true), false, None))));
    assert!(silent_dialog(Some(&dialog(None, true, Some(false)))));
    assert!(!silent_dialog(Some(&dialog(Some(false), false, None))));
    assert!(!silent_dialog(Some(&dialog(Some(true), false, Some(true)))));
    assert!(!silent_dialog(None));
    assert!(frame_reports_active(Some(&frame(None, Some(true)))));
    assert!(!frame_reports_active(Some(&frame(None, Some(false)))));
    assert!(!frame_reports_active(None));
}

#[test]
fn the_timeout_cause_names_what_the_manager_did() {
    assert_eq!(
        timeout_cause(Some(OTHER), Some(CLIENT), CLIENT),
        Cause::FrameNotActive
    );
    assert_eq!(
        timeout_cause(None, None, CLIENT),
        Cause::ActivationNotGranted
    );
    assert_eq!(
        timeout_cause(Some(OTHER), Some(OTHER), CLIENT),
        Cause::ActivationRefused
    );
    assert_eq!(
        timeout_cause(Some(OTHER), None, CLIENT),
        Cause::ActivationRefused
    );
    assert_eq!(
        timeout_cause(None, Some(OTHER), CLIENT),
        Cause::ActivationRefused
    );
}
