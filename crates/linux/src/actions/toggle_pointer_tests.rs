use std::cell::Cell;

use agent_desktop_core::{Action, ActionStep, DeliverySemantics, ErrorCode, StepMechanism};

use super::{click_until_flag, headless_refusal};
use crate::actions::click::{no_semantic_verb, refusal};
use crate::actions::toggle_state::Flag;
use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};

fn steps() -> Vec<ActionStep> {
    vec![ActionStep::succeeded("XTEST.click").with_mechanism(StepMechanism::PhysicalSynthetic)]
}

#[test]
fn a_click_that_flips_the_state_is_delivered_and_verified() {
    let result = click_until_flag(&Action::Check, true, Flag::Off, || Ok(steps()), || Flag::On)
        .expect("delivered");
    assert_eq!(
        result.disposition(),
        DeliverySemantics::delivered_verified()
    );
    assert_eq!(result.steps[0].verified, Some(true));
}

#[test]
fn a_click_that_leaves_the_state_unchanged_is_delivered_but_never_verified() {
    let result = click_until_flag(
        &Action::Check,
        true,
        Flag::Off,
        || Ok(steps()),
        || Flag::Off,
    )
    .expect("delivered");
    assert_eq!(
        result.disposition(),
        DeliverySemantics::delivered_unverified()
    );
    assert_ne!(result.steps[0].verified, Some(true));
}

#[test]
fn the_wanted_state_already_in_place_sends_no_click() {
    let clicked = Cell::new(false);
    let result = click_until_flag(
        &Action::Check,
        true,
        Flag::On,
        || {
            clicked.set(true);
            Ok(steps())
        },
        || Flag::On,
    )
    .expect("satisfied");
    assert!(!clicked.get());
    assert_eq!(result.disposition(), DeliverySemantics::not_delivered());
}

#[test]
fn an_unread_state_refuses_before_the_click() {
    let error = click_until_flag(
        &Action::Toggle,
        true,
        Flag::Unknown,
        || panic!("no click on an unread state"),
        || Flag::Unknown,
    )
    .expect_err("refused");
    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
}

fn session(desktop: DesktopTransport) -> SessionCapabilities {
    SessionCapabilities::for_test(desktop, None)
}

#[test]
fn a_headless_toggle_with_no_verb_is_a_policy_refusal_where_a_pointer_click_carries_it() {
    let x11 = session(DesktopTransport::X11Native(":0".to_owned()));
    let error = headless_refusal(no_semantic_verb(&Action::Check), &x11);
    assert_eq!(error.code, ErrorCode::PolicyDenied);
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    assert!(error.suggestion.expect("suggestion").contains("--headed"));
    let details = error.details.expect("details");
    assert_eq!(details["kind"], "pointer_required");
    assert_eq!(details["physical_delivery_started"], false);
}

#[test]
fn without_a_pointer_route_or_for_another_cause_the_headless_refusal_is_kept() {
    let wayland = session(DesktopTransport::Wayland("/run/w".into()));
    let kept = headless_refusal(no_semantic_verb(&Action::Check), &wayland);
    assert_eq!(kept.code, ErrorCode::ActionNotSupported);
    let x11 = session(DesktopTransport::X11Native(":0".to_owned()));
    let unread = refusal(
        ErrorCode::ActionFailed,
        "The state of the element could not be read before the action",
        serde_json::json!({ "state": "unread" }),
    );
    assert_eq!(headless_refusal(unread, &x11).code, ErrorCode::ActionFailed);
}
