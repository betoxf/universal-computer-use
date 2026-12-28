use std::process::Command;

use serde_json::Value;

use crate::system::x11::capture::xwd_oracle::xwd_pixel;
use x11rb::connection::Connection;
use x11rb::protocol::shape::{ConnectionExt as _, SK};
use x11rb::protocol::xproto::*;
use x11rb::rust_connection::RustConnection;

fn cli(args: &[&str]) -> Value {
    let binary = std::env::var_os("AGENT_DESKTOP_TEST_BINARY").expect("candidate CLI");
    let output = Command::new(binary)
        .args(args)
        .env_remove("AGENT_DESKTOP_SESSION")
        .env_remove("AGENT_DESKTOP_AGENT_ID")
        .output()
        .expect("CLI process exits");
    let answer: Value = serde_json::from_slice(&output.stdout).expect("JSON envelope");
    assert!(output.status.success(), "{answer}");
    assert_eq!(answer["ok"], true, "{answer}");
    answer["data"].clone()
}

fn owned(connection: &RustConnection, root: Window, session: &str) -> Vec<Window> {
    let owner = connection
        .intern_atom(false, b"_AGENT_DESKTOP_CURSOR_OWNER")
        .unwrap()
        .reply()
        .unwrap()
        .atom;
    connection
        .query_tree(root)
        .unwrap()
        .reply()
        .unwrap()
        .children
        .into_iter()
        .filter(|window| {
            connection
                .get_property(false, *window, owner, AtomEnum::STRING, 0, 1024)
                .unwrap()
                .reply()
                .ok()
                .and_then(|property| {
                    serde_json::from_slice::<(String, Option<String>)>(&property.value).ok()
                })
                .is_some_and(|(id, _)| id == session)
        })
        .collect()
}

#[test]
#[ignore = "private headless Wayland and AGENT_DESKTOP_TEST_BINARY pointing to the candidate CLI"]
fn live_wayland_cursor_cli_reports_unrendered_without_x11_fallback() {
    std::env::var("AGENT_DESKTOP_PRIVATE_SESSION").expect("private desktop");
    assert!(!std::env::var("WAYLAND_DISPLAY").unwrap().is_empty());
    let (oracle, index) = x11rb::connect(None).expect("private X11 fallback oracle");
    let root = oracle.setup().roots[index].root;
    let started = cli(&["session", "start", "--no-trace"]);
    assert_eq!(started["rendered"], false, "{started}");
    let session = started["session_id"].as_str().expect("session id");
    assert!(owned(&oracle, root, session).is_empty());
    let enabled = cli(&["--session", session, "cursor-overlay", "enable"]);
    assert_eq!(enabled["rendered"], false, "{enabled}");
    assert!(owned(&oracle, root, session).is_empty());
    cli(&["--session", session, "cursor-overlay", "disable"]);
    cli(&["session", "end", session]);
    assert!(owned(&oracle, root, session).is_empty());
}

fn renderers() -> Vec<u32> {
    let uid = rustix::process::getuid().as_raw();
    std::fs::read_dir("/proc")
        .unwrap()
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let pid: u32 = entry.file_name().to_str()?.parse().ok()?;
            let owned = std::os::unix::fs::MetadataExt::uid(&entry.metadata().ok()?) == uid;
            let command = std::fs::read(entry.path().join("cmdline")).ok()?;
            let argument = command.split(|byte| *byte == 0).nth(1)?;
            (owned && argument == b"--cursor-overlay-child").then_some(pid)
        })
        .collect()
}

fn until<T>(what: &str, mut probe: impl FnMut() -> Option<T>) -> T {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        if let Some(found) = probe() {
            return found;
        }
        assert!(std::time::Instant::now() < deadline, "timed out: {what}");
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
}

#[test]
#[ignore = "private X11 desktop and AGENT_DESKTOP_TEST_BINARY pointing to the candidate CLI"]
fn live_x11_renderer_draws_once_dies_clean_and_restarts() {
    let dir = std::env::var("AGENT_DESKTOP_PRIVATE_SESSION").expect("private desktop");
    let (oracle, index) = x11rb::connect(None).expect("private X11 oracle");
    let root = oracle.setup().roots[index].root;
    let started = cli(&["session", "start", "--no-trace"]);
    let session = started["session_id"].as_str().expect("session id");
    cli(&[
        "--session",
        session,
        "cursor-overlay",
        "enable",
        "--fill",
        "#FFFFFF",
    ]);
    let window = until("the cursor window", || {
        owned(&oracle, root, session).first().copied()
    });
    let attributes = oracle
        .get_window_attributes(window)
        .unwrap()
        .reply()
        .unwrap();
    assert!(attributes.override_redirect);
    assert_eq!(attributes.map_state, MapState::VIEWABLE);
    assert_eq!(
        oracle.get_geometry(window).unwrap().reply().unwrap().depth,
        32
    );
    assert!(
        oracle
            .shape_get_rectangles(window, SK::INPUT)
            .unwrap()
            .reply()
            .unwrap()
            .rectangles
            .is_empty(),
        "the cursor must not intercept input"
    );
    assert_eq!(xwd_pixel(window, 3, 10, &dir), [255, 255, 255]);
    cli(&["--session", session, "cursor-overlay", "enable"]);
    let first = renderers();
    assert_eq!(first.len(), 1, "one renderer serves the display: {first:?}");
    assert_eq!(owned(&oracle, root, session).len(), 1);

    assert_eq!(unsafe { libc::kill(first[0] as i32, libc::SIGKILL) }, 0);
    until("the killed renderer's windows to go", || {
        owned(&oracle, root, session).is_empty().then_some(())
    });

    cli(&["--session", session, "cursor-overlay", "enable"]);
    let second = renderers();
    assert_eq!(second.len(), 1, "the next draw restarts one renderer");
    assert_ne!(second, first);
    assert_eq!(owned(&oracle, root, session).len(), 1);

    cli(&["session", "end", session]);
    until("the session's windows to go", || {
        owned(&oracle, root, session).is_empty().then_some(())
    });
}
