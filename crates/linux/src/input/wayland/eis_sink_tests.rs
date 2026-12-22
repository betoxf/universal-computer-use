use std::time::Duration;

use agent_desktop_core::{
    AdapterError, Deadline, DeliverySemantics, ErrorCode, ProcessId, WindowInfo,
};

use super::*;
use crate::input::deliver::{Decision, Delivery, Gate, Gesture, Request, Scope, decide_route};
use crate::input::keyboard::keysym_step::KeysymStep;
use crate::input::wayland::edge_plan::keysym_batches;
use crate::input::wayland::edge_send::{Batch, send_batches_over};
use crate::input::wayland::eis_peer::{Script, serve};
use crate::input::wayland::virtual_keymap::KEYMAP_TEXT;
use crate::system::display::session_route::Route;

const KEY_A: u32 = 0x61;
const KEY_B: u32 = 0x62;
const KEY_CAPITAL_B: u32 = 0x42;
const SHIFT_L: u32 = 0xffe1;
const A: &str = "30";
const B: &str = "48";
const SHIFT_CODE: &str = "42";

fn live() -> Deadline {
    Deadline::after(10_000).expect("a deadline")
}

fn tap(keysym: u32) -> Vec<KeysymStep> {
    [true, false]
        .map(|down| KeysymStep { keysym, down })
        .to_vec()
}

fn key(code: &str, state: &str) -> String {
    format!("key:{code}:{state}")
}

fn sent(
    name: &str,
    bootstrap: bool,
    chunks: &[Vec<KeysymStep>],
    gate: Gate<'_>,
    configure: impl FnOnce(&Script),
) -> (Result<Delivery, AdapterError>, std::sync::Arc<Script>) {
    let (route, script) = serve(name, bootstrap);
    configure(&script);
    let need = SinkNeed {
        keyboard: true,
        pointer_output: None,
        sole_output_size: None,
        keysyms: Vec::new(),
    };
    let result = send_batches_over(&route, &need, &keysym_batches(chunks), gate, live());
    (result, script)
}

fn details(error: &AdapterError) -> &serde_json::Value {
    error.details.as_ref().expect("delivery details")
}

#[test]
fn keys_are_sent_in_order_with_no_bootstrap_key_and_the_session_ends_with_the_call() {
    let (result, script) = sent(
        "keys",
        false,
        &[tap(KEY_A), tap(KEY_B)],
        &mut || Ok(()),
        |_| {},
    );
    assert_eq!(result.unwrap().delivered_events, 4);
    assert!(script.synced_before_close());
    assert_eq!(
        script.calls(),
        [
            key(A, "down"),
            key(A, "up"),
            key(B, "down"),
            key(B, "up"),
            "Close".to_owned()
        ]
    );
}

#[test]
fn the_journal_holds_the_key_when_the_connection_receives_its_down() {
    let (result, script) = sent("journal", false, &[tap(KEY_A)], &mut || Ok(()), |_| {});
    result.unwrap();
    let at = |label: String| script.journal_when(&label).expect("a record");
    assert!(at(key(A, "down")).contains("\"keysyms\":[97]"));
    assert!(at(key(A, "up")).contains("\"keysyms\":[97]"));
    assert!(!at("Close".to_owned()).contains("97"));
}

#[test]
fn a_shifted_keysym_is_wrapped_in_shift() {
    let (shifted, script) = sent(
        "shifted",
        false,
        &[tap(KEY_CAPITAL_B)],
        &mut || Ok(()),
        |_| {},
    );
    shifted.unwrap();
    assert_eq!(
        script.calls(),
        [
            key(SHIFT_CODE, "down"),
            key(B, "down"),
            key(B, "up"),
            key(SHIFT_CODE, "up"),
            "Close".to_owned()
        ]
    );
}

#[test]
fn an_explicit_shift_is_not_doubled_by_a_shifted_keysym() {
    let shift = |down| {
        vec![KeysymStep {
            keysym: SHIFT_L,
            down,
        }]
    };
    let chunks = [shift(true), tap(KEY_CAPITAL_B), shift(false)];
    let (result, script) = sent("explicit", false, &chunks, &mut || Ok(()), |_| {});
    result.unwrap();
    assert_eq!(
        script.calls(),
        [
            key(SHIFT_CODE, "down"),
            key(B, "down"),
            key(B, "up"),
            key(SHIFT_CODE, "up"),
            "Close".to_owned()
        ]
    );
}

