use std::path::PathBuf;

use super::*;
use crate::system::display::display_error::display_cause_error;
use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};
use crate::system::display::session_services::{Facts, ServiceFact};
use agent_desktop_core::{DeliverySemantics, ErrorCode};

fn wayland(xwayland: Option<&str>) -> SessionCapabilities {
    SessionCapabilities::for_test(DesktopTransport::Wayland(PathBuf::from("/wl")), xwayland)
}

#[test]
fn x11_routes_every_intent_to_its_display() {
    let caps = SessionCapabilities::for_test(DesktopTransport::X11Native(":3".into()), None);
    for fact in [
        ServiceFact::Present,
        ServiceFact::Absent,
        ServiceFact::Unread,
    ] {
        for intent in Intent::ALL {
            assert_eq!(
                route_for(&caps, &Facts::filled(fact), intent),
                Route::X11(":3".into()),
                "{intent:?} with {fact:?}"
            );
        }
    }
}

#[test]
fn a_wayland_route_follows_its_own_service_fact() {
    let caps = wayland(None);
    let cases = [
        (Intent::Keyboard, Route::MutterRemoteDesktop),
        (Intent::Capture, Route::PortalScreenshot),
        (Intent::Clipboard, Route::WlClipboardTool),
    ];
    for (intent, present) in cases {
        let route = |fact| route_for(&caps, &Facts::filled(fact), intent);
        assert_eq!(route(ServiceFact::Present), present, "{intent:?}");
        assert_eq!(route(ServiceFact::Unread), Route::Unknown, "{intent:?}");
        let absent = if intent == Intent::Keyboard {
            Refusal::NoGrant
        } else {
            Refusal::ServiceAbsent
        };
        assert_eq!(
            route(ServiceFact::Absent),
            Route::Unavailable(absent),
            "{intent:?}"
        );
    }
}

#[test]
fn input_takes_the_portal_grant_only_when_no_compositor_service_carries_it() {
    use ServiceFact::{Absent, Present, Unread};
    let caps = wayland(None);
    let route = |intent, remote_desktop, virtual_keyboard, portal_grant| {
        let facts = Facts {
            remote_desktop,
            virtual_keyboard,
            portal_grant,
            ..Facts::UNREAD
        };
        route_for(&caps, &facts, intent)
    };
    for grant in [Present, Absent, Unread] {
        assert_eq!(
            route(Intent::Keyboard, Present, Absent, grant),
            Route::MutterRemoteDesktop
        );
        assert_eq!(
            route(Intent::Keyboard, Absent, Present, grant),
            Route::VirtualDevices
        );
    }
    assert_eq!(
        route(Intent::Keyboard, Absent, Absent, Present),
        Route::PortalEis
    );
    assert_eq!(
        route(Intent::Keyboard, Absent, Absent, Absent),
        Route::Unavailable(Refusal::NoGrant)
    );
    assert_eq!(
        route(Intent::Keyboard, Absent, Absent, Unread),
        Route::Unknown
    );
    assert_eq!(
        route(Intent::Keyboard, Absent, Unread, Present),
        Route::Unknown
    );
    for intent in [Intent::Pointer, Intent::ShellPointer] {
        assert_eq!(
            route(intent, Absent, Absent, Present),
            Route::PortalEis,
            "{intent:?}"
        );
    }
    assert_eq!(
        route(Intent::Pointer, Present, Absent, Present),
        Route::Unavailable(Refusal::WaylandSession)
    );
    assert_eq!(
        route(Intent::ShellPointer, Present, Absent, Present),
        Route::MutterRemoteDesktop
    );
    assert_eq!(
        route(Intent::Pointer, Absent, Absent, Absent),
        Route::Unavailable(Refusal::NoGrant)
    );
    assert_eq!(
        route(Intent::Pointer, Absent, Absent, Unread),
        Route::Unknown
    );
}

