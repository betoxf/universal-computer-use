use agent_desktop_core::{AdapterError, DeliverySemantics, ErrorCode, NativeHandle};

use super::*;
use crate::tree::live_read::live_project::live_state;
use crate::tree::live_read::pointer_refusal::refusal_of;
use crate::tree::observe::node_evidence::evidence_for;
use crate::tree::placement::transform::Uncalibrated;
use crate::tree::resolve::resolve_errors::stopped_aware;
use crate::tree::surfaces::window_tie::WindowTie;
use crate::tree::test_support::helpers::{read_of, words};
use crate::tree::vocabulary::role_numbers::PUSH_BUTTON;
use crate::tree::vocabulary::states::{ENABLED, FOCUSED, SHOWING};
use crate::tree::{AtspiElement, Field, atspi_element};

fn node(liveness: Liveness) -> NodeEvidence {
    let mut read = read_of(PUSH_BUTTON, "Save", &["click"]);
    read.node.traits.states = Field::Present(words(&[ENABLED, SHOWING, FOCUSED]));
    let element = AtspiElement::new(":1.1", "/p", u32::MAX);
    NodeEvidence {
        evidence: evidence_for(&read, &element, ""),
        read,
        liveness,
    }
}

fn alive() -> NodeEvidence {
    node(Liveness::Alive)
}

fn rebuilt(mut node: NodeEvidence) -> NodeEvidence {
    let element = AtspiElement::new(":1.1", "/p", u32::MAX);
    node.evidence = evidence_for(&node.read, &element, "");
    node
}

fn empty_state() -> NodeEvidence {
    let mut node = alive();
    node.read.node.traits.states = Field::Present(vec![0, 0]);
    node
}

