use std::path::PathBuf;

use agent_desktop_core::{
    AdapterError, Deadline, DeliverySemantics, ErrorCode, ProcessId, WindowInfo,
};
use serde_json::json;

use super::*;
use crate::input::deliver::{Decision, Gesture, Request, Scope, decided};
use crate::input::held_journal::HeldJournal;
use crate::input::held_scope::runtime_root;
use crate::input::keyboard::key_names::KEYSYM_SHIFT_L;
use crate::input::wayland::mutter_peer::{Answer, Script, run as scripted};
use crate::input::wayland::sink::{SinkNeed, WaylandSink};
use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};
use crate::tree::test_support::atspi_seam::Scene;

pub(super) const KEY_A: u32 = 0x61;
const KEY_B: u32 = 0x62;
pub(super) const KEY_P: u32 = 0x70;
const SHIFT: u32 = KEYSYM_SHIFT_L;
const TEST: &str = "input::wayland::edge_send::tests::";

pub(super) fn live() -> Deadline {
    Deadline::after(10_000).expect("a deadline")
}

pub(super) fn tap(keysym: u32) -> Vec<KeysymStep> {
    [true, false]
        .map(|down| KeysymStep { keysym, down })
        .to_vec()
}

fn run(
    name: &str,
    configure: impl FnOnce(&Script),
    check: impl FnOnce(&Scene),
    judge: impl FnOnce(&Script),
) {
    run_at(TEST, name, configure, check, judge);
}

pub(super) fn run_at(
    module: &str,
    name: &str,
    configure: impl FnOnce(&Script),
    check: impl FnOnce(&Scene),
    judge: impl FnOnce(&Script),
) {
    scripted(&format!("{module}{name}"), configure, check, judge);
}

fn lead() -> Vec<String> {
    vec!["key:ffe1:down".into(), "key:ffe1:up".into()]
}

fn session_calls() -> Vec<String> {
    vec!["CreateSession".into(), "Start".into()]
}

fn wayland() -> SessionCapabilities {
    SessionCapabilities::for_test(
        DesktopTransport::Wayland(PathBuf::from("/nonexistent/wayland-0")),
        None,
    )
}

pub(super) fn details(error: &AdapterError) -> &serde_json::Value {
    error.details.as_ref().expect("delivery details")
}

#[test]
fn keysym_chunks_run_in_order_behind_one_shift_lead_and_the_session_is_kept_then_ended() {
    run(
        "keysym_chunks_run_in_order_behind_one_shift_lead_and_the_session_is_kept_then_ended",
        |_| {},
        |_| {
            let first = send_chunks(&[tap(KEY_A), tap(KEY_B)], &mut || Ok(()), live()).unwrap();
            assert_eq!(first.delivered_events, 4);
            let second = send_chunks(&[tap(0x63)], &mut || Ok(()), live()).unwrap();
            assert_eq!(second.delivered_events, 2);
            end_input_session();
        },
        |script| {
            let mut expected = session_calls();
            expected.extend(lead());
            expected.extend(
                ["61", "62", "63"]
                    .iter()
                    .flat_map(|key| [format!("key:{key}:down"), format!("key:{key}:up")]),
            );
            expected.push("Stop".into());
            assert_eq!(script.calls(), expected);
            assert_eq!(script.journal_when("Stop").as_deref(), Some(""));
        },
    );
}

#[test]
fn the_journal_holds_the_key_when_the_compositor_receives_its_down() {
    run(
        "the_journal_holds_the_key_when_the_compositor_receives_its_down",
        |_| {},
        |_| {
            send_chunks(&[tap(KEY_A)], &mut || Ok(()), live()).unwrap();
            end_input_session();
        },
        |script| {
            let at = |label: &str| script.journal_when(label).expect(label);
            assert!(at("key:ffe1:down").contains(&format!("\"keysyms\":[{SHIFT}]")));
            assert!(at("key:61:down").contains("\"keysyms\":[97]"));
            assert!(at("key:61:up").contains("\"keysyms\":[97]"));
            assert_eq!(at("Stop"), "");
        },
    );
}

