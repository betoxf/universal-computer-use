use std::process::{Child, Command};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::time::Duration;

use agent_desktop_core::{ErrorCode, WindowInfo};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{AtomEnum, ConfigureWindowAux, ConnectionExt, PropMode};
use x11rb::wrapper::ConnectionExt as WrapperExt;

use super::*;
use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};
use crate::system::process::process_facts;
use crate::system::window::surface_read::read_surface;
use crate::system::x11::seam::Seam;
use crate::tree::test_support::atspi_seam::{AtspiSeam, Scene, drive};
use crate::tree::test_support::helpers::deadline;
use crate::tree::test_support::scripted_tree::{ScriptedApp, ScriptedNode};
use crate::tree::vocabulary::states::{SHOWING, VISIBLE};

const PREFIX: &str = "system::capture::window::seam_tests::";
const TITLE: &str = "Capture target";
const DISPLAY: &str = "AD_CAPTURE_DISPLAY";
const STOPPED_PID: &str = "AD_CAPTURE_STOPPED_PID";

#[derive(Clone, Copy, Default)]
struct Spec {
    shadow: Option<[u32; 4]>,
    cover: bool,
    movable: bool,
    offscreen: bool,
}

fn app(at: (i32, i32, i32, i32)) -> ScriptedApp {
    ScriptedApp {
        name: "capture-app".to_owned(),
        frames: vec![ScriptedNode::frame(TITLE, &[SHOWING, VISIBLE]).at(at)],
    }
}

fn publish(seam: &Seam, window: u32) {
    let connection = &seam.connection;
    connection
        .change_property8(
            PropMode::REPLACE,
            window,
            seam.atom("_NET_WM_NAME"),
            seam.atom("UTF8_STRING"),
            TITLE.as_bytes(),
        )
        .expect("title");
    for (property, value) in [
        ("_NET_CLIENT_LIST", window),
        ("_NET_CLIENT_LIST_STACKING", window),
        ("_NET_ACTIVE_WINDOW", 0),
    ] {
        connection
            .change_property32(
                PropMode::REPLACE,
                seam.root,
                seam.atom(property),
                AtomEnum::WINDOW,
                &[value],
            )
            .expect("root property");
    }
}

fn configure(seam: &Seam, window: u32, aux: &ConfigureWindowAux) {
    seam.connection.configure_window(window, aux).expect("sent");
    seam.connection
        .get_input_focus()
        .expect("sent")
        .reply()
        .expect("synced");
}

struct Held {
    seam: Seam,
    stopped: Option<Child>,
    expect_quiet: bool,
}

impl Drop for Held {
    fn drop(&mut self) {
        if let Some(child) = self.stopped.as_mut() {
            let _ = Command::new("kill")
                .args(["-CONT", &child.id().to_string()])
                .status();
            let _ = child.kill();
            let _ = child.wait();
        }
        if self.expect_quiet && !std::thread::panicking() {
            assert!(
                self.seam.next_message(Duration::from_millis(300)).is_none(),
                "a capture sent the window manager a request"
            );
        }
    }
}

fn world(spec: Spec) -> impl FnOnce(&AtspiSeam) -> (Held, Vec<(String, String)>) {
    move |_| {
        let mut seam = Seam::start();
        let client = seam.window(std::process::id());
        if let Some(shadow) = spec.shadow {
            seam.connection
                .change_property32(
                    PropMode::REPLACE,
                    client,
                    seam.atom("_GTK_FRAME_EXTENTS"),
                    AtomEnum::CARDINAL,
                    &shadow,
                )
                .expect("shadow");
        }
        if spec.offscreen {
            configure(&seam, client, &ConfigureWindowAux::new().x(-100));
        }
        publish(&seam, client);
        if spec.movable {
            seam.declare_manager();
        } else {
            seam.become_manager();
        }
        if spec.cover {
            let cover = seam.connection.generate_id().expect("id");
            seam.connection
                .create_window(
                    0,
                    cover,
                    seam.root,
                    20,
                    20,
                    100,
                    80,
                    0,
                    x11rb::protocol::xproto::WindowClass::INPUT_OUTPUT,
                    0,
                    &x11rb::protocol::xproto::CreateWindowAux::new()
                        .override_redirect(1)
                        .background_pixel(0x00_ff_ff_ff),
                )
                .expect("cover");
            seam.connection.map_window(cover).expect("mapped");
            seam.connection.flush().expect("flushed");
        }
        let env = vec![
            (DISPLAY.to_owned(), seam.server.display.clone()),
            ("AD_CAPTURE_CLIENT".to_owned(), client.to_string()),
        ];
        (
            Held {
                seam,
                stopped: None,
                expect_quiet: spec.cover,
            },
            env,
        )
    }
}

