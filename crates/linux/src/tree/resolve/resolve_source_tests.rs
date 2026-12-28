use std::os::unix::net::UnixListener;
use std::time::{Duration, Instant};

use super::*;

const CHILD: &str = "AD_RESOLVE_DISPLAY_CHILD";
const DEAD_BUS: &str = "unix:path=/nonexistent-ad-resolve-bus";
const SILENT_DISPLAY: &str = ":97";
const SILENT_SOCKET: &str = "/tmp/.X11-unix/X97";

fn in_child(filter: &str, prepare: impl FnOnce(&mut std::process::Command)) {
    let mut command = std::process::Command::new(std::env::current_exe().expect("test binary"));
    command
        .args(["--exact", filter, "--nocapture"])
        .env(CHILD, "1")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env("DBUS_SESSION_BUS_ADDRESS", DEAD_BUS);
    prepare(&mut command);
    let output = command.output().expect("isolated environment");
    assert!(output.status.success(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("1 passed; 0 failed"),
        "{filter} must execute exactly one test: {output:?}"
    );
}

fn names_a_display_cause(error: &AdapterError) -> bool {
    error
        .details
        .as_ref()
        .is_some_and(|details| details.get("display_unavailable").is_some())
}

#[test]
fn resolution_opens_with_no_display_and_blames_no_display() {
    const FILTER: &str = "tree::resolve::resolve_source::tests::resolution_opens_with_no_display_and_blames_no_display";
    if std::env::var_os(CHILD).is_some() {
        let bus = SharedBus::default();
        if let Err(error) = BusSource::open(&bus, Deadline::after(1_000).expect("deadline")) {
            assert!(!names_a_display_cause(&error), "{error:?}");
        }
        return;
    }
    in_child(FILTER, |_| {});
}

#[test]
fn a_silent_x_display_is_never_asked_during_resolution() {
    const FILTER: &str =
        "tree::resolve::resolve_source::tests::a_silent_x_display_is_never_asked_during_resolution";
    if std::env::var_os(CHILD).is_some() {
        std::fs::create_dir_all("/tmp/.X11-unix").expect("socket directory");
        let _ = std::fs::remove_file(SILENT_SOCKET);
        let listener = UnixListener::bind(SILENT_SOCKET).expect("a silent X server");
        listener.set_nonblocking(true).expect("non-blocking accept");
        let bus = SharedBus::default();
        let started = Instant::now();
        let outcome = BusSource::open(&bus, Deadline::after(1_000).expect("deadline"));
        let elapsed = started.elapsed();
        if let Err(error) = &outcome {
            assert!(!names_a_display_cause(error), "{error:?}");
        }
        assert!(elapsed < Duration::from_millis(1_500), "{elapsed:?}");
        let asked = listener.accept().is_ok();
        let _ = std::fs::remove_file(SILENT_SOCKET);
        assert!(!asked, "resolution sent a request to the display");
        return;
    }
    in_child(FILTER, |command| {
        command.env("DISPLAY", SILENT_DISPLAY);
    });
}