#[test]
fn a_gate_refusal_between_chunks_reports_the_events_already_delivered() {
    run(
        "a_gate_refusal_between_chunks_reports_the_events_already_delivered",
        |_| {},
        |_| {
            let mut gates = 0;
            let error = send_chunks(
                &[tap(KEY_A), tap(KEY_B)],
                &mut || {
                    gates += 1;
                    if gates < 3 {
                        return Ok(());
                    }
                    Err(AdapterError::new(ErrorCode::ActionFailed, "window lost")
                        .with_details(json!({ "cause": "not_active" }))
                        .with_disposition(DeliverySemantics::not_delivered()))
                },
                live(),
            )
            .unwrap_err();
            assert_eq!(error.disposition, DeliverySemantics::uncertain());
            assert!(error.message.contains("4 keyboard events were confirmed"));
            assert_eq!(details(&error)["delivered_events"], 4);
            assert_eq!(details(&error)["cause"], "not_active");
            assert_eq!(details(&error)["physical_delivery_started"], true);
        },
        |script| {
            let calls = script.calls();
            assert!(calls.contains(&"key:61:up".to_owned()));
            assert!(!calls.iter().any(|call| call.starts_with("key:62")));
            assert_eq!(calls.last().map(String::as_str), Some("Stop"));
            assert_eq!(script.journal_when("Stop").as_deref(), Some(""));
        },
    );
}

#[test]
fn a_lost_reply_is_uncertain_with_the_events_delivered_and_the_held_key_is_released() {
    run(
        "a_lost_reply_is_uncertain_with_the_events_delivered_and_the_held_key_is_released",
        |script| script.lose_reply_on("key:61:down"),
        |_| {
            let error = send_chunks(
                &[tap(KEY_A)],
                &mut || Ok(()),
                Deadline::after(1_500).expect("a deadline"),
            )
            .unwrap_err();
            assert_eq!(error.disposition, DeliverySemantics::uncertain());
            assert_eq!(details(&error)["delivered_events"], 2);
            assert_eq!(details(&error)["physical_delivery_started"], true);
        },
        |script| {
            let calls = script.calls();
            let tail: Vec<&str> = calls[calls.len() - 3..]
                .iter()
                .map(String::as_str)
                .collect();
            assert_eq!(tail, ["key:61:down", "key:61:up", "Stop"]);
            assert_eq!(script.journal_when("Stop").as_deref(), Some(""));
        },
    );
}

pub(super) fn leave_record_of_a_dead_call(keysym: u32) {
    let deadline = live();
    let mut sink = RemoteDesktop::connect(deadline).unwrap();
    let need = SinkNeed {
        keyboard: true,
        pointer_output: None,
        sole_output_size: None,
        keysyms: Vec::new(),
    };
    let scope = sink.open(&need, deadline).unwrap();
    sink.finish(false, deadline).unwrap();
    let mut gone = std::process::Command::new("true").spawn().unwrap();
    let dead = gone.id();
    gone.wait().unwrap();
    let journal = HeldJournal::at(runtime_root().unwrap(), scope, dead);
    journal.record_edges(&[keysym], &[]).unwrap();
}

pub(super) fn records_left() -> usize {
    std::fs::read_dir(runtime_root().unwrap())
        .map(|listing| listing.flatten().count())
        .unwrap_or(0)
}

#[test]
fn a_corrective_up_answered_invalid_key_event_is_already_clear_and_is_not_retried() {
    run(
        "a_corrective_up_answered_invalid_key_event_is_already_clear_and_is_not_retried",
        |_| {},
        |_| {
            leave_record_of_a_dead_call(KEY_P);
            assert_eq!(records_left(), 1);
            let delivery = send_chunks(&[tap(KEY_A)], &mut || Ok(()), live()).unwrap();
            assert!(!delivery.emergency_release_posted);
            assert_eq!(records_left(), 0);
            end_input_session();
        },
        |script| {
            let calls = script.calls();
            let corrective = calls.iter().filter(|call| *call == "key:70:up").count();
            assert_eq!(corrective, 1);
            let at = |label: &str| calls.iter().position(|call| call == label).unwrap();
            assert!(at("key:70:up") < at("key:ffe1:down"));
        },
    );
}

#[test]
fn a_corrective_up_the_compositor_accepts_is_reported_as_an_emergency_release() {
    run(
        "a_corrective_up_the_compositor_accepts_is_reported_as_an_emergency_release",
        |script| script.holding(KEY_P),
        |_| {
            leave_record_of_a_dead_call(KEY_P);
            let delivery = send_chunks(&[tap(KEY_A)], &mut || Ok(()), live()).unwrap();
            assert!(delivery.emergency_release_posted);
            assert_eq!(records_left(), 0);
            end_input_session();
        },
        |script| {
            let calls = script.calls();
            assert_eq!(calls.iter().filter(|call| *call == "key:70:up").count(), 1);
        },
    );
}

#[test]
fn a_release_the_sweep_posted_is_reported_on_a_call_refused_after_it() {
    run(
        "a_release_the_sweep_posted_is_reported_on_a_call_refused_after_it",
        |script| script.holding(KEY_P),
        |_| {
            leave_record_of_a_dead_call(KEY_P);
            let refused = || {
                Err(AdapterError::new(ErrorCode::ActionFailed, "window lost")
                    .with_disposition(DeliverySemantics::not_delivered()))
            };
            let error = send_chunks(&[tap(KEY_A)], &mut { refused }, live()).unwrap_err();
            assert_eq!(details(&error)["emergency_release_posted"], true);
            assert_eq!(error.disposition, DeliverySemantics::not_delivered());
            end_input_session();
        },
        |script| assert!(script.calls().contains(&"key:70:up".to_owned())),
    );
}

