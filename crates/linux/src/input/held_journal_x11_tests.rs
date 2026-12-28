use std::path::{Path, PathBuf};
use std::time::Duration;

use agent_desktop_core::{Deadline, DeliverySemantics, ErrorCode};

use super::HeldJournal;
use crate::input::held_scope::{HeldInput, HeldScope, runtime_root, unrecorded, x11_socket_path};
use crate::input::x11::xtest_sink::XtestSink;
use crate::system::x11::seam::Seam;

const DEAD_PID: u32 = 4_000_000_000;
const KEY: u8 = 38;
const FIRST_BUTTON: u8 = 1;
const BUTTON_ONE_MASK: u16 = 1 << 8;

fn deadline() -> Deadline {
    Deadline::after(15_000).expect("a deadline")
}

fn connect(display: &str) -> XtestSink {
    XtestSink::connect(display, deadline(), Duration::from_secs(30)).expect("an XTEST sink")
}

fn scratch(name: &str) -> PathBuf {
    crate::system::test_support::scratch_dir::ScratchDir::new(&format!("ad-held-x11-{name}"))
        .into_path()
}

fn hold(sink: &mut XtestSink) {
    sink.key(KEY, true).expect("key down");
    sink.button(FIRST_BUTTON, true).expect("button down");
    sink.round_trip().expect("flushed");
}

fn key_is_down(sink: &mut XtestSink) -> bool {
    let keys = sink.keys_down().expect("a keymap read");
    keys[usize::from(KEY / 8)] & (1 << (KEY % 8)) != 0
}

fn button_is_down(sink: &mut XtestSink) -> bool {
    sink.pointer().expect("a pointer read").mask & BUTTON_ONE_MASK != 0
}

fn leave_record_of_dead_call(dir: &Path, scope: HeldScope) {
    HeldJournal::at(dir.to_path_buf(), scope, DEAD_PID)
        .record(
            &HeldInput {
                keys: vec![KEY],
                buttons: vec![FIRST_BUTTON],
            },
            &[],
        )
        .expect("a record");
}

#[test]
fn a_sweep_on_the_same_server_posts_the_release_and_the_server_shows_nothing_held() {
    let seam = Seam::start();
    let dir = scratch("same");
    let mut sink = connect(&seam.server.display);
    let scope = sink.scope().expect("a scope");
    hold(&mut sink);
    assert!(key_is_down(&mut sink) && button_is_down(&mut sink));
    leave_record_of_dead_call(&dir, scope.clone());
    let journal = HeldJournal::at(dir.clone(), scope, std::process::id());
    journal.release_stale(&mut sink).expect("released");
    assert!(!key_is_down(&mut sink), "the key release was posted");
    assert!(!button_is_down(&mut sink), "the button release was posted");
    assert!(!dir.join(format!("{DEAD_PID}.json")).exists());
}

#[test]
fn a_sweep_on_a_restarted_server_forgets_the_record_and_posts_nothing() {
    let mut seam = Seam::start();
    let dir = scratch("restarted");
    let old_scope = connect(&seam.server.display).scope().expect("a scope");
    leave_record_of_dead_call(&dir, old_scope.clone());
    seam.server.restart();
    let mut sink = connect(&seam.server.display);
    let new_scope = sink.scope().expect("a scope");
    assert_ne!(
        old_scope.peer, new_scope.peer,
        "a new process serves the display"
    );
    assert_eq!(old_scope.endpoint, new_scope.endpoint);
    hold(&mut sink);
    let journal = HeldJournal::at(dir.clone(), new_scope, std::process::id());
    journal.release_stale(&mut sink).expect("swept");
    assert!(key_is_down(&mut sink), "no release reached the new server");
    assert!(
        button_is_down(&mut sink),
        "no release reached the new server"
    );
    assert!(
        !dir.join(format!("{DEAD_PID}.json")).exists(),
        "the record is forgotten"
    );
}

#[test]
fn a_record_of_another_live_endpoint_is_kept_and_one_of_a_gone_endpoint_is_forgotten() {
    let seam = Seam::start();
    let elsewhere = Seam::start();
    let dir = scratch("elsewhere");
    let mut sink = connect(&seam.server.display);
    let scope = sink.scope().expect("a scope");
    let other_server = connect(&elsewhere.server.display).scope().expect("a scope");
    let gone = HeldScope::x11(":9999", "peer");
    leave_record_of_dead_call(&dir, other_server);
    HeldJournal::at(dir.clone(), gone, DEAD_PID + 1)
        .record(
            &HeldInput {
                keys: vec![KEY],
                buttons: vec![],
            },
            &[],
        )
        .expect("a record of a display that has no socket");
    HeldJournal::at(dir.clone(), scope, std::process::id())
        .release_stale(&mut sink)
        .expect("swept");
    assert!(
        dir.join(format!("{DEAD_PID}.json")).exists(),
        "another live display is not this sweep's to release or forget"
    );
    assert!(
        !dir.join(format!("{}.json", DEAD_PID + 1)).exists(),
        "a display with no socket is gone, so its record is forgotten"
    );
}