fn caps_of(scene: &Scene) -> Arc<SessionCapabilities> {
    Arc::new(SessionCapabilities::for_test(
        DesktopTransport::X11Native(scene.variable(DISPLAY)),
        None,
    ))
}

fn listed(scene: &Scene, caps: &Arc<SessionCapabilities>) -> WindowInfo {
    read_surface(&scene.bus, caps, &scene.frame(0, 0), None, deadline(10_000))
        .expect("a read")
        .expect("the frame is listed")
        .0
        .info
}

fn run(
    test: &str,
    spec: Spec,
    at: (i32, i32, i32, i32),
    check: impl FnOnce(&Scene, &Capturer, &WindowInfo),
) {
    drive(
        &format!("{PREFIX}{test}"),
        &[app(at)],
        world(spec),
        |scene| {
            let caps = caps_of(scene);
            let window = listed(scene, &caps);
            let cx = Capturer::new(&caps, &scene.bus);
            check(scene, &cx, &window);
        },
    );
}

#[test]
fn a_window_that_stays_put_is_captured_from_the_real_display() {
    run(
        "a_window_that_stays_put_is_captured_from_the_real_display",
        Spec::default(),
        (0, 0, 200, 150),
        |_, cx, window| {
            let image = capture(cx, window, false, deadline(10_000)).expect("captured");
            assert_eq!((image.width, image.height), (200, 150));
        },
    );
}

#[test]
fn a_client_side_shadow_is_cropped_from_the_captured_client_area() {
    run(
        "a_client_side_shadow_is_cropped_from_the_captured_client_area",
        Spec {
            shadow: Some([14, 14, 10, 24]),
            ..Spec::default()
        },
        (14, 10, 172, 116),
        |_, cx, window| {
            let image = capture(cx, window, false, deadline(10_000)).expect("captured");
            assert_eq!((image.width, image.height), (172, 116));
        },
    );
}

#[test]
fn a_target_that_moves_between_the_two_reads_is_refused_not_returned() {
    run(
        "a_target_that_moves_between_the_two_reads_is_refused_not_returned",
        Spec {
            movable: true,
            ..Spec::default()
        },
        (0, 0, 200, 150),
        |scene, cx, window| {
            let client: u32 = scene.variable("AD_CAPTURE_CLIENT").parse().expect("an id");
            let stop = Arc::new(AtomicBool::new(false));
            let step = Arc::new(AtomicI32::new(0));
            let mover = {
                let (stop, step) = (Arc::clone(&stop), Arc::clone(&step));
                let display = scene.variable(DISPLAY);
                std::thread::spawn(move || {
                    let (connection, _) =
                        crate::system::x11::connect(&display).expect("a mover connection");
                    while !stop.load(Ordering::SeqCst) {
                        let x = step.fetch_add(1, Ordering::SeqCst) + 1;
                        let _ =
                            connection.configure_window(client, &ConfigureWindowAux::new().x(x));
                        let _ = connection.flush();
                        std::thread::sleep(Duration::from_millis(1));
                    }
                })
            };
            std::thread::sleep(Duration::from_millis(30));
            let outcome = capture(cx, window, false, deadline(10_000));
            stop.store(true, Ordering::SeqCst);
            mover.join().expect("the mover stops");
            let error = outcome.expect_err("moved");
            assert_eq!(error.code, ErrorCode::StaleRef);
        },
    );
}

