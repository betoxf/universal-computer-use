use std::sync::Arc;

use agent_desktop_core::ProcessIdentity;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{AtomEnum, PropMode};
use x11rb::wrapper::ConnectionExt;

use super::atspi_seam::{Scene, drive};
use super::scripted_tree::{ScriptedApp, ScriptedNode};
use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};
use crate::system::process::process_facts;
use crate::system::registry::read_registry_for;
use crate::system::window::native_correlation::NativeCorrelation;
use crate::system::window::surface_read::{read_surface, read_surfaces};
use crate::system::window::surface_state::Owner;
use crate::system::x11::X11Read;
use crate::system::x11::seam::Seam;
use crate::tree::vocabulary::states::{ACTIVE, ICONIFIED, SHOWING, VISIBLE};

const APP: &str = "scripted-app";
const FIRST: &str = "Document A";
const SECOND: &str = "Document B";

fn app(second_states: &[u32]) -> ScriptedApp {
    ScriptedApp {
        name: APP.to_owned(),
        frames: vec![
            ScriptedNode::frame(FIRST, &[SHOWING, VISIBLE, ACTIVE]).at((10, 20, 300, 200)),
            ScriptedNode::frame(SECOND, second_states).at((40, 50, 320, 240)),
        ],
    }
}

fn wayland() -> Arc<SessionCapabilities> {
    Arc::new(SessionCapabilities::for_test(
        DesktopTransport::Wayland("/nonexistent/wayland-0".into()),
        None,
    ))
}

fn instance_of(pid: u32) -> String {
    process_facts::read(pid)
        .expect("the process is readable")
        .instance
}

fn nothing(_: &super::atspi_seam::AtspiSeam) -> ((), Vec<(String, String)>) {
    ((), Vec::new())
}

#[test]
fn the_listing_reads_both_scripted_frames_of_one_application() {
    drive(
        "tree::test_support::atspi_seam_tests::the_listing_reads_both_scripted_frames_of_one_application",
        &[app(&[ICONIFIED, VISIBLE])],
        nothing,
        |scene: &Scene| {
            let deadline = scene.deadline();
            let registry = read_registry_for(&scene.bus, Some(scene.pid), deadline).unwrap();
            let read = read_surfaces(
                &scene.bus,
                &wayland(),
                &registry,
                |listed| listed.root.pid() == scene.pid,
                deadline,
            )
            .unwrap();
            let titles: Vec<&str> = read
                .windows
                .iter()
                .map(|window| window.info.title.as_str())
                .collect();
            assert_eq!(titles, [FIRST, SECOND]);
            let [listed] = registry.apps.as_slice() else {
                panic!("one scripted application is registered");
            };
            assert_eq!(listed.registry_name.as_deref(), Some(APP));
            assert!(read.windows.iter().all(|w| w.info.app == listed.name));
            let shown: Vec<_> = read
                .windows
                .iter()
                .map(|w| (w.info.state.visible, w.info.state.minimized, w.active))
                .collect();
            assert_eq!(
                shown,
                [
                    (Some(true), Some(false), true),
                    (Some(false), Some(true), false)
                ]
            );
            assert!(read.windows.iter().all(|w| w.info.pid == scene.pid));
        },
    );
}

#[test]
fn a_frame_read_for_a_replaced_owner_reports_the_owner_replaced() {
    drive(
        "tree::test_support::atspi_seam_tests::a_frame_read_for_a_replaced_owner_reports_the_owner_replaced",
        &[app(&[SHOWING, VISIBLE])],
        nothing,
        |scene: &Scene| {
            let frame = scene.frame(0, 1);
            let current = ProcessIdentity::new(scene.pid, instance_of(scene.pid));
            let earlier = ProcessIdentity::new(scene.pid, "boot:earlier-run");
            let read = |stored: &ProcessIdentity| {
                read_surface(
                    &scene.bus,
                    &wayland(),
                    &frame,
                    Some(stored),
                    scene.deadline(),
                )
                .unwrap()
                .expect("the frame is listed")
            };
            let (window, state) = read(&current);
            assert_eq!(window.info.title, SECOND);
            assert_eq!(state.owner, Owner::Same(current));
            assert_eq!(read(&earlier).1.owner, Owner::Replaced);
        },
    );
}

pub(super) fn publish_client(seam: &Seam, window: u32, title: &str) {
    let name = seam.atom("_NET_WM_NAME");
    let utf8 = seam.atom("UTF8_STRING");
    let list = seam.atom("_NET_CLIENT_LIST");
    let active = seam.atom("_NET_ACTIVE_WINDOW");
    let connection = &seam.connection;
    connection
        .change_property8(PropMode::REPLACE, window, name, utf8, title.as_bytes())
        .unwrap();
    for (property, value) in [(list, window), (active, 0)] {
        connection
            .change_property32(
                PropMode::REPLACE,
                seam.root,
                property,
                AtomEnum::WINDOW,
                &[value],
            )
            .unwrap();
    }
    connection.flush().unwrap();
}

fn correlation_of_first_frame(client_title: &'static str) -> impl FnOnce(&Scene) {
    move |scene: &Scene| {
        let caps = Arc::new(SessionCapabilities::for_test(
            DesktopTransport::X11Native(scene.variable("AD_SEAM_DISPLAY")),
            None,
        ));
        let (_, state) = read_surface(
            &scene.bus,
            &caps,
            &scene.frame(0, 0),
            None,
            scene.deadline(),
        )
        .unwrap()
        .expect("the frame is listed");
        let client: u32 = scene.variable("AD_SEAM_CLIENT").parse().unwrap();
        let expected = if client_title == FIRST {
            X11Read::Ready(NativeCorrelation::UniqueBijection(client))
        } else {
            X11Read::Ready(NativeCorrelation::Incomplete)
        };
        assert_eq!(state.correlation, expected);
    }
}

pub(super) fn with_x11_client(
    title: &'static str,
) -> impl FnOnce(&super::atspi_seam::AtspiSeam) -> (Seam, Vec<(String, String)>) {
    move |_| {
        let mut x11 = Seam::start();
        let window = x11.window(std::process::id());
        x11.become_manager();
        publish_client(&x11, window, title);
        let env = vec![
            ("AD_SEAM_DISPLAY".to_owned(), x11.server.display.clone()),
            ("AD_SEAM_CLIENT".to_owned(), window.to_string()),
        ];
        (x11, env)
    }
}

#[test]
fn a_frame_and_one_x11_client_of_its_process_are_a_unique_bijection() {
    drive(
        "tree::test_support::atspi_seam_tests::a_frame_and_one_x11_client_of_its_process_are_a_unique_bijection",
        &[app(&[SHOWING, VISIBLE])],
        with_x11_client(FIRST),
        correlation_of_first_frame(FIRST),
    );
}

#[test]
fn a_client_with_another_title_is_not_the_frames_bijection() {
    drive(
        "tree::test_support::atspi_seam_tests::a_client_with_another_title_is_not_the_frames_bijection",
        &[app(&[SHOWING, VISIBLE])],
        with_x11_client("Another title"),
        correlation_of_first_frame("Another title"),
    );
}
