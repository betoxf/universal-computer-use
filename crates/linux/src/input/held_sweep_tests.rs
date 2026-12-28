use std::process::Command;
use std::sync::{Arc, mpsc::channel};
use std::time::Duration;

use super::{start_sweep, sweep_with};
use crate::input::x11::worker_slot::WorkerSlot;
use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};
use crate::system::interaction::interaction_lease;
use agent_desktop_core::Deadline;

fn deadline(ms: u64) -> Deadline {
    Deadline::detached_after(ms).expect("deadline")
}

#[test]
fn a_timed_out_sweep_keeps_its_slot_until_cleanup_finishes() {
    let slot = Arc::new(WorkerSlot::default());
    let (started, ready) = channel();
    let (finish, wait) = channel();
    let pending = start_sweep(deadline(5_000), Arc::clone(&slot), move || {
        started.send(()).unwrap();
        wait.recv().unwrap();
    })
    .unwrap();
    ready.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(pending.finish(deadline(0)).is_none());
    let blocked = slot.claim(deadline(0)).is_err();
    finish.send(()).unwrap();
    let _next = slot.claim(deadline(5_000)).expect("cleanup freed the slot");
    assert!(
        blocked,
        "the caller timeout must not free the worker's slot"
    );
}

#[test]
fn sweep_lease_contender() {
    let Ok(blocked) = std::env::var("AD_SWEEP_CONTENDER") else {
        return;
    };
    let result = interaction_lease::acquire(deadline(if blocked == "yes" { 100 } else { 5_000 }));
    assert_eq!(result.is_err(), blocked == "yes");
}

fn contender(blocked: bool) -> bool {
    const FILTER: &str = "input::held_sweep::tests::sweep_lease_contender";
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", FILTER, "--nocapture"])
        .env("AD_SWEEP_CONTENDER", if blocked { "yes" } else { "no" })
        .output()
        .unwrap();
    output.status.success()
        && String::from_utf8_lossy(&output.stdout).contains("1 passed; 0 failed")
}

#[test]
fn a_timed_out_sweep_orders_other_processes_after_cleanup() {
    let (started, ready) = channel();
    let (finish, wait) = channel();
    let pending = start_sweep(deadline(5_000), Arc::default(), move || {
        started.send(()).unwrap();
        wait.recv().unwrap();
    })
    .unwrap();
    ready.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(pending.finish(deadline(0)).is_none());
    let blocked = contender(true);
    finish.send(()).unwrap();
    assert!(contender(false), "the next process must run after cleanup");
    assert!(blocked, "another process must not overlap cleanup");
}

const AE9_CHILD: &str = "AD_SWEEP_AE9_CHILD";
const AE9_KEY: u8 = 38;

fn ae9_tap() -> crate::input::plan::Plan {
    crate::input::plan::Plan {
        steps: [true, false]
            .map(|down| crate::input::step::Step::Key { code: 39, down })
            .to_vec(),
        release_origin: None,
        receiver: None,
    }
}

fn ae9_next_command() {
    use crate::input::x11::session::{CallEnv, run_journaled};
    use crate::input::x11::xtest_sink::XtestSink;

    super::sweep(deadline(10_000));
    let display = std::env::var("DISPLAY").expect("a display");
    let delivery = run_journaled(
        move || XtestSink::connect(&display, deadline(10_000), Duration::from_secs(30)),
        vec![ae9_tap()],
        &mut || Ok(()),
        CallEnv {
            deadline: deadline(10_000),
            journal_root: crate::input::held_scope::runtime_root(),
            slot: Arc::default(),
            release_on_signal: false,
            lease: None,
        },
    )
    .expect("the input after the sweep");
    assert!(
        delivery.emergency_release_posted,
        "the input reports the release the read-only sweep posted before it"
    );
}