#[test]
fn a_covered_window_with_no_paint_evidence_is_refused_and_no_activation_is_sent() {
    run(
        "a_covered_window_with_no_paint_evidence_is_refused_and_no_activation_is_sent",
        Spec {
            cover: true,
            ..Spec::default()
        },
        (0, 0, 200, 150),
        |_, cx, window| {
            let error = capture(cx, window, false, deadline(10_000)).expect_err("covered");
            assert_eq!(error.code, ErrorCode::ActionFailed);
            assert_eq!(
                error.details.as_ref().expect("details")["reason"],
                "covered"
            );
            assert_eq!(
                error.disposition,
                agent_desktop_core::DeliverySemantics::not_delivered()
            );
        },
    );
}

#[test]
fn a_viewable_window_partly_off_the_screen_is_off_screen_not_minimised() {
    run(
        "a_viewable_window_partly_off_the_screen_is_off_screen_not_minimised",
        Spec {
            offscreen: true,
            ..Spec::default()
        },
        (-100, 0, 200, 150),
        |_, cx, window| {
            let error = capture(cx, window, false, deadline(10_000)).expect_err("off screen");
            assert_eq!(error.code, ErrorCode::ActionFailed);
            assert_eq!(
                error.details.as_ref().expect("details")["reason"],
                "off_screen"
            );
        },
    );
}

#[test]
fn an_unmapped_window_is_refused_with_a_restore_hint() {
    drive(
        &format!("{PREFIX}an_unmapped_window_is_refused_with_a_restore_hint"),
        &[app((0, 0, 200, 150))],
        |atspi| {
            let (held, env) = world(Spec::default())(atspi);
            let client: u32 = env[1].1.parse().expect("an id");
            held.seam.connection.unmap_window(client).expect("unmapped");
            held.seam.connection.flush().expect("flushed");
            (held, env)
        },
        |scene| {
            let caps = caps_of(scene);
            let window = listed(scene, &caps);
            let cx = Capturer::new(&caps, &scene.bus);
            let error = capture(&cx, &window, false, deadline(10_000)).expect_err("unmapped");
            assert_eq!(error.code, ErrorCode::InvalidArgs, "{error:?}");
            assert!(error.suggestion.is_some());
        },
    );
}

#[test]
fn a_stopped_process_is_app_unresponsive_before_any_display_call() {
    drive(
        &format!("{PREFIX}a_stopped_process_is_app_unresponsive_before_any_display_call"),
        &[],
        |atspi| {
            let (mut held, mut env) = world(Spec::default())(atspi);
            let child = Command::new("sleep")
                .arg("30")
                .spawn()
                .expect("sleep starts");
            Command::new("kill")
                .args(["-STOP", &child.id().to_string()])
                .status()
                .expect("stopped");
            let waited = std::time::Instant::now();
            while !std::fs::read_to_string(format!("/proc/{}/stat", child.id())).is_ok_and(|stat| {
                stat.rsplit(") ")
                    .next()
                    .is_some_and(|rest| rest.starts_with('T'))
            }) {
                assert!(
                    waited.elapsed() < std::time::Duration::from_secs(60),
                    "the child never stopped"
                );
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            env.push((STOPPED_PID.to_owned(), child.id().to_string()));
            held.stopped = Some(child);
            (held, env)
        },
        |scene| {
            let pid: u32 = scene.variable(STOPPED_PID).parse().expect("a pid");
            let facts = process_facts::read(pid).expect("readable");
            let mut window = WindowInfo {
                id: "w1".to_owned(),
                title: TITLE.to_owned(),
                app: "sleeper".to_owned(),
                pid: agent_desktop_core::ProcessId::new(pid),
                process_instance: Some(facts.instance),
                bounds: None,
                state: agent_desktop_core::WindowState::default(),
            };
            window.app = "sleeper".to_owned();
            let caps = Arc::new(SessionCapabilities::for_test(
                DesktopTransport::X11Native("127.0.0.1:59".to_owned()),
                None,
            ));
            let cx = Capturer::new(&caps, &scene.bus);
            let error = capture(&cx, &window, false, deadline(60_000)).expect_err("stopped");
            assert_eq!(error.code, ErrorCode::AppUnresponsive);
            assert!(error.message.contains("sleeper"), "{}", error.message);
        },
    );
}
