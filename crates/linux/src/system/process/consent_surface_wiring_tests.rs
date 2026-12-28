use std::path::PathBuf;
use std::sync::Arc;

use agent_desktop_core::{
    Action, ActionRequest, InteractionPolicy, KeyCombo, MouseButton, MouseEvent, MouseEventKind,
    Point, ProcessIdentity, WindowInfo, WindowState,
};

use super::introspection_has_children;
use super::tests::{BACKEND, dialog, idle_backend, own_backend_name, refused};

struct ActivePortalRequest;

#[zbus::interface(name = "org.freedesktop.impl.portal.Request")]
impl ActivePortalRequest {
    fn close(&self) {}
}

pub(super) fn own_active_portal_request(
    seam: &AtspiSeam,
) -> (zbus::Connection, Vec<(String, String)>) {
    let owner = zbus::block_on(
        zbus::connection::Builder::address(seam.session_address())
            .expect("the session address parses")
            .name(BACKEND)
            .expect("the backend name is valid")
            .serve_at(
                "/org/freedesktop/portal/desktop/request/1_1/tok",
                ActivePortalRequest,
            )
            .expect("active request object")
            .build(),
    )
    .expect("this process owns the portal backend with an active request");
    (owner, Vec::new())
}

struct IdlePortalBackend;

#[zbus::interface(name = "org.freedesktop.impl.portal.RemoteDesktop")]
impl IdlePortalBackend {}

pub(super) fn own_idle_backend_and_store(
    seam: &AtspiSeam,
) -> (zbus::Connection, Vec<(String, String)>) {
    let owner = zbus::block_on(
        zbus::connection::Builder::address(seam.session_address())
            .expect("the session address parses")
            .name(BACKEND)
            .expect("the backend name is valid")
            .name("org.freedesktop.impl.portal.PermissionStore")
            .expect("permission store name is valid")
            .serve_at("/org/freedesktop/portal/desktop", IdlePortalBackend)
            .expect("idle portal object")
            .build(),
    )
    .expect("idle backend and permission store");
    (owner, Vec::new())
}
use super::x11_tests::{consent_window, lease, x11};
use super::{refuse_consent_surface_at, refuse_focused_consent_surface};
use crate::actions::select::select_route::{LivePointer, Pointer};
use crate::input::physical::target_keyboard::press_key_global_steps;
use crate::input::physical::target_world::LiveWorld;
use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};
use crate::system::focus::escape_popup::close_transient_surface;
use crate::system::focus::key_dispatch::{press_key_for_app, press_key_for_window};
use crate::tree::test_support::atspi_seam::{AtspiSeam, Scene, drive};

const TEST: &str = "system::process::consent_surface::wiring_tests::";
const ON_DIALOG: Point = Point { x: 50.0, y: 50.0 };
const BESIDE: Point = Point { x: 400.0, y: 300.0 };
const BACKEND_INSTANCE: &str = "instance";

fn wayland() -> SessionCapabilities {
    SessionCapabilities::for_test(
        DesktopTransport::Wayland(PathBuf::from("/nonexistent/wayland-0")),
        None,
    )
}

fn plain_bus(seam: &AtspiSeam) -> (zbus::Connection, Vec<(String, String)>) {
    let connection = zbus::block_on(
        zbus::connection::Builder::address(seam.session_address())
            .expect("the session address parses")
            .build(),
    )
    .expect("a client connects to the session bus");
    (connection, Vec::new())
}

fn click(point: Point) -> MouseEvent {
    MouseEvent {
        kind: MouseEventKind::Click { count: 1 },
        point,
        button: MouseButton::Left,
        modifiers: Vec::new(),
    }
}

fn not_consent(error: &agent_desktop_core::AdapterError) -> bool {
    error
        .details
        .as_ref()
        .and_then(|details| details.get("kind"))
        .and_then(serde_json::Value::as_str)
        != Some("consent_surface")
}

