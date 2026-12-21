use std::path::PathBuf;

use agent_desktop_core::Deadline;

use super::tests::{
    KEY_A, KEY_P, details, leave_record_of_a_dead_call, live, records_left, run_at, tap,
};
use super::{end_input_session, send_chunks};
use crate::input::held_scope::runtime_root;
use crate::input::held_sweep::sweep_with;
use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};

const MODULE: &str = "input::wayland::edge_send::sweep_tests::";

fn wayland() -> SessionCapabilities {
    SessionCapabilities::for_test(
        DesktopTransport::Wayland(PathBuf::from("/nonexistent/wayland-0")),
        None,
    )
}

fn record_path() -> PathBuf {
    std::fs::read_dir(runtime_root().unwrap())
        .unwrap()
        .flatten()
        .map(|file| file.path())
        .find(|path| path.extension().is_some_and(|ext| ext == "json"))
        .expect("a record")
}

#[test]
fn the_read_only_sweep_sends_nothing_once_the_report_deadline_has_passed() {
    let name = "the_read_only_sweep_sends_nothing_once_the_report_deadline_has_passed";
    run_at(
        MODULE,
        name,
        |script| script.holding(KEY_P),
        |_| {
            leave_record_of_a_dead_call(KEY_P);
            let passed = Deadline::detached_after(0).unwrap();
            sweep_with(&wayland(), runtime_root().unwrap(), passed);
            assert_eq!(records_left(), 1);
        },
        |script| assert_eq!(script.calls(), ["CreateSession", "Start", "Stop"]),
    );
}

#[test]
fn the_read_only_sweep_leaves_a_record_that_does_not_read_for_the_next_input_to_refuse() {
    let name =
        "the_read_only_sweep_leaves_a_record_that_does_not_read_for_the_next_input_to_refuse";
    run_at(
        MODULE,
        name,
        |script| script.holding(KEY_P),
        |_| {
            leave_record_of_a_dead_call(KEY_P);
            let path = record_path();
            let mut saved: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            saved["keysyms"] = serde_json::json!("not a list");
            std::fs::write(&path, saved.to_string()).unwrap();

            sweep_with(&wayland(), runtime_root().unwrap(), live());
            assert!(path.exists(), "the read-only sweep leaves the record");
            let error = send_chunks(&[tap(KEY_A)], &mut || Ok(()), live())
                .expect_err("the next input reports the record");
            end_input_session();

            assert_eq!(details(&error)["cause"], "held_input_record_unreadable");
            assert!(path.with_extension("unreadable").exists());
        },
        |script| assert!(!script.calls().contains(&"key:61:down".to_owned())),
    );
}