const CTRL_L: u32 = 0xffe3;

fn azerty() -> String {
    KEYMAP_TEXT
        .replace(
            "[               a,               A ]",
            "[               q,               Q ]",
        )
        .replacen(
            "key <AD01>               {\t[               q,               Q ]",
            "key <AD01>               {\t[               a,               A ]",
            1,
        )
}

#[test]
fn a_chord_arrives_as_the_same_keysyms_on_a_non_us_layout() {
    let chord = vec![
        KeysymStep {
            keysym: CTRL_L,
            down: true,
        },
        KeysymStep {
            keysym: KEY_A,
            down: true,
        },
        KeysymStep {
            keysym: KEY_A,
            down: false,
        },
        KeysymStep {
            keysym: CTRL_L,
            down: false,
        },
    ];
    let (result, script) = sent("azerty", false, &[chord], &mut || Ok(()), |script| {
        script.with_keymap(Some(
            azerty()
                .replace("a,               A", "0x61, 0x41")
                .replace("Control_L ]", "0xffe3 ]"),
        ));
    });
    result.unwrap();
    assert_eq!(
        script.calls(),
        [
            key("29", "down"),
            key("16", "down"),
            key("16", "up"),
            key("29", "up"),
            "Close".to_owned()
        ]
    );
}

#[test]
fn a_keymap_that_cannot_prove_a_keysym_refuses_before_any_edge() {
    let cases: [(Option<String>, &[Vec<KeysymStep>]); 3] = [
        (None, &[]),
        (Some(KEYMAP_TEXT.to_owned()), &[]),
        (
            Some(KEYMAP_TEXT.replace(
                "key <AC01>",
                "key <AC01> { symbols[Group2]= [ x ] }; key <AC02>",
            )),
            &[],
        ),
    ];
    let outside = [tap(KEY_A), tap(0x4f60)];
    for (index, (keymap, _)) in cases.iter().enumerate() {
        let chunks: &[Vec<KeysymStep>] = if index == 1 { &outside } else { &[tap(KEY_A)] };
        let (result, script) = sent("unproven", false, chunks, &mut || Ok(()), |script| {
            script.with_keymap(keymap.clone());
        });
        let error = result.unwrap_err();
        assert_eq!(error.code, ErrorCode::ActionNotSupported, "{index}");
        assert_eq!(
            error.disposition,
            DeliverySemantics::not_delivered(),
            "{index}"
        );
        assert!(
            script.calls().iter().all(|call| !call.starts_with("key:")),
            "{index}: {:?}",
            script.calls()
        );
    }
}

#[test]
fn a_button_is_sent_down_then_up_behind_the_gate_and_journaled() {
    let (route, script) = serve("button", false);
    let batch = |down| Batch::of(vec![Edge::Button { code: 272, down }], Duration::ZERO);
    let need = SinkNeed::default();
    let mut gates = 0;
    let delivery = send_batches_over(
        &route,
        &need,
        &[batch(true), batch(false)],
        &mut || {
            gates += 1;
            Ok(())
        },
        live(),
    )
    .unwrap();
    assert_eq!(delivery.delivered_events, 2);
    assert_eq!(gates, 1);
    assert_eq!(
        script.calls(),
        ["button:272:down", "button:272:up", "Close"]
    );
    let held = script.journal_when("button:272:down").expect("a record");
    assert!(held.contains("\"evdev_buttons\":[272]"));
}