#[test]
fn a_pointer_with_no_grant_is_denied_and_names_the_request() {
    let caps = wayland(None);
    let facts = Facts {
        remote_desktop: ServiceFact::Absent,
        virtual_pointer: ServiceFact::Absent,
        portal_grant: ServiceFact::Absent,
        ..Facts::UNREAD
    };
    let error = input_route_with(&caps, &facts, Intent::Pointer).expect_err("no grant");
    assert_eq!(error.code, ErrorCode::PermDenied);
    assert!(
        error
            .suggestion
            .as_deref()
            .is_some_and(|text| text.contains("permissions --request"))
    );
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
}

#[test]
fn the_portal_grant_is_read_only_when_no_compositor_service_carries_the_input() {
    use crate::system::display::session_services::Service;
    let facts_of = |remote_desktop, virtual_keyboard| {
        let mut asked: Vec<Vec<Service>> = Vec::new();
        let facts = read_input_facts(Intent::Keyboard, &mut |wanted| {
            asked.push(wanted.to_vec());
            Facts {
                remote_desktop,
                virtual_keyboard,
                portal_grant: if wanted == [Service::PortalGrant] {
                    ServiceFact::Present
                } else {
                    ServiceFact::Unread
                },
                ..Facts::UNREAD
            }
        });
        (
            facts.portal_grant,
            asked.iter().any(|w| w == &[Service::PortalGrant]),
        )
    };
    assert_eq!(
        facts_of(ServiceFact::Present, ServiceFact::Unread),
        (ServiceFact::Unread, false)
    );
    assert_eq!(
        facts_of(ServiceFact::Absent, ServiceFact::Present),
        (ServiceFact::Unread, false)
    );
    assert_eq!(
        facts_of(ServiceFact::Absent, ServiceFact::Absent),
        (ServiceFact::Present, true)
    );
}

#[test]
fn a_wayland_route_reads_only_the_fact_of_its_own_service() {
    let caps = wayland(None);
    let only_portal = Facts {
        portal_screenshot: ServiceFact::Present,
        ..Facts::filled(ServiceFact::Absent)
    };
    assert_eq!(
        route_for(&caps, &only_portal, Intent::Capture),
        Route::PortalScreenshot
    );
    assert_eq!(
        route_for(&caps, &only_portal, Intent::Keyboard),
        Route::Unavailable(Refusal::NoGrant)
    );
}

#[test]
fn the_wayland_pointer_follows_the_virtual_pointer_global_and_the_overlay_stays_refused() {
    let caps = wayland(Some(":1"));
    for fact in [
        ServiceFact::Present,
        ServiceFact::Absent,
        ServiceFact::Unread,
    ] {
        assert_eq!(
            route_for(&caps, &Facts::filled(fact), Intent::CursorOverlay),
            Route::Unavailable(Refusal::WaylandSession),
            "overlay with {fact:?}"
        );
        let facts = Facts {
            virtual_pointer: fact,
            ..Facts::UNREAD
        };
        let expected = match fact {
            ServiceFact::Present => Route::VirtualDevices,
            _ => Route::Unavailable(Refusal::WaylandSession),
        };
        assert_eq!(
            route_for(&caps, &facts, Intent::Pointer),
            expected,
            "pointer with {fact:?}"
        );
    }
}

fn bus_only(cause: DisplayCause) -> SessionCapabilities {
    SessionCapabilities::for_test(DesktopTransport::BusOnly(cause), None)
}

#[test]
fn a_display_refusal_for_input_is_not_delivered_and_names_both_variables() {
    let error = input_route_with(
        &bus_only(DisplayCause::NotConfigured),
        &Facts::UNREAD,
        Intent::Keyboard,
    )
    .expect_err("no display");

    assert_eq!(error.code, ErrorCode::PlatformNotSupported);
    assert!(
        error
            .suggestion
            .as_deref()
            .expect("suggestion")
            .contains("WAYLAND_DISPLAY")
    );
    assert_eq!(
        error.details.expect("details")["physical_delivery_started"],
        false
    );
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
}

