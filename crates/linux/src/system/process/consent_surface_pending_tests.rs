use std::path::PathBuf;

use agent_desktop_core::Point;

use super::tests::idle_backend;
use super::{PORTAL_FRONTEND, refuse_consent_surface_at, refuse_focused_consent_surface};
use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};
use crate::tree::test_support::atspi_seam::{AtspiSeam, Scene, drive};
use crate::tree::vocabulary::states::FOCUSED;

const TEST: &str = "system::process::consent_surface::pending_tests::";

struct PendingRequest;

#[zbus::interface(name = "org.freedesktop.portal.Request")]
impl PendingRequest {
    fn close(&self) {}
}

fn focused_request(seam: &AtspiSeam) -> (zbus::Connection, Vec<(String, String)>) {
    let connection = zbus::block_on(
        zbus::connection::Builder::address(seam.session_address())
            .expect("session address")
            .name(PORTAL_FRONTEND)
            .expect("frontend name")
            .build(),
    )
    .expect("frontend connection");
    let sender = super::request_sender(connection.unique_name().expect("unique name"));
    let path = format!("/org/freedesktop/portal/desktop/request/{sender}/consent");
    zbus::block_on(connection.object_server().at(path, PendingRequest))
        .expect("the focused external process has a pending request");
    (connection, Vec::new())
}

#[test]
fn a_focused_external_requester_does_not_exempt_shell_consent() {
    let mut requester = idle_backend();
    requester.frames[0].states = vec![FOCUSED];
    drive(
        &format!("{TEST}a_focused_external_requester_does_not_exempt_shell_consent"),
        &[requester],
        focused_request,
        |scene: &Scene| {
            let caps = SessionCapabilities::for_test(
                DesktopTransport::Wayland(PathBuf::from("/nonexistent/wayland-0")),
                None,
            );
            let point = Point { x: 50.0, y: 50.0 };
            for result in [
                refuse_focused_consent_surface(&caps, scene.deadline()),
                refuse_consent_surface_at(&caps, &[&point], scene.deadline()),
            ] {
                let error = result.expect_err("focus does not identify a non-consent request");
                assert_eq!(error.code, agent_desktop_core::ErrorCode::PolicyDenied);
                assert_eq!(
                    error.disposition,
                    agent_desktop_core::DeliverySemantics::not_delivered()
                );
                let details = error.details.expect("consent details");
                assert_eq!(details["bus_name"], PORTAL_FRONTEND);
                assert_eq!(details["physical_delivery_started"], false);
            }
        },
    );
}

fn shell_dialog(
    seam: &AtspiSeam,
) -> (
    (zbus::Connection, crate::system::x11::seam::Seam),
    Vec<(String, String)>,
) {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::ConnectionExt;

    let ((owner, display), variables) = super::x11_tests::focused_window_beside(
        seam,
        super::wiring_tests::own_active_portal_request,
    );
    let active = display
        .connection
        .get_input_focus()
        .expect("focus query")
        .reply()
        .expect("shell focus")
        .focus;
    display
        .connection
        .delete_property(active, display.atom("_NET_WM_PID"))
        .expect("the shell dialog has no proven recipient pid")
        .check()
        .expect("pid removed");
    display.connection.flush().expect("flushed");
    ((owner, display), variables)
}

#[test]
fn shell_consent_is_refused_when_the_registered_backend_has_only_hidden_frames() {
    use agent_desktop_core::{MouseButton, MouseEvent, MouseEventKind};

    drive(
        &format!(
            "{TEST}shell_consent_is_refused_when_the_registered_backend_has_only_hidden_frames"
        ),
        &[idle_backend()],
        shell_dialog,
        |scene: &Scene| {
            let caps = super::x11_tests::x11(scene);
            super::tests::refused(
                refuse_focused_consent_surface(&caps, scene.deadline())
                    .expect_err("the shell may show consent without a backend window"),
            );
            let event = MouseEvent {
                kind: MouseEventKind::Click { count: 1 },
                point: Point { x: 50.0, y: 50.0 },
                button: MouseButton::Left,
                modifiers: Vec::new(),
            };
            super::tests::refused(
                crate::input::deliver::mouse_event(&caps, &event, &super::x11_tests::lease(scene))
                    .expect_err("no approval click is sent to the shell-rendered dialog"),
            );
        },
    );
}