#[test]
fn wayland_pointer_and_drag_and_global_keys_are_refused_while_a_backend_runs() {
    drive(
        &format!("{TEST}wayland_pointer_and_drag_and_global_keys_are_refused_while_a_backend_runs"),
        &[],
        own_active_portal_request,
        |scene: &Scene| {
            let caps = wayland();
            let interaction = lease(scene);
            refused(
                refuse_consent_surface_at(&caps, &[&ON_DIALOG], scene.deadline())
                    .expect_err("a pointer position on a Wayland backend is refused"),
            );
            refused(
                refuse_focused_consent_surface(&caps, scene.deadline())
                    .expect_err("a targetless Wayland key is refused"),
            );
            let error = crate::input::deliver::mouse_event(&caps, &click(ON_DIALOG), &interaction)
                .expect_err("Wayland pointer input has no route at this layer");
            assert!(not_consent(&error), "{error:?}");
        },
    );
}

#[test]
fn wayland_input_passes_the_consent_check_when_no_backend_runs() {
    drive(
        &format!("{TEST}wayland_input_passes_the_consent_check_when_no_backend_runs"),
        &[],
        plain_bus,
        |scene: &Scene| {
            let caps = wayland();
            refuse_focused_consent_surface(&caps, scene.deadline())
                .expect("no portal backend is owned, so a targetless key is not refused");
            refuse_consent_surface_at(&caps, &[&BESIDE, &ON_DIALOG], scene.deadline())
                .expect("no portal backend is owned, so a pointer position is not refused");
            let error = crate::input::deliver::mouse_event(&caps, &click(ON_DIALOG), &lease(scene))
                .expect_err("Wayland pointer input has no route at this layer");
            assert!(not_consent(&error), "{error:?}");
        },
    );
}

#[test]
fn press_app_and_press_window_on_a_backend_owner_are_refused_before_any_key() {
    drive(
        &format!("{TEST}press_app_and_press_window_on_a_backend_owner_are_refused_before_any_key"),
        &[],
        consent_window,
        |scene: &Scene| {
            let interaction = lease(scene);
            let combo = KeyCombo {
                key: "return".to_owned(),
                modifiers: Vec::new(),
            };
            let process = ProcessIdentity::new(scene.pid, BACKEND_INSTANCE);
            refused(
                press_key_for_app(
                    &scene.bus,
                    process,
                    &combo,
                    InteractionPolicy::headless(),
                    &interaction,
                )
                .expect_err("press --app into a backend owner is refused"),
            );
            let window = WindowInfo {
                id: "w-1".to_owned(),
                title: String::new(),
                app: "dialog".to_owned(),
                pid: scene.pid.into(),
                process_instance: Some(BACKEND_INSTANCE.to_owned()),
                bounds: None,
                state: WindowState::default(),
            };
            refused(
                press_key_for_window(
                    &scene.bus,
                    &window,
                    &combo,
                    InteractionPolicy::headless(),
                    &interaction,
                )
                .expect_err("press --window-id into a backend owner is refused"),
            );
        },
    );
}

#[test]
fn escape_popup_on_a_backend_owner_is_refused_before_the_popup_is_touched() {
    drive(
        &format!("{TEST}escape_popup_on_a_backend_owner_is_refused_before_the_popup_is_touched"),
        &[],
        consent_window,
        |scene: &Scene| {
            let process = ProcessIdentity::new(scene.pid, BACKEND_INSTANCE);
            let caps = Arc::new(x11(scene));
            refused(
                close_transient_surface(
                    (&scene.bus, &caps),
                    &process,
                    None,
                    InteractionPolicy::headless(),
                    &lease(scene),
                )
                .expect_err("an escape that would close a backend's popup is refused"),
            );
        },
    );
}

#[test]
fn a_select_escape_on_a_backend_owner_is_refused_before_any_key() {
    drive(
        &format!("{TEST}a_select_escape_on_a_backend_owner_is_refused_before_any_key"),
        &[],
        own_active_portal_request,
        |scene: &Scene| {
            let interaction = lease(scene);
            let pointer = LivePointer {
                bus: &scene.bus,
                lease: &interaction,
                policy: InteractionPolicy::headed(),
            };
            refused(
                pointer
                    .escape()
                    .expect_err("an escape into a backend owner is refused"),
            );
        },
    );
}

