use std::os::unix::net::{UnixListener, UnixStream};
use std::process::Command;
use std::time::{Duration, Instant};

use agent_desktop_core::CursorOverlayControl;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, MapState};

use super::super::endpoint::{Endpoint, hold_request, read_line, release_request, write_line};
use super::super::stage::{Stage, mapped};
use super::*;
use crate::system::overlay::cursor_overlay::connect;
use crate::system::x11::seam::Seam;

const CHILD: &str = "AD_HOLD_CHILD_SOCKET";
const PREFIX: &str = "system::overlay::renderer::serve::hold_tests::";

fn overlay_states(display: &str) -> Vec<bool> {
    let (connection, index) = connect(display).expect("a connection");
    let root = connection.setup().roots[index].root;
    let owner = connection
        .intern_atom(false, b"_AGENT_DESKTOP_CURSOR_OWNER")
        .expect("sent")
        .reply()
        .expect("interned")
        .atom;
    connection
        .query_tree(root)
        .expect("sent")
        .reply()
        .expect("a tree")
        .children
        .into_iter()
        .filter(|window| {
            connection
                .get_property(false, *window, owner, AtomEnum::STRING, 0, 64)
                .ok()
                .and_then(|cookie| cookie.reply().ok())
                .is_some_and(|property| !property.value.is_empty())
        })
        .map(|window| {
            connection
                .get_window_attributes(window)
                .expect("sent")
                .reply()
                .expect("attributes")
                .map_state
                == MapState::VIEWABLE
        })
        .collect()
}

