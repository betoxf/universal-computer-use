use std::path::PathBuf;

use super::*;
use crate::input::deliver::{Decision, Gesture, Request, Scope, decide};
use crate::system::display::display_error::DisplayCause;
use crate::system::display::session_route::{capture_route_with, input_route_with};
use crate::system::display::session_services::ServiceFact;

const FACTS: [ServiceFact; 3] = [
    ServiceFact::Present,
    ServiceFact::Absent,
    ServiceFact::Unread,
];

fn records() -> Vec<(SessionCapabilities, &'static str, &'static str)> {
    let wayland = || DesktopTransport::Wayland(PathBuf::from("/wl"));
    vec![
        (
            SessionCapabilities::for_test(DesktopTransport::X11Native(":1".into()), None),
            "x11",
            "available",
        ),
        (
            SessionCapabilities::for_test(wayland(), None),
            "wayland",
            "unavailable",
        ),
        (
            SessionCapabilities::for_test(wayland(), Some(":2")),
            "wayland",
            "available",
        ),
        (
            SessionCapabilities::for_test(
                DesktopTransport::BusOnly(DisplayCause::NotConfigured),
                None,
            ),
            "none",
            "unavailable",
        ),
    ]
}

fn every_facts() -> Vec<Facts> {
    let mut all = Vec::new();
    for remote_desktop in FACTS {
        for portal_screenshot in FACTS {
            for wl_clipboard_tools in FACTS {
                for native_capture in FACTS {
                    for native_clipboard in FACTS {
                        for virtual_keyboard in FACTS {
                            for virtual_pointer in FACTS {
                                for portal_grant in FACTS {
                                    all.push(Facts {
                                        remote_desktop,
                                        portal_screenshot,
                                        wl_clipboard_tools,
                                        native_capture,
                                        native_clipboard,
                                        virtual_keyboard,
                                        virtual_pointer,
                                        portal_grant,
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    all
}

#[test]
fn status_agrees_with_the_delivery_decision_for_every_record_and_fact() {
    for (caps, display, window_control) in records() {
        for facts in every_facts() {
            let value = surface(&caps, &facts, true, ExtensionState::Unavailable);
            let status = |delivered| {
                if delivered {
                    "headed_only"
                } else {
                    "unavailable"
                }
            };
            assert_eq!(value["display"], display, "{:?}", caps.desktop());
            assert_eq!(
                value["routes"]["window_control"],
                window_control,
                "{:?}",
                caps.desktop()
            );
            for (route, gesture) in [
                ("pointer", Gesture::Pointer("pointer")),
                ("shell_pointer", Gesture::ShellClick),
                ("keyboard", Gesture::Keys),
            ] {
                let request = Request {
                    gesture,
                    scope: Scope::Seat,
                };
                let delivered = matches!(
                    decide(&caps, &facts, &request),
                    Decision::X11 { .. }
                        | Decision::MutterRemoteDesktop
                        | Decision::VirtualDevices
                        | Decision::PortalEis
                );
                assert_eq!(
                    value["routes"][route],
                    status(delivered),
                    "{:?} {route} {facts:?}",
                    caps.desktop()
                );
            }
            let clipboard = matches!(
                input_route_with(&caps, &facts, Intent::Clipboard),
                Ok(route) if !matches!(route, Route::Unavailable(_))
            );
            assert_eq!(
                value["routes"]["clipboard"],
                status(clipboard),
                "{:?} clipboard {facts:?}",
                caps.desktop()
            );
            let delivered = capture_route_with(&caps, &facts).is_ok();
            assert_eq!(
                value["routes"]["capture"],
                status(delivered),
                "{:?} capture",
                caps.desktop()
            );
        }
    }
}

#[test]
fn a_wayland_capture_reports_unavailable_only_when_no_capture_service_is_known() {
    let caps = SessionCapabilities::for_test(DesktopTransport::Wayland(PathBuf::from("/wl")), None);
    let capture = |portal, native| {
        let facts = Facts {
            portal_screenshot: portal,
            native_capture: native,
            ..Facts::filled(ServiceFact::Absent)
        };
        surface(&caps, &facts, true, ExtensionState::Unavailable)["routes"]["capture"].clone()
    };
    assert_eq!(
        capture(ServiceFact::Absent, ServiceFact::Absent),
        "unavailable"
    );
    assert_eq!(
        capture(ServiceFact::Absent, ServiceFact::Present),
        "headed_only"
    );
    assert_eq!(
        capture(ServiceFact::Present, ServiceFact::Absent),
        "headed_only"
    );
    assert_eq!(
        capture(ServiceFact::Absent, ServiceFact::Unread),
        "headed_only"
    );
}

#[test]
fn an_x11_listener_that_never_answers_reports_no_display_and_no_route() {
    let caps = SessionCapabilities::for_test(DesktopTransport::X11Native(":1".into()), None);
    let value = surface(&caps, &Facts::UNREAD, false, ExtensionState::Unavailable);
    assert_eq!(value["display"], "none");
    for route in [
        "pointer",
        "keyboard",
        "window_control",
        "capture",
        "clipboard",
    ] {
        assert_eq!(value["routes"][route], "unavailable", "{route}");
    }
}

#[test]
fn a_silent_x_server_never_gets_the_x11_answer_the_status_needs() {
    let dir = std::path::Path::new("/tmp/.X11-unix");
    std::fs::create_dir_all(dir).expect("socket dir");
    let number = 40_000 + std::process::id() % 10_000;
    let socket = dir.join(format!("X{number}"));
    let listener = std::os::unix::net::UnixListener::bind(&socket).expect("bind");
    let caps =
        SessionCapabilities::for_test(DesktopTransport::X11Native(format!(":{number}")), None);
    let answered = x11_answers(
        &caps,
        agent_desktop_core::Deadline::after(300).expect("deadline"),
    );
    drop(listener);
    std::fs::remove_file(&socket).expect("cleanup");
    assert!(!answered);
    assert_eq!(
        surface(&caps, &Facts::UNREAD, answered, ExtensionState::Unavailable)["display"],
        "none"
    );
}

fn alive(_: &str) -> Result<(), crate::system::x11::MonitorFault> {
    Ok(())
}

fn dead(_: &str) -> Result<(), crate::system::x11::MonitorFault> {
    Err(crate::system::x11::MonitorFault::Unreachable(
        "connection refused".into(),
    ))
}

#[test]
fn a_server_that_died_is_proved_again_and_stops_answering() {
    let deadline = agent_desktop_core::Deadline::after(2_000).expect("deadline");
    let caps = SessionCapabilities::for_test(DesktopTransport::X11Native(":9999".into()), None);
    caps.answer_x11_with(":9999", deadline, alive)
        .expect("alive");
    caps.answer_x11_with(":9999", deadline, dead)
        .expect("a proven answer is reused until a failure drops it");
    caps.forget_x11_answer();
    caps.answer_x11_with(":9999", deadline, dead)
        .expect_err("the dead server no longer answers");
}

#[test]
fn a_portal_free_wlroots_session_reports_native_capture_and_clipboard() {
    let caps = SessionCapabilities::for_test(DesktopTransport::Wayland(PathBuf::from("/wl")), None);
    let facts = Facts {
        portal_screenshot: ServiceFact::Absent,
        native_capture: ServiceFact::Present,
        wl_clipboard_tools: ServiceFact::Absent,
        native_clipboard: ServiceFact::Present,
        ..Facts::filled(ServiceFact::Absent)
    };
    let value = surface(&caps, &facts, false, ExtensionState::Unavailable);
    assert_eq!(value["display"], "wayland");
    assert_eq!(value["routes"]["capture"], "headed_only");
    assert_eq!(value["routes"]["clipboard"], "headed_only");
}