#[test]
fn every_discovery_cause_keeps_the_shared_display_error_for_input() {
    let causes = [
        DisplayCause::NotConfigured,
        DisplayCause::Missing {
            address: "test endpoint".into(),
        },
        DisplayCause::Refused {
            detail: "test endpoint".into(),
        },
    ];
    for cause in causes {
        let shared = display_cause_error(&cause);
        let actual = input_route_with(&bus_only(cause), &Facts::UNREAD, Intent::Pointer)
            .expect_err("unreachable");

        assert_eq!(actual.code, shared.code);
        assert_eq!(actual.message, shared.message);
        assert_eq!(
            actual.details.as_ref().expect("details")["display_unavailable"],
            shared.details.expect("details")["display_unavailable"]
        );
        assert_eq!(actual.disposition, DeliverySemantics::not_delivered());
    }
}

#[test]
fn a_wayland_pointer_stays_a_route_and_an_unread_keyboard_service_is_refused() {
    let caps = wayland(None);

    assert_eq!(
        input_route_with(&caps, &Facts::UNREAD, Intent::Pointer).expect("route"),
        Route::Unavailable(Refusal::WaylandSession)
    );
    let unread =
        input_route_with(&caps, &Facts::UNREAD, Intent::Keyboard).expect_err("unread service");
    assert_eq!(unread.code, ErrorCode::Timeout);
    assert_eq!(unread.disposition, DeliverySemantics::not_delivered());
    assert_eq!(
        input_route_with(
            &caps,
            &Facts::filled(ServiceFact::Present),
            Intent::Keyboard
        )
        .expect("route"),
        Route::MutterRemoteDesktop
    );
}

#[test]
fn a_keyboard_route_reads_the_remote_desktop_and_no_other_service() {
    use crate::system::display::session_services::Service;
    assert_eq!(
        services_read_for(Intent::Keyboard),
        &[Service::RemoteDesktop]
    );
    assert_eq!(
        services_read_for(Intent::Pointer),
        &[Service::RemoteDesktop, Service::VirtualPointer]
    );
    for intent in [Intent::Capture, Intent::Clipboard] {
        assert!(services_read_for(intent).is_empty(), "{intent:?}");
    }
}

#[test]
fn a_wayland_capture_prefers_the_portal_then_the_compositor_copy() {
    let caps = wayland(None);
    let facts = |portal, native| Facts {
        portal_screenshot: portal,
        native_capture: native,
        ..Facts::filled(ServiceFact::Absent)
    };
    assert_eq!(
        route_for(
            &caps,
            &facts(ServiceFact::Present, ServiceFact::Present),
            Intent::Capture
        ),
        Route::PortalScreenshot
    );
    assert_eq!(
        route_for(
            &caps,
            &facts(ServiceFact::Absent, ServiceFact::Present),
            Intent::Capture
        ),
        Route::WlScreenCopy
    );
    assert_eq!(
        route_for(
            &caps,
            &facts(ServiceFact::Absent, ServiceFact::Absent),
            Intent::Capture
        ),
        Route::Unavailable(Refusal::ServiceAbsent)
    );
    assert_eq!(
        route_for(
            &caps,
            &facts(ServiceFact::Absent, ServiceFact::Unread),
            Intent::Capture
        ),
        Route::Unknown
    );
}

#[test]
fn a_wayland_clipboard_prefers_the_tools_then_the_compositor_data_control() {
    let caps = wayland(None);
    let facts = |tools, native| Facts {
        wl_clipboard_tools: tools,
        native_clipboard: native,
        ..Facts::filled(ServiceFact::Absent)
    };
    assert_eq!(
        route_for(
            &caps,
            &facts(ServiceFact::Present, ServiceFact::Present),
            Intent::Clipboard
        ),
        Route::WlClipboardTool
    );
    assert_eq!(
        route_for(
            &caps,
            &facts(ServiceFact::Absent, ServiceFact::Present),
            Intent::Clipboard
        ),
        Route::WlDataControl
    );
    assert_eq!(
        route_for(
            &caps,
            &facts(ServiceFact::Absent, ServiceFact::Absent),
            Intent::Clipboard
        ),
        Route::Unavailable(Refusal::ServiceAbsent)
    );
    assert_eq!(
        route_for(
            &caps,
            &facts(ServiceFact::Unread, ServiceFact::Absent),
            Intent::Clipboard
        ),
        Route::Unknown
    );
}