fn eventually(display: &str, within: Duration, wanted: bool) -> Option<Duration> {
    let started = Instant::now();
    while started.elapsed() < within {
        let states = overlay_states(display);
        if !states.is_empty() && states.iter().all(|shown| *shown == wanted) {
            return Some(started.elapsed());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    None
}

fn drawn_stage(display: &str, session: &str) -> Stage {
    let mut stage = Stage::open(display).expect("a stage");
    stage
        .apply(&CursorOverlayControl::enable(
            session.into(),
            Default::default(),
        ))
        .expect("drawn");
    stage
}

#[test]
fn a_window_is_mapped_only_when_its_agent_is_shown_and_no_hold_is_live() {
    assert!(mapped(true, false));
    assert!(!mapped(true, true));
    assert!(!mapped(false, false));
    assert!(!mapped(false, true));
}

#[test]
fn the_loop_sleeps_no_longer_than_the_end_of_a_hold() {
    let now = Instant::now();
    let watch = now + Duration::from_millis(1_500);
    assert_eq!(poll_timeout(now, watch, None), Duration::from_millis(1_500));
    let soon = now + Duration::from_millis(200);
    assert_eq!(
        poll_timeout(now, watch, Some(soon)),
        Duration::from_millis(200)
    );
    let late = now + Duration::from_secs(9);
    assert_eq!(
        poll_timeout(now, watch, Some(late)),
        Duration::from_millis(1_500)
    );
    assert_eq!(poll_timeout(now, watch, Some(now)), Duration::ZERO);
}

#[test]
fn a_hold_unmaps_the_windows_and_a_release_or_the_bound_maps_them_again() {
    let seam = Seam::start();
    let display = seam.server.display.clone();
    let mut stage = drawn_stage(&display, "hold-a");
    assert_eq!(overlay_states(&display), [true]);
    let now = Instant::now();
    stage.hold(Duration::from_millis(500), now).expect("held");
    assert_eq!(overlay_states(&display), [false]);
    stage.release().expect("released");
    assert_eq!(overlay_states(&display), [true]);
    stage.hold(Duration::from_millis(500), now).expect("held");
    assert!(
        !stage
            .expire(now + Duration::from_millis(100))
            .expect("early")
    );
    assert_eq!(overlay_states(&display), [false]);
    assert!(
        stage
            .expire(now + Duration::from_millis(500))
            .expect("expired")
    );
    assert_eq!(overlay_states(&display), [true]);
}

#[test]
fn a_hold_never_maps_an_agent_a_user_hid_and_a_draw_during_it_stays_unmapped() {
    let seam = Seam::start();
    let display = seam.server.display.clone();
    let mut stage = drawn_stage(&display, "hold-b");
    stage
        .apply(&CursorOverlayControl::hide("hold-b".into()))
        .expect("hidden by the user");
    assert_eq!(overlay_states(&display), [false]);
    let now = Instant::now();
    stage.hold(Duration::from_millis(300), now).expect("held");
    stage.release().expect("released");
    assert_eq!(
        overlay_states(&display),
        [false],
        "a hold does not show a hidden agent"
    );
    stage
        .apply(&CursorOverlayControl::show("hold-b".into()))
        .expect("shown");
    assert_eq!(overlay_states(&display), [true]);
    stage.hold(Duration::from_millis(300), now).expect("held");
    stage
        .apply(&CursorOverlayControl::enable(
            "hold-b".into(),
            Default::default(),
        ))
        .expect("drawn during the hold");
    assert_eq!(overlay_states(&display), [false]);
    stage
        .expire(now + Duration::from_millis(300))
        .expect("expired");
    assert_eq!(overlay_states(&display), [true]);
}

fn serve_on(display: &str, session: &str) -> std::path::PathBuf {
    let directory =
        crate::system::test_support::scratch_dir::ScratchDir::new("ad-hold").into_path();
    std::fs::create_dir_all(&directory).expect("a directory");
    let endpoint = Endpoint {
        socket: directory.join("r.sock"),
        lock: directory.join("r.lock"),
    };
    let listener = UnixListener::bind(&endpoint.socket).expect("a listener");
    listener.set_nonblocking(true).expect("nonblocking");
    let stage = drawn_stage(display, session);
    let socket = endpoint.socket.clone();
    std::thread::spawn(move || {
        let _ = Server::new(stage, listener, endpoint).run();
    });
    socket
}

#[test]
fn a_capture_client_killed_after_the_hold_leaves_the_overlay_visible_again_at_the_bound() {
    if let Some(socket) = std::env::var_os(CHILD) {
        let stream = UnixStream::connect(socket).expect("the renderer answers");
        write_line(&stream, &hold_request(Duration::from_millis(400))).expect("sent");
        let reply = read_line(&stream, Duration::from_secs(2)).expect("a reply");
        assert_eq!(reply["ok"], true);
        let _ = Command::new("kill")
            .args(["-9", &std::process::id().to_string()])
            .status();
        std::thread::sleep(Duration::from_secs(5));
        return;
    }
    let seam = Seam::start();
    let display = seam.server.display.clone();
    let socket = serve_on(&display, "hold-kill");
    assert_eq!(
        eventually(&display, Duration::from_secs(2), true).map(|_| ()),
        Some(())
    );
    let test = format!(
        "{PREFIX}a_capture_client_killed_after_the_hold_leaves_the_overlay_visible_again_at_the_bound"
    );
    let started = Instant::now();
    let status = Command::new(std::env::current_exe().expect("the test binary"))
        .args(["--exact", &test, "--nocapture", "--test-threads=1"])
        .env(CHILD, &socket)
        .status()
        .expect("the client starts");
    assert!(!status.success(), "the client was killed");
    assert_eq!(overlay_states(&display), [false], "the hold took effect");
    let back = eventually(&display, Duration::from_secs(3), true).expect("the overlay returns");
    assert!(
        started.elapsed() <= Duration::from_millis(400) + Duration::from_millis(1_500) + back,
        "returned within the bound and one poll"
    );
    assert!(back < Duration::from_millis(1_500), "{back:?}");
}

#[test]
fn a_release_over_the_wire_ends_the_hold_before_the_bound() {
    let seam = Seam::start();
    let display = seam.server.display.clone();
    let socket = serve_on(&display, "hold-release");
    let ask = |request: &serde_json::Value| {
        let stream = UnixStream::connect(&socket).expect("a connection");
        write_line(&stream, request).expect("sent");
        read_line(&stream, Duration::from_secs(2)).expect("a reply")
    };
    assert_eq!(ask(&hold_request(Duration::from_secs(8)))["ok"], true);
    assert_eq!(overlay_states(&display), [false]);
    assert_eq!(ask(&release_request())["ok"], true);
    assert_eq!(overlay_states(&display), [true]);
}