#[test]
fn a_release_the_read_only_sweep_posted_is_reported_by_the_next_input_of_the_command() {
    use crate::input::held_journal::HeldJournal;
    use crate::input::held_scope::HeldInput;
    use crate::input::x11::xtest_sink::XtestSink;
    use crate::system::x11::seam::Seam;

    if std::env::var_os(AE9_CHILD).is_some() {
        ae9_next_command();
        return;
    }
    let seam = Seam::start();
    let runtime =
        crate::system::test_support::scratch_dir::ScratchDir::new("ad-sweep-ae9").into_path();
    let mut sink = XtestSink::connect(
        &seam.server.display,
        deadline(10_000),
        Duration::from_secs(30),
    )
    .expect("an XTEST sink");
    let scope = sink.scope().expect("a scope");
    sink.key(AE9_KEY, true).expect("key down");
    sink.round_trip().expect("flushed");
    HeldJournal::at(runtime.join("agent-desktop-input"), scope, 4_000_000_000)
        .record(
            &HeldInput {
                keys: vec![AE9_KEY],
                buttons: vec![],
            },
            &[],
        )
        .expect("the record of a dead call");
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "input::held_sweep::tests::a_release_the_read_only_sweep_posted_is_reported_by_the_next_input_of_the_command",
            "--nocapture",
        ])
        .env(AE9_CHILD, "1")
        .env("DISPLAY", &seam.server.display)
        .env("XDG_RUNTIME_DIR", &runtime)
        .env_remove("WAYLAND_DISPLAY")
        .output()
        .unwrap();
    let keys = sink.keys_down().expect("a key read");
    assert!(
        output.status.success()
            && String::from_utf8_lossy(&output.stdout).contains("1 passed; 0 failed"),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert_eq!(keys[usize::from(AE9_KEY / 8)] & (1 << (AE9_KEY % 8)), 0);
}

#[test]
fn an_x11_sweep_sends_nothing_once_the_report_deadline_has_passed() {
    use crate::input::held_journal::HeldJournal;
    use crate::input::held_scope::HeldInput;
    use crate::input::x11::seam_log_tests::Logged;
    use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};

    let logged = Logged::start();
    let mut holder = logged.sink();
    holder.key(AE9_KEY, true).expect("key down");
    holder.round_trip().expect("flushed");
    let root =
        crate::system::test_support::scratch_dir::ScratchDir::new("ad-sweep-late").into_path();
    let held = HeldInput {
        keys: vec![AE9_KEY],
        buttons: vec![],
    };
    HeldJournal::at(root.clone(), logged.scope(), 4_000_000_000)
        .record(&held, &[])
        .expect("the record of a dead call");
    let caps = SessionCapabilities::for_test(
        DesktopTransport::X11Native(logged.display().to_owned()),
        None,
    );

    super::sweep_with(&caps, root.clone(), deadline(0));

    assert!(logged.key_is_down(AE9_KEY), "nothing was released");
    assert!(root.join("4000000000.json").exists());
}

const ALONE: &str = "AD_RELEASE_NOTE_ALONE";

/// Runs `check` in a test process of its own, so no test beside it takes the
/// process-wide release note first.
pub(crate) fn run_alone(test: &str, check: impl FnOnce()) {
    if std::env::var_os(ALONE).is_some() {
        check();
        return;
    }
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture"])
        .env(ALONE, "1")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed; 0 failed"),
        "{stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn listening_wayland(
    dir: &std::path::Path,
) -> (std::os::unix::net::UnixListener, SessionCapabilities) {
    let path = dir.join("wayland-test");
    let listener = std::os::unix::net::UnixListener::bind(&path).expect("a listening socket");
    listener.set_nonblocking(true).expect("non-blocking");
    let caps = SessionCapabilities::for_test(DesktopTransport::Wayland(path), None);
    (listener, caps)
}

fn connections(listener: &std::os::unix::net::UnixListener) -> usize {
    std::iter::from_fn(|| listener.accept().ok()).count()
}

fn private_dir(name: &str) -> std::path::PathBuf {
    crate::system::test_support::scratch_dir::ScratchDir::new(&format!("ad-sweep-{name}"))
        .into_path()
}

#[test]
fn a_wayland_sweep_with_no_dead_record_opens_no_connection() {
    let dir = private_dir("empty");
    let (listener, caps) = listening_wayland(&dir);
    let root = dir.join("records");
    std::fs::create_dir_all(&root).unwrap();
    sweep_with(&caps, root, deadline(5_000));
    assert_eq!(connections(&listener), 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_wayland_sweep_with_a_dead_record_goes_on_to_read_the_session() {
    let dir = private_dir("dead");
    let (listener, caps) = listening_wayland(&dir);
    let root = dir.join("records");
    std::fs::create_dir_all(&root).unwrap();
    let record = serde_json::json!({
        "scope": { "transport": "wayland-virtual", "endpoint": "e", "peer": "p", "seat": "s" },
        "pid": 999_999_999_u32,
        "instance": "gone",
        "keys": [], "buttons": [], "remaps": [],
        "keysyms": [97], "evdev_buttons": [],
    });
    std::fs::write(root.join("999999999.json"), record.to_string()).unwrap();
    sweep_with(&caps, root, deadline(5_000));
    assert!(connections(&listener) > 0);
    let _ = std::fs::remove_dir_all(&dir);
}
