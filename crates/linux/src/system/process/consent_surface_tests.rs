use agent_desktop_core::{
    Action, ActionRequest, AdapterError, Deadline, DeliverySemantics, ErrorCode, InteractionLease,
    InteractionPolicy, MouseButton, MouseEvent, MouseEventKind, NativeHandle, Point,
};

use super::refuse_consent_surface;
use crate::tree::test_support::atspi_seam::{AtspiSeam, Scene, drive};
use crate::tree::test_support::scripted_tree::{ScriptedApp, ScriptedNode};

const TEST: &str = "system::process::consent_surface::tests::";
pub(super) const BACKEND: &str = "org.freedesktop.impl.portal.desktop.scripted";

pub(super) fn refused(error: AdapterError) {
    assert_eq!(error.code, ErrorCode::PolicyDenied, "{error:?}");
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    let details = error.details.expect("details");
    assert_eq!(details["kind"], "consent_surface");
    assert_eq!(details["bus_name"], BACKEND);
    assert_eq!(details["physical_delivery_started"], false);
}

pub(super) fn dialog() -> ScriptedApp {
    use crate::tree::vocabulary::states::{SHOWING, VISIBLE};
    let mut frame = ScriptedNode::frame("Allow screen sharing?", &[SHOWING, VISIBLE]);
    frame.actions = vec!["click".to_owned()];
    ScriptedApp {
        name: "dialog".to_owned(),
        frames: vec![frame],
    }
}

/// A registered portal backend with a hidden frame. Consent may still be
/// rendered by a separate shell process.
pub(super) fn idle_backend() -> ScriptedApp {
    ScriptedApp {
        name: "backend".to_owned(),
        frames: vec![ScriptedNode::frame("Backend", &[])],
    }
}

pub(super) fn own_backend_name(seam: &AtspiSeam) -> (zbus::Connection, Vec<(String, String)>) {
    let owner = zbus::block_on(
        zbus::connection::Builder::address(seam.session_address())
            .expect("the session address parses")
            .name(BACKEND)
            .expect("the backend name is valid")
            .build(),
    )
    .expect("this process owns the portal backend name");
    (owner, Vec::new())
}

#[test]
fn a_ref_action_on_a_window_of_a_portal_backend_is_refused_before_anything_is_sent() {
    drive(
        &format!(
            "{TEST}a_ref_action_on_a_window_of_a_portal_backend_is_refused_before_anything_is_sent"
        ),
        &[dialog()],
        own_backend_name,
        |scene: &Scene| {
            let deadline = scene.deadline();
            let lease = InteractionLease::guarded(deadline, ()).expect("a lease");
            let mut frame = scene.frame(0, 0);
            frame.set_ancestry(crate::tree::element::ancestry::of_root(&frame));
            let handle = NativeHandle::new(frame);
            refused(
                crate::actions::execute_action(
                    &scene.bus,
                    crate::actions::call::test_caps(),
                    &handle,
                    ActionRequest::headless(Action::Click),
                    &lease,
                )
                .expect_err("a consent dialog takes no input from the agent"),
            );
        },
    );
}

#[test]
fn only_the_process_that_owns_a_portal_backend_name_is_a_consent_surface() {
    drive(
        &format!("{TEST}only_the_process_that_owns_a_portal_backend_name_is_a_consent_surface"),
        &[dialog()],
        own_backend_name,
        |scene: &Scene| {
            let deadline: Deadline = scene.deadline();
            refuse_consent_surface(scene.pid, deadline).expect_err("the backend owner");
            refuse_consent_surface(std::process::id(), deadline)
                .expect("a process that owns no backend name takes input");
        },
    );
}

#[test]
fn a_window_click_on_a_window_of_a_portal_backend_is_refused_before_anything_is_sent() {
    drive(
        &format!(
            "{TEST}a_window_click_on_a_window_of_a_portal_backend_is_refused_before_anything_is_sent"
        ),
        &[dialog()],
        own_backend_name,
        |scene: &Scene| {
            let lease = InteractionLease::guarded(scene.deadline(), ()).expect("a lease");
            let frame = scene.frame(0, 0);
            let window = crate::system::bus::window_id::encode(frame.bus_name(), frame.path())
                .expect("a window id");
            let click = MouseEvent {
                kind: MouseEventKind::Click { count: 1 },
                point: Point { x: 20.0, y: 20.0 },
                button: MouseButton::Left,
                modifiers: Vec::new(),
            };
            refused(
                crate::actions::window_click::click_window(
                    (&scene.bus, crate::actions::call::test_caps()),
                    &window,
                    &click,
                    InteractionPolicy::headless(),
                    &lease,
                )
                .expect_err("a consent dialog takes no window click from the agent"),
            );
        },
    );
}

#[test]
fn a_request_sender_is_the_unique_name_without_the_prefix_and_dots() {
    assert_eq!(super::request_sender(":1.42"), "1_42");
    assert_eq!(super::request_sender(":1.0"), "1_0");
}

#[test]
fn introspection_child_names_reads_the_request_parent() {
    let xml = r#"<node><node name="1_42"/><node name="1_43"/></node>"#;
    assert_eq!(
        super::introspection_child_names(xml),
        vec!["1_42".to_owned(), "1_43".to_owned()]
    );
}

#[test]
fn a_frame_state_that_was_not_read_is_unknown_not_hidden() {
    use crate::tree::Field;
    use crate::tree::test_support::helpers::words;
    use crate::tree::vocabulary::states::{SHOWING, VISIBLE};

    let showing = Field::Present(words(&[SHOWING, VISIBLE]));
    let hidden = Field::Present(words(&[VISIBLE]));
    let unread = Field::Failed("state read failed".to_owned());

    assert_eq!(super::any_frame_showing([&showing]), Some(true));
    assert_eq!(super::any_frame_showing([&hidden]), Some(false));
    assert_eq!(super::any_frame_showing([&unread]), None);
    assert_eq!(super::any_frame_showing([&Field::Absent]), None);
    assert_eq!(super::any_frame_showing([&hidden, &unread]), None);
    assert_eq!(super::any_frame_showing([&unread, &showing]), Some(true));
}
