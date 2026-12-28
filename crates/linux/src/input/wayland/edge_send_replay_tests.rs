use agent_desktop_core::{AdapterError, Deadline, DeliverySemantics, ErrorCode};

use super::tests::{details, run_at};
use super::{end_input_session, send_chunks};
use crate::input::keyboard::keysym_step::KeysymStep;

const TEST: &str = "input::wayland::edge_send::replay_tests::";

fn tap(keysym: u32) -> Vec<KeysymStep> {
    [true, false]
        .map(|down| KeysymStep { keysym, down })
        .to_vec()
}

fn consent_refusal() -> AdapterError {
    AdapterError::new(
        ErrorCode::PolicyDenied,
        "A desktop portal consent dialog is showing, so no input was sent",
    )
    .with_disposition(DeliverySemantics::not_delivered())
}

#[test]
fn a_refusal_after_the_shift_lead_sends_no_chord_key() {
    run_at(
        TEST,
        "a_refusal_after_the_shift_lead_sends_no_chord_key",
        |_| {},
        |_| {
            let live = Deadline::after(10_000).expect("a deadline");
            let mut gates = 0;
            let error = send_chunks(
                &[tap(0x61)],
                &mut || {
                    gates += 1;
                    if gates < 2 {
                        return Ok(());
                    }
                    Err(consent_refusal())
                },
                live,
            )
            .expect_err("consent refuses the chord batch");
            assert_eq!(gates, 2, "the shift lead asks, then the chord batch");
            assert_eq!(error.code, ErrorCode::PolicyDenied);
            assert_eq!(error.disposition, DeliverySemantics::uncertain());
            assert_eq!(details(&error)["delivered_events"], 2);
        },
        |script| {
            let calls = script.calls();
            assert!(
                calls.iter().any(|call| call == "key:ffe1:down"),
                "{calls:?}"
            );
            assert!(calls.iter().any(|call| call == "key:ffe1:up"), "{calls:?}");
            assert!(
                !calls.iter().any(|call| call.starts_with("key:61")),
                "{calls:?}"
            );
        },
    );
}

#[test]
fn a_consent_refusal_on_a_kept_session_opens_no_second_session() {
    run_at(
        TEST,
        "a_consent_refusal_on_a_kept_session_opens_no_second_session",
        |_| {},
        |_| {
            let live = Deadline::after(10_000).expect("a deadline");
            send_chunks(&[tap(0x61)], &mut || Ok(()), live).expect("the session is kept");
            let error = send_chunks(&[tap(0x62)], &mut || Err(consent_refusal()), live)
                .expect_err("consent refuses the chord");
            assert_eq!(error.code, ErrorCode::PolicyDenied);
            assert_eq!(error.disposition, DeliverySemantics::not_delivered());
            end_input_session();
        },
        |script| {
            let calls = script.calls();
            let count = |label: &str| calls.iter().filter(|call| *call == label).count();
            assert_eq!(count("CreateSession"), 1, "{calls:?}");
            assert_eq!(count("key:62:down"), 0, "{calls:?}");
        },
    );
}

#[test]
fn a_kept_session_whose_key_reached_the_compositor_is_never_replayed() {
    run_at(
        TEST,
        "a_kept_session_whose_key_reached_the_compositor_is_never_replayed",
        |script| script.lose_reply_on("key:62:down"),
        |_| {
            let live = Deadline::after(10_000).expect("a deadline");
            send_chunks(&[tap(0x61)], &mut || Ok(()), live).expect("the session is kept");
            let short = Deadline::after(1_500).expect("a deadline");
            let error = send_chunks(&[tap(0x62)], &mut || Ok(()), short)
                .expect_err("the key arrived and its reply was lost");
            assert_eq!(error.disposition, DeliverySemantics::uncertain());
            let details = error.details.as_ref().expect("delivery evidence");
            assert_eq!(details["physical_delivery_started"], true);
            assert!(
                error
                    .suggestion
                    .as_deref()
                    .is_some_and(|hint| hint.contains("before retrying"))
            );
            end_input_session();
        },
        |script| {
            let calls = script.calls();
            let count = |label: &str| calls.iter().filter(|call| *call == label).count();
            assert_eq!(count("CreateSession"), 1, "{calls:?}");
            assert_eq!(count("key:62:down"), 1, "{calls:?}");
        },
    );
}