fn kind(error: &AdapterError) -> &str {
    error
        .details
        .as_ref()
        .and_then(|details| details.get("kind"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
}

const PID: u32 = 4242;

#[test]
fn a_destroyed_object_and_an_exited_application_are_terminal() {
    for (outcome, expected) in [
        (
            Err(AdapterError::new(ErrorCode::ElementNotFound, "gone")),
            "resolve_target_destroyed",
        ),
        (
            Err(AdapterError::new(ErrorCode::AppNotFound, "left")),
            "resolve_owning_process_exited",
        ),
        (Ok(node(Liveness::ObjectGone)), "resolve_target_destroyed"),
        (Ok(node(Liveness::AppGone)), "resolve_owning_process_exited"),
    ] {
        let error = judge_read(outcome, false, PID).expect_err("stale");
        assert_eq!(error.code, ErrorCode::StaleRef);
        assert_eq!(kind(&error), expected);
        assert!(!error.is_explicitly_retryable());
    }
}

#[test]
fn a_node_that_did_not_answer_is_a_timeout_and_unresponsive_when_its_process_is_stopped() {
    let error = judge_read(Ok(node(Liveness::TimedOut)), false, PID).expect_err("timeout");
    assert_eq!(error.code, ErrorCode::Timeout);
    let stopped = stopped_aware(error.clone(), Some("Calculator"));
    assert_eq!(stopped.code, ErrorCode::AppUnresponsive);
    assert_eq!(stopped_aware(error, None).code, ErrorCode::Timeout);
    let slow = judge_read(Err(AdapterError::timeout("deadline")), false, PID)
        .expect_err("a read past its deadline");
    assert_eq!(slow.code, ErrorCode::Timeout);
}

#[test]
fn a_handle_from_another_platform_or_an_empty_one_is_invalid_args() {
    for foreign in [NativeHandle::new(5u32), NativeHandle::null()] {
        let error = atspi_element(&foreign).expect_err("invalid");
        assert_eq!(error.code, ErrorCode::InvalidArgs);
        assert_eq!(kind(&error), "invalid_native_handle");
    }
}

#[test]
fn a_pointer_observation_uses_one_node_for_bounds_and_states() {
    let observation = pointer_projection(&alive(), &Placement::default(), true).unwrap();
    assert_eq!(observation.bounds.unwrap().width, 10.0);
    assert!(
        observation
            .states
            .iter()
            .any(|state| state == agent_desktop_core::tree::state::FOCUSED)
    );
}

#[test]
fn pointer_evidence_does_not_require_a_text_value_but_requires_state() {
    let mut unread_value = alive();
    unread_value.read.value.value = Field::Failed("value unavailable".into());
    let unread_value = rebuilt(unread_value);
    let pointer = pointer_projection(&unread_value, &Placement::default(), true)
        .expect("a text value cannot change the pointer's receiver or visibility");
    assert!(pointer.bounds.is_some());
    assert!(
        pointer
            .states
            .iter()
            .any(|state| state == agent_desktop_core::tree::state::FOCUSED)
    );
    assert!(
        live_state(
            &unread_value.read,
            &unread_value.evidence,
            &Placement::default()
        )
        .is_err()
    );
    let mut unread_state = alive();
    unread_state.read.node.traits.states = Field::Failed("state unavailable".into());
    let unread_state = rebuilt(unread_state);
    let error = pointer_projection(&unread_state, &Placement::default(), true).unwrap_err();
    assert_eq!(error.code, ErrorCode::AppUnresponsive);
}

#[test]
fn an_empty_state_is_corroborated_by_parent_removal_and_never_by_failed_reads() {
    assert!(needs_parent_check(&empty_state()));
    assert!(
        !needs_parent_check(&alive()),
        "a healthy state needs no parent read"
    );
    assert!(!needs_parent_check(&node(Liveness::TimedOut)));
    assert!(judge_read(Ok(empty_state()), false, PID).is_ok());
    let error = judge_read(Ok(empty_state()), true, PID).unwrap_err();
    assert_eq!(error.code, ErrorCode::StaleRef);
    assert_eq!(kind(&error), "resolve_target_destroyed");
    assert!(judge_read(Ok(alive()), true, PID).is_ok());
}

fn tied() -> Placement {
    Placement {
        tie: Some(WindowTie {
            hidden: Some(false),
        }),
        ..Placement::default()
    }
}

#[test]
fn a_pointer_aimed_into_a_tied_window_is_an_ambiguous_target_not_missing_bounds() {
    let error = pointer_projection(&alive(), &tied(), false).expect_err("pointer");
    assert_eq!(error.code, ErrorCode::AmbiguousTarget);
    assert_eq!(kind(&error), "window_position_ambiguous");
    assert!(!error.is_explicitly_retryable());
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
}

#[test]
fn a_tied_window_leaves_the_bounds_read_unanswered_rather_than_refused() {
    assert_eq!(bounds_projection(&alive().read, &tied(), false), None);
}

#[test]
fn a_tied_window_proves_no_pointer_position_and_a_placed_one_proves_nothing() {
    let refusal = refusal_of(&alive(), &tied()).expect("a tie is proof");
    assert_eq!(refusal.code, ErrorCode::AmbiguousTarget);
    assert_eq!(kind(&refusal), "window_position_ambiguous");
    assert!(refusal_of(&alive(), &Placement::default()).is_none());
}

#[test]
fn an_uncalibrated_x11_window_with_no_pointer_rectangle_is_refused_as_display_mapping() {
    let placed = Placement {
        transform: Some(crate::tree::placement::transform::Transform::Uncalibrated(
            Uncalibrated::RatioUnmatched,
        )),
        ..Placement::default()
    };
    let refusal = refusal_of(&alive(), &placed).expect("no calibration is proof");
    assert_eq!(refusal.code, ErrorCode::ActionNotSupported);
    let details = refusal.details.expect("details");
    assert_eq!(details["reason"], "display_mapping");
    assert_eq!(details["cause"], "ratio_unmatched");
    assert_eq!(details["physical_delivery_started"], false);
    assert_eq!(refusal.disposition, DeliverySemantics::not_delivered());
}

#[test]
fn a_measured_window_whose_x11_client_was_not_read_is_refused_at_once_as_display_mapping() {
    let unread = Placement {
        node: Some(crate::tree::test_support::helpers::rect(0, 0, 600, 34)),
        frame: Some(crate::tree::test_support::helpers::rect(0, 0, 600, 900)),
        transform: Some(crate::tree::placement::transform::Transform::at_for_test(
            4,
            (45, 59),
            crate::tree::placement::transform::Space::Window,
        )),
        ..Placement::default()
    };
    let refusal = refusal_of(&alive(), &unread).expect("no client origin is proof");
    assert_eq!(refusal.code, ErrorCode::ActionNotSupported);
    let details = refusal.details.expect("details");
    assert_eq!(details["reason"], "display_mapping");
    assert_eq!(details["cause"], "no_native_evidence");
    assert_eq!(refusal.disposition, DeliverySemantics::not_delivered());
    let read = Placement {
        x11: Some(crate::system::x11::protocol::WindowX11State {
            client_id: 7,
            hidden: false,
            client_origin: (45, 59),
            shadow: (0, 0, 0, 0),
        }),
        ..unread
    };
    assert!(refusal_of(&alive(), &read).is_none());
}

#[test]
fn a_global_toolkit_keeps_its_own_extents_and_a_window_relative_one_needs_its_placement() {
    let mut node = alive();
    node.read.node.extents = Field::Present(crate::tree::Extents {
        x: 10,
        y: 20,
        width: 30,
        height: 40,
    });
    let global =
        bounds_projection(&node.read, &Placement::default(), true).expect("global extents");
    assert_eq!(
        (global.x, global.y, global.width, global.height),
        (10.0, 20.0, 30.0, 40.0)
    );
    assert_eq!(
        bounds_projection(&node.read, &Placement::default(), false),
        None
    );
}

#[test]
fn a_ref_pointer_on_a_native_wayland_surface_is_refused_unless_the_frame_maps_to_a_display_window()
{
    use crate::tree::live_read::pointer_refusal::native_surface_refusal;
    use crate::tree::placement::Placement;
    use crate::tree::placement::transform::Transform;
    let unproven = Placement::default();
    let refusal = native_surface_refusal(&unproven).expect("no evidence is no position");
    let details = refusal.details.as_ref().expect("details");
    assert_eq!(details["reason"], "display_mapping");
    assert_eq!(details["cause"], "no_native_evidence");
    assert_eq!(details["physical_delivery_started"], false);
    assert_eq!(refusal.disposition, DeliverySemantics::not_delivered());
    assert!(
        refusal
            .suggestion
            .as_deref()
            .unwrap_or_default()
            .contains("private session or container")
    );
    let measured = Placement {
        transform: Some(Transform::Uncalibrated(Uncalibrated::RatioUnmatched)),
        ..Placement::default()
    };
    let refusal = native_surface_refusal(&measured).expect("an uncalibrated frame is refused");
    assert_eq!(
        refusal.details.as_ref().unwrap()["cause"],
        "ratio_unmatched"
    );
}