#[test]
fn a_tcp_display_has_no_proof_of_its_server_and_refuses_to_arm() {
    assert_eq!(x11_socket_path("127.0.0.1:59"), None);
    assert_eq!(x11_socket_path("host:0"), None);
    assert!(x11_socket_path(":7").is_some());
    assert!(x11_socket_path("unix:7.0").is_some());
    let refusal = unrecorded("the display is not a local socket");
    assert_eq!(refusal.code, ErrorCode::ActionFailed);
    assert_eq!(refusal.disposition, DeliverySemantics::not_delivered());
    assert_eq!(
        refusal.details.as_ref().unwrap()["cause"],
        "held_input_unrecorded"
    );
}

#[test]
fn a_session_with_no_runtime_directory_refuses_to_arm_and_a_present_one_arms_empty() {
    let scope = HeldScope::x11(":7", "peer");
    let error = HeldJournal::open(None, scope.clone()).expect_err("no root");
    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert_eq!(
        error.details.as_ref().unwrap()["cause"],
        "held_input_unrecorded"
    );
    assert_eq!(
        error.details.as_ref().unwrap()["physical_delivery_started"],
        false
    );
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    let dir = scratch("arm");
    let journal = HeldJournal::open(Some(&dir), scope).expect("a journal");
    journal.arm().expect("armed");
    assert!(dir.join(format!("{}.json", std::process::id())).exists());
    assert!(runtime_root().is_none_or(|root| root.ends_with("agent-desktop-input")));
}

const HOLDER_DISPLAY: &str = "AD_HOLDER_DISPLAY";
const HOLDER_DIR: &str = "AD_HOLDER_DIR";

fn call_env(dir: PathBuf) -> crate::input::x11::session::CallEnv<'static> {
    crate::input::x11::session::CallEnv {
        deadline: Deadline::after(20_000).expect("a deadline"),
        journal_root: Some(dir),
        slot: std::sync::Arc::default(),
        release_on_signal: false,
        lease: None,
    }
}

#[test]
fn a_sigkilled_holder_is_swept_by_the_next_call_which_reports_the_release() {
    use crate::input::plan::Plan;
    use crate::input::step::Step;
    use crate::input::x11::session::run_journaled;

    if let (Ok(display), Ok(dir)) = (std::env::var(HOLDER_DISPLAY), std::env::var(HOLDER_DIR)) {
        let plan = Plan {
            steps: vec![
                Step::Key {
                    code: KEY,
                    down: true,
                },
                Step::Pause(Duration::from_secs(30)),
            ],
            release_origin: None,
            receiver: None,
        };
        let _ = run_journaled(
            move || XtestSink::connect(&display, deadline(), Duration::from_secs(60)),
            vec![plan],
            &mut || Ok(()),
            call_env(PathBuf::from(dir)),
        );
        return;
    }
    let seam = Seam::start();
    let dir = scratch("sigkilled");
    let mut holder = std::process::Command::new(std::env::current_exe().expect("the test binary"))
        .args([
            "--exact",
            "input::held_journal::x11_tests::a_sigkilled_holder_is_swept_by_the_next_call_which_reports_the_release",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(HOLDER_DISPLAY, &seam.server.display)
        .env(HOLDER_DIR, &dir)
        .stdout(std::process::Stdio::null())
        .spawn()
        .expect("the holder starts");
    let mut observer = connect(&seam.server.display);
    let started = std::time::Instant::now();
    while !key_is_down(&mut observer) {
        assert!(
            started.elapsed() < Duration::from_secs(15),
            "the holder pressed the key"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    holder.kill().expect("SIGKILL");
    holder.wait().expect("reaped");
    assert!(
        key_is_down(&mut observer),
        "a killed process leaves the key down"
    );
    let display = seam.server.display.clone();
    let plan = crate::input::plan::Plan {
        steps: vec![
            crate::input::step::Step::Key {
                code: 39,
                down: true,
            },
            crate::input::step::Step::Key {
                code: 39,
                down: false,
            },
        ],
        release_origin: None,
        receiver: None,
    };
    let delivery = crate::input::x11::session::run_journaled(
        move || XtestSink::connect(&display, deadline(), Duration::from_secs(60)),
        vec![plan],
        &mut || Ok(()),
        call_env(dir),
    )
    .expect("the next call");
    assert!(
        delivery.emergency_release_posted,
        "the sweeping call says it released input"
    );
    assert!(!key_is_down(&mut observer), "the killed holder's key is up");
}