#[test]
fn the_read_only_sweep_releases_a_dead_record_of_the_serving_compositor_and_reports_it_once() {
    run(
        "the_read_only_sweep_releases_a_dead_record_of_the_serving_compositor_and_reports_it_once",
        |script| script.holding(KEY_P),
        |_| {
            crate::input::held_sweep::sweep_with(&wayland(), runtime_root().unwrap(), live());
            leave_record_of_a_dead_call(KEY_P);
            crate::input::held_sweep::sweep_with(&wayland(), runtime_root().unwrap(), live());
            assert_eq!(records_left(), 0);
            let delivery = send_chunks(&[tap(KEY_A)], &mut || Ok(()), live()).unwrap();
            assert!(delivery.emergency_release_posted);
            end_input_session();
        },
        |script| {
            let calls = script.calls();
            let mut expected = session_calls();
            expected.push("Stop".into());
            expected.extend(session_calls());
            expected.extend(["key:70:up".into(), "Stop".into()]);
            assert_eq!(calls[..expected.len()], expected);
        },
    );
}

#[test]
fn a_kept_session_the_service_no_longer_knows_is_replaced_and_the_keys_are_sent_once() {
    run(
        "a_kept_session_the_service_no_longer_knows_is_replaced_and_the_keys_are_sent_once",
        |script| script.answer("key:62:down", Answer::UnknownObject, true),
        |_| {
            send_chunks(&[tap(KEY_A)], &mut || Ok(()), live()).unwrap();
            let second = send_chunks(&[tap(KEY_B)], &mut || Ok(()), live()).unwrap();
            assert_eq!(second.delivered_events, 2);
            end_input_session();
        },
        |script| {
            let calls = script.calls();
            let count = |label: &str| calls.iter().filter(|call| *call == label).count();
            assert_eq!(count("CreateSession"), 2);
            assert_eq!(count("key:62:down"), 2);
        },
    );
}

#[test]
fn a_window_scoped_press_is_refused_before_the_session_is_created() {
    run(
        "a_window_scoped_press_is_refused_before_the_session_is_created",
        |_| {},
        |_| {
            let window = WindowInfo {
                id: "w1".to_owned(),
                title: "Doc".to_owned(),
                app: "app".to_owned(),
                pid: ProcessId::new(1),
                process_instance: Some("i".to_owned()),
                bounds: None,
                state: Default::default(),
            };
            let request = Request {
                gesture: Gesture::Keys,
                scope: Scope::Window(window),
            };
            let Decision::Refused(error) =
                decided(&wayland(), &request, live()).expect("the request is well formed")
            else {
                panic!("a window scope on the seat route is refused before any send");
            };
            assert_eq!(details(&error)["check"], "window_active");
            assert_eq!(details(&error)["cause"], "exact_window_focus_unconfirmed");
            assert_eq!(error.disposition, DeliverySemantics::not_delivered());
        },
        |script| assert!(script.calls().is_empty()),
    );
}

#[test]
fn text_outside_the_session_layout_is_refused_before_any_call() {
    let error = send_chunks(&[tap(0x0100_4f60)], &mut || Ok(()), live()).unwrap_err();
    assert_eq!(error.code, ErrorCode::ActionNotSupported);
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    assert_eq!(details(&error)["cause"], "character_outside_layout");
    let empty = send_chunks(&[], &mut || Ok(()), live()).unwrap();
    assert_eq!(empty.delivered_events, 0);
}

#[test]
fn a_focus_refusal_is_uncertain_once_keys_went_out_and_not_delivered_before_that() {
    let gone = || crate::input::physical::frame_active::window_inactive(Some(false));

    let stopped = crate::input::wayland::edge_report::with_progress(gone(), 1);
    let details = stopped.details.as_ref().expect("details");
    assert_eq!(stopped.disposition, DeliverySemantics::uncertain());
    assert_eq!(details["delivered_events"], 1);
    assert_eq!(details["physical_delivery_started"], true);
    assert_eq!(details["cause"], "lost");
    assert!(
        stopped
            .message
            .contains("could no longer be confirmed active while keys were being sent"),
        "{}",
        stopped.message
    );

    let untouched = crate::input::wayland::edge_report::with_progress(gone(), 0);
    assert_eq!(untouched.disposition, DeliverySemantics::not_delivered());
    assert_eq!(
        untouched.details.as_ref().expect("details")["cause"],
        "not_active"
    );
    assert!(untouched.message.contains("so no key was sent"));
}