#[test]
fn a_global_press_on_a_backend_owner_is_refused_before_any_key() {
    drive(
        &format!("{TEST}a_global_press_on_a_backend_owner_is_refused_before_any_key"),
        &[],
        own_active_portal_request,
        |scene: &Scene| {
            let interaction = lease(scene);
            let world = LiveWorld::with_caps(&scene.bus, &interaction, Arc::new(wayland()));
            let combo = KeyCombo {
                key: "return".to_owned(),
                modifiers: Vec::new(),
            };
            refused(
                press_key_global_steps(&world, &combo, scene.deadline())
                    .expect_err("a global press into a backend owner is refused"),
            );
        },
    );
}

#[test]
fn shell_control_click_on_a_backend_owner_is_refused_before_the_click() {
    drive(
        &format!("{TEST}shell_control_click_on_a_backend_owner_is_refused_before_the_click"),
        &[dialog()],
        own_backend_name,
        |scene: &Scene| {
            let frame = scene.frame(0, 0);
            let request = ActionRequest::headless(Action::Click);
            let outcome =
                crate::system::shell::open::deliver(&scene.bus, &frame, &request, &lease(scene))
                    .expect("a click is a shell pointer action");
            refused(outcome.expect_err("a shell click into a backend owner is refused"));
        },
    );
}

#[test]
fn a_wayland_desktop_with_a_live_xwayland_still_refuses_a_portal_backend() {
    drive(
        &format!("{TEST}a_wayland_desktop_with_a_live_xwayland_still_refuses_a_portal_backend"),
        &[],
        own_active_portal_request,
        |scene: &Scene| {
            let display = scene.variable("DISPLAY");
            let caps = SessionCapabilities::for_test(
                DesktopTransport::Wayland(PathBuf::from("/nonexistent/wayland-0")),
                Some(display.as_str()),
            );
            refused(
                refuse_consent_surface_at(&caps, &[&ON_DIALOG], scene.deadline())
                    .expect_err("Xwayland's client list never stands in for a portal backend"),
            );
            refused(
                refuse_focused_consent_surface(&caps, scene.deadline())
                    .expect_err("a targetless key stays refused over a portal backend"),
            );
        },
    );
}

#[test]
fn idle_portal_backend_and_permission_store_do_not_block_wayland_input() {
    assert!(!introspection_has_children("<node/>"));
    assert!(!introspection_has_children("<node>\n</node>"));
    assert!(!introspection_has_children(
        "<node name=\"/org/freedesktop/portal/desktop/request\">\n</node>"
    ));
    assert!(introspection_has_children(
        "<node name=\"/org/freedesktop/portal/desktop/request\"><node name=\"1_42\"/></node>"
    ));
    drive(
        &format!("{TEST}idle_portal_backend_and_permission_store_do_not_block_wayland_input"),
        &[],
        own_idle_backend_and_store,
        |scene: &Scene| {
            let caps = wayland();
            refuse_focused_consent_surface(&caps, scene.deadline())
                .expect("idle backend and PermissionStore allow Wayland keyboard input");
            refuse_consent_surface_at(&caps, &[&ON_DIALOG], scene.deadline())
                .expect("idle backend and PermissionStore allow Wayland pointer input");
        },
    );
}

#[test]
fn wayland_input_is_refused_while_a_registered_backend_has_a_pending_request() {
    drive(
        &format!("{TEST}wayland_input_is_refused_while_a_registered_backend_has_a_pending_request"),
        &[idle_backend()],
        own_active_portal_request,
        |scene: &Scene| {
            let caps = wayland();
            refused(
                refuse_focused_consent_surface(&caps, scene.deadline())
                    .expect_err("a hidden backend frame does not rule out shell consent"),
            );
            refused(
                refuse_consent_surface_at(&caps, &[&ON_DIALOG, &BESIDE], scene.deadline())
                    .expect_err("pending backend consent blocks pointer and drag input"),
            );
        },
    );
}
