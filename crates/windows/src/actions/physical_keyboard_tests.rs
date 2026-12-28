use super::{
    focus_lost_before_delivery, press_key_from_gate, press_key_global, type_text_from_gate,
};
use crate::input::keyboard_send_fake_sink as key_sink;
use crate::system::test_support::test_time::deadline;
use agent_desktop_core::{
    ActionStepOutcome, DeliveryDisposition, ErrorCode, KeyCombo, StepMechanism,
};

fn combo() -> KeyCombo {
    KeyCombo {
        key: "a".into(),
        modifiers: vec![],
    }
}

#[test]
fn type_text_lost_focus_fails_not_delivered_with_zero_injection() {
    key_sink::reset();

    let error =
        type_text_from_gate("hello", false, deadline(5_000), |_| Ok(())).expect_err("lost focus");

    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert_eq!(
        error.disposition.delivery(),
        DeliveryDisposition::NotDelivered
    );
    assert!(key_sink::recorded().is_empty());
}

#[test]
fn type_text_with_focus_ready_synthesizes() {
    key_sink::reset();

    let step = type_text_from_gate("hi", true, deadline(5_000), |_| Ok(())).expect("type");

    assert_eq!(step.label(), "SendInput.type_text");
    assert_eq!(step.mechanism(), Some(StepMechanism::PhysicalSynthetic));
    assert_eq!(step.verified(), Some(false));
    assert!(matches!(step.outcome, ActionStepOutcome::Succeeded));
    assert!(!key_sink::recorded().is_empty());
}

#[test]
fn press_key_element_gate_synthesizes_when_focus_ready() {
    key_sink::reset();

    let step = press_key_from_gate(&combo(), true, deadline(5_000)).expect("press");

    assert_eq!(step.label(), "SendInput.press_key");
    assert_eq!(step.mechanism(), Some(StepMechanism::PhysicalSynthetic));
    assert!(!key_sink::recorded().is_empty());
}

#[test]
fn press_key_global_synthesizes_without_focus_gate() {
    key_sink::reset();

    let result = press_key_global(&combo(), deadline(5_000)).expect("global press");

    assert_eq!(result.action, "press");
    assert_eq!(result.steps.len(), 1);
    assert_eq!(result.steps[0].label(), "SendInput.press_key");
    assert_eq!(
        result.steps[0].mechanism(),
        Some(StepMechanism::PhysicalSynthetic)
    );
    assert!(!key_sink::recorded().is_empty());
}

#[test]
fn press_key_lost_focus_fails_not_delivered_with_zero_injection() {
    key_sink::reset();

    let error = press_key_from_gate(&combo(), false, deadline(5_000)).expect_err("lost focus");

    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert_eq!(
        error.disposition.delivery(),
        DeliveryDisposition::NotDelivered
    );
    assert!(key_sink::recorded().is_empty());
}

/// The per-chunk verifier is what stops a long `type` from continuing into
/// a window that took focus mid-sequence. Driving the shipped leg with a
/// verifier that fails after the first chunk proves the text path actually
/// consults it, which a fixed `|_| Ok(())` closure never could.
#[test]
fn type_text_stops_synthesizing_when_focus_is_lost_between_chunks() {
    use std::cell::Cell;
    key_sink::reset();
    let chunks_seen = Cell::new(0_u32);
    let long_text = "x".repeat(200);

    let error = type_text_from_gate(&long_text, true, deadline(5_000), |_| {
        chunks_seen.set(chunks_seen.get() + 1);
        if chunks_seen.get() > 1 {
            Err(focus_lost_before_delivery())
        } else {
            Ok(())
        }
    })
    .expect_err("focus lost between chunks must abort the type");

    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert!(
        chunks_seen.get() > 1,
        "the leg must re-verify between chunks, not only before the first"
    );
    let posted = key_sink::recorded().len();
    assert!(
        posted > 0 && posted < long_text.len(),
        "synthesis must stop part-way, not run to completion; posted {posted}"
    );
}

mod routes {
    use super::super::type_routes;
    use crate::actions::chain::{offered, rung};
    use crate::system::test_support::test_time::deadline;
    use agent_desktop_core::{
        DeliveryObservation, DeliveryOutcome, ErrorCode, InteractionPolicy, execute_chain,
    };

    fn run(policy: InteractionPolicy, edit: bool, value: bool) -> Result<Vec<String>, ErrorCode> {
        let offer = type_routes(!policy.allow_focus_steal, edit, value);
        let delivered = || Ok(DeliveryOutcome::Delivered(DeliveryObservation::Verified));
        let (mut insert, mut append, mut physical) = (delivered, delivered, delivered);
        let steps = execute_chain(
            &mut offered([
                rung("insert", offer.insert, false, &mut insert),
                rung("append", offer.append, false, &mut append),
                rung("physical", true, true, &mut physical),
            ]),
            policy,
            deadline(5_000),
            "",
        )
        .map_err(|error| error.code)?;
        Ok(steps.iter().map(|step| step.label().to_owned()).collect())
    }

    #[test]
    fn every_policy_and_capability_picks_one_route_and_headless_never_foregrounds() {
        for headed in [false, true] {
            for edit in [false, true] {
                for value in [false, true] {
                    let policy = match headed {
                        true => InteractionPolicy::headed(),
                        false => InteractionPolicy::headless(),
                    };
                    let expected = match (headed, edit, value) {
                        (true, _, _) => Ok(vec!["physical".to_owned()]),
                        (false, true, _) => Ok(vec!["insert".to_owned()]),
                        (false, false, true) => Ok(vec!["append".to_owned()]),
                        (false, false, false) => Err(ErrorCode::PolicyDenied),
                    };
                    assert_eq!(
                        run(policy, edit, value),
                        expected,
                        "headed={headed} edit={edit} value={value}"
                    );
                }
            }
        }
    }
}

#[test]
fn insertion_is_seen_only_when_the_value_changed_and_holds_the_text() {
    use super::inserted;
    assert!(inserted("ab", "aXYb", "XY"));
    assert!(inserted("", "x\r\ny", "x\ny"));
    assert!(!inserted("abc", "abc", "b"));
    assert!(!inserted("ab", "ac", "zz"));
}

#[test]
fn a_prefilled_value_is_not_appended_because_core_expects_a_splice_at_the_caret() {
    assert!(super::append_target(Some("")));
    assert!(!super::append_target(Some("abc")));
}

#[test]
fn an_unreadable_value_is_not_appended_so_headless_type_refuses_honestly() {
    assert!(!super::append_target(None));
}