#[test]
fn a_lost_reply_after_the_first_edge_is_uncertain_and_the_closed_connection_clears_the_record() {
    let (result, script) = sent(
        "lost",
        false,
        &[tap(KEY_A), tap(KEY_B)],
        &mut || Ok(()),
        |script| script.lose_reply_on(&key(B, "down")),
    );
    let error = result.unwrap_err();
    assert_eq!(error.disposition, DeliverySemantics::uncertain());
    assert_eq!(details(&error)["delivered_events"], 2);
    assert_eq!(details(&error)["physical_delivery_started"], true);
    assert_eq!(script.calls().last().map(String::as_str), Some("Close"));
    let leftover = std::fs::read_dir(script.directory())
        .unwrap()
        .flatten()
        .map(|entry| std::fs::read_to_string(entry.path()).unwrap())
        .collect::<String>();
    assert!(!leftover.contains("98"), "{leftover}");
    assert!(
        script
            .journal_when(&key(B, "down"))
            .expect("a record")
            .contains("\"keysyms\":[98]")
    );
}

fn records_left(script: &Script) -> String {
    std::fs::read_dir(script.directory())
        .unwrap()
        .flatten()
        .map(|entry| std::fs::read_to_string(entry.path()).unwrap())
        .collect::<String>()
}

#[test]
fn a_loss_whose_close_fails_keeps_the_record_and_does_not_claim_the_release() {
    let (result, script) = sent(
        "lost_unclosed",
        false,
        &[tap(KEY_A), tap(KEY_B)],
        &mut || Ok(()),
        |script| {
            script.lose_reply_on(&key(B, "down"));
            script.fail_close();
        },
    );
    let error = result.unwrap_err();
    assert_eq!(error.disposition, DeliverySemantics::uncertain());
    assert_eq!(details(&error)["session_closed"], false);
    assert!(
        !error
            .suggestion
            .as_deref()
            .unwrap_or("")
            .contains("was asked to close")
    );
    assert!(records_left(&script).contains("\"keysyms\":[98]"));
}

#[test]
fn a_finish_whose_close_fails_is_an_error() {
    let (result, script) = sent(
        "finish_unclosed",
        false,
        &[tap(KEY_A)],
        &mut || Ok(()),
        |script| {
            script.fail_close();
        },
    );
    let error = result.unwrap_err();
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
    assert_eq!(script.calls().last().map(String::as_str), Some("Close"));
}

#[test]
fn a_gate_refusal_between_batches_stops_the_call_and_reports_the_events_delivered() {
    let mut gates = 0;
    let (result, script) = sent(
        "gate",
        false,
        &[tap(KEY_A), tap(KEY_B)],
        &mut || {
            gates += 1;
            if gates < 2 {
                return Ok(());
            }
            Err(AdapterError::new(ErrorCode::ActionFailed, "window lost")
                .with_disposition(DeliverySemantics::not_delivered()))
        },
        |_| {},
    );
    let error = result.unwrap_err();
    assert_eq!(error.disposition, DeliverySemantics::uncertain());
    assert_eq!(details(&error)["delivered_events"], 2);
    assert_eq!(
        script.calls(),
        [key(A, "down"), key(A, "up"), "Close".to_owned()]
    );
}

#[test]
fn the_bootstrap_key_is_sent_only_when_the_route_asks_for_it() {
    let (result, script) = sent("lead", true, &[tap(KEY_A)], &mut || Ok(()), |_| {});
    assert_eq!(result.unwrap().delivered_events, 2);
    assert_eq!(
        &script.calls()[..2],
        [key(SHIFT_CODE, "down"), key(SHIFT_CODE, "up")]
    );
}

fn window() -> WindowInfo {
    WindowInfo {
        id: "w1".to_owned(),
        title: "Doc".to_owned(),
        app: "app".to_owned(),
        pid: ProcessId::new(1),
        process_instance: Some("i".to_owned()),
        bounds: None,
        state: Default::default(),
    }
}

#[test]
fn a_window_scoped_press_on_the_portal_route_is_refused_as_a_seat_route() {
    let request = Request {
        gesture: Gesture::Keys,
        scope: Scope::Window(window()),
    };
    let Decision::Refused(error) = decide_route(Ok(Route::PortalEis), &request) else {
        panic!("a seat route cannot name the receiver");
    };
    assert_eq!(details(&error)["check"], "window_active");
    let seat = Request {
        gesture: Gesture::Keys,
        scope: Scope::Seat,
    };
    assert!(matches!(
        decide_route(Ok(Route::PortalEis), &seat),
        Decision::PortalEis
    ));
}
