use std::path::PathBuf;
use std::time::{Duration, Instant};

use agent_desktop_core::{
    DeliverySemantics, DragParams, ErrorCode, InteractionLease, MouseButton, MouseEvent,
    MouseEventKind, Point, WindowInfo,
};

use super::*;
use crate::system::display::display_error::DisplayCause;
use crate::system::display::session_capabilities::DesktopTransport;
use crate::system::display::session_services::ServiceFact;

fn wayland() -> SessionCapabilities {
    SessionCapabilities::for_test(DesktopTransport::Wayland(PathBuf::from("/wl")), None)
}

fn x11() -> SessionCapabilities {
    SessionCapabilities::for_test(DesktopTransport::X11Native(":1".into()), None)
}

fn present() -> Facts {
    Facts::filled(ServiceFact::Present)
}

fn request(gesture: Gesture, scope: Scope) -> Request {
    Request { gesture, scope }
}

fn window() -> WindowInfo {
    WindowInfo {
        id: "w1".to_owned(),
        title: "Doc".to_owned(),
        app: "app".to_owned(),
        pid: agent_desktop_core::ProcessId::new(1),
        process_instance: Some("i".to_owned()),
        bounds: None,
        state: Default::default(),
    }
}

fn refusal(decision: Decision) -> AdapterError {
    match decision {
        Decision::Refused(error) => error,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

fn cause_of(error: &AdapterError) -> Option<&str> {
    error.details.as_ref()?["cause"].as_str()
}

#[test]
fn an_x11_session_decides_the_x11_route_for_every_gesture() {
    for gesture in [
        Gesture::Keys,
        Gesture::Pointer("pointer"),
        Gesture::ShellClick,
    ] {
        let decision = decide(&x11(), &Facts::UNREAD, &request(gesture, Scope::Seat));
        assert!(matches!(decision, Decision::X11 { ref display } if display == ":1"));
    }
}

#[test]
fn a_wayland_session_with_no_pointer_route_refuses_wayland_session_before_delivery() {
    let no_virtual_pointer = Facts {
        virtual_pointer: ServiceFact::Absent,
        ..present()
    };
    let error = refusal(decide(
        &wayland(),
        &no_virtual_pointer,
        &request(Gesture::Pointer("mouse_event"), Scope::Seat),
    ));
    assert_eq!(cause_of(&error), Some("wayland_session"));
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    assert_eq!(
        error.details.as_ref().unwrap()["physical_delivery_started"],
        false
    );
}

#[test]
fn a_wayland_keyboard_and_shell_click_take_the_seat_route_when_the_service_answers() {
    for gesture in [Gesture::Keys, Gesture::ShellClick] {
        let decision = decide(&wayland(), &present(), &request(gesture, Scope::Seat));
        assert!(matches!(decision, Decision::MutterRemoteDesktop));
    }
    let absent = Facts::filled(ServiceFact::Absent);
    assert!(matches!(
        decide(
            &wayland(),
            &absent,
            &request(Gesture::ShellClick, Scope::Seat)
        ),
        Decision::Refused(_)
    ));
    assert!(matches!(
        decide(
            &wayland(),
            &Facts::UNREAD,
            &request(Gesture::Keys, Scope::Seat)
        ),
        Decision::Refused(_)
    ));
}

#[test]
fn a_window_scope_on_a_seat_route_is_refused_as_unconfirmed_and_an_app_scope_is_not() {
    let scoped = request(Gesture::Keys, Scope::Window(window()));
    let error = refusal(decide(&wayland(), &present(), &scoped));
    assert_eq!(error.details.as_ref().unwrap()["check"], "window_active");
    assert_eq!(cause_of(&error), Some("exact_window_focus_unconfirmed"));
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    assert!(matches!(
        decide(&x11(), &present(), &scoped),
        Decision::X11 { .. }
    ));
    let app = request(Gesture::Keys, Scope::App);
    assert!(matches!(
        decide(&wayland(), &present(), &app),
        Decision::MutterRemoteDesktop
    ));
}

#[test]
fn no_display_refuses_every_gesture_not_delivered() {
    let none =
        SessionCapabilities::for_test(DesktopTransport::BusOnly(DisplayCause::NotConfigured), None);
    for gesture in [
        Gesture::Keys,
        Gesture::Pointer("pointer"),
        Gesture::ShellClick,
    ] {
        let error = refusal(decide(
            &none,
            &Facts::UNREAD,
            &request(gesture, Scope::Seat),
        ));
        assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    }
}

#[test]
fn a_point_outside_the_coordinate_range_is_refused_before_any_display_or_consent_read() {
    let caps =
        SessionCapabilities::for_test(DesktopTransport::BusOnly(DisplayCause::NotConfigured), None);
    let lease = InteractionLease::guarded(Deadline::detached_after(2_000).unwrap(), ()).unwrap();
    let click_at = |point: Point| MouseEvent {
        kind: MouseEventKind::Click { count: 1 },
        point,
        button: MouseButton::Left,
        modifiers: Vec::new(),
    };
    for point in [
        Point {
            x: f64::NAN,
            y: 1.0,
        },
        Point {
            x: 1.0,
            y: 20_000_000.0,
        },
    ] {
        let params = DragParams {
            from: point.clone(),
            to: Point { x: 1.0, y: 1.0 },
            duration_ms: None,
            drop_delay_ms: None,
        };
        for error in [
            mouse_event(&caps, &click_at(point), &lease).unwrap_err(),
            crate::input::deliver::drag(&caps, &params, &lease).unwrap_err(),
        ] {
            assert_eq!(error.code, ErrorCode::InvalidArgs, "{error:?}");
        }
    }
}

#[test]
fn key_down_is_refused_before_any_display_lookup_and_a_silent_display_costs_nothing() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a silent socket");
    listener.set_nonblocking(true).expect("nonblocking");
    let port = listener.local_addr().expect("an address").port();
    let caps = SessionCapabilities::for_test(
        DesktopTransport::X11Native(format!("127.0.0.1:{}", port - 6000)),
        None,
    );
    let lease = InteractionLease::guarded(Deadline::detached_after(2_000).unwrap(), ()).unwrap();
    let event = MouseEvent {
        kind: MouseEventKind::Down,
        point: Point { x: 1.0, y: 1.0 },
        button: MouseButton::Left,
        modifiers: Vec::new(),
    };
    let started = Instant::now();
    let error = mouse_event(&caps, &event, &lease).expect_err("a held edge");
    assert!(
        started.elapsed() < Duration::from_millis(50),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(
        error.details.as_ref().unwrap()["requires_daemon_owned_transaction"],
        true
    );
    assert!(
        listener.accept().is_err(),
        "the display was never contacted"
    );
    let standalone = request(Gesture::Standalone("key-down"), Scope::Seat);
    assert_eq!(
        super::request(&standalone).expect_err("refused").code,
        ErrorCode::ActionNotSupported
    );
    assert!(matches!(
        decide(&caps, &Facts::UNREAD, &standalone),
        Decision::Refused(_)
    ));
}

#[test]
fn a_wayland_keyboard_with_no_remote_desktop_takes_the_virtual_keyboard_when_it_is_advertised() {
    let only_virtual = |fact| Facts {
        remote_desktop: ServiceFact::Absent,
        virtual_keyboard: fact,
        ..Facts::UNREAD
    };
    let keys = request(Gesture::Keys, Scope::Seat);
    assert!(matches!(
        decide(&wayland(), &only_virtual(ServiceFact::Present), &keys),
        Decision::VirtualDevices
    ));
    for fact in [ServiceFact::Absent, ServiceFact::Unread] {
        assert!(matches!(
            decide(&wayland(), &only_virtual(fact), &keys),
            Decision::Refused(_)
        ));
    }
    assert!(matches!(
        decide(&wayland(), &present(), &keys),
        Decision::MutterRemoteDesktop
    ));
    let scoped = request(Gesture::Keys, Scope::Window(window()));
    let error = refusal(decide(
        &wayland(),
        &only_virtual(ServiceFact::Present),
        &scoped,
    ));
    assert_eq!(cause_of(&error), Some("exact_window_focus_unconfirmed"));
    let shell = request(Gesture::ShellClick, Scope::Seat);
    assert!(matches!(
        decide(&wayland(), &only_virtual(ServiceFact::Present), &shell),
        Decision::Refused(_)
    ));
}
