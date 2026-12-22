use super::*;
use std::time::Duration;

#[test]
fn preflight_preserves_explicit_non_retryable_failures() {
    for code in [
        ErrorCode::ActionFailed,
        ErrorCode::AppUnresponsive,
        ErrorCode::Timeout,
    ] {
        let mut state = RefActionPollState::default();
        let error = AdapterError::new(code.clone(), "terminal native read")
            .with_details(json!({ "retryable": false, "native_error": -25202 }));
        let result =
            handle_actionability_failure(&mut state, error, Deadline::after(5_000).unwrap());
        let error = result.expect_err("an explicit stop must not become another poll");
        assert_eq!(error.code, code);
        assert_eq!(error.details.unwrap()["native_error"], -25202);
        assert!(state.last_report.is_none());
    }
}

#[test]
fn preflight_identity_failures_are_terminal() {
    for error in [
        AdapterError::stale_ref("@e1"),
        AdapterError::ambiguous_target("two live elements match"),
    ] {
        let code = error.code.clone();
        let mut state = RefActionPollState::default();
        let result =
            handle_actionability_failure(&mut state, error, Deadline::after(5_000).unwrap());
        let error = result.expect_err("an identity failure must end the poll");
        assert_eq!(error.code, code);
        assert!(state.last_report.is_none());
    }
}

#[test]
fn timeout_returns_a_settled_stale_ref_with_elapsed() {
    let mut state = RefActionPollState::default();
    state.record_resolve_error(
        &AdapterError::stale_ref_because("Stored ref does not match any live element")
            .with_details(json!({
                "kind": "resolve_no_candidate",
                "complete": true,
                "retryable": true,
            })),
    );

    let error = timeout(&state, Deadline::after(1).expect("deadline"));

    assert_eq!(error.code, ErrorCode::StaleRef);
    let details = error.details.expect("settled details");
    assert_eq!(details["kind"], "resolve_no_candidate");
    assert!(details.get("elapsed_ms").is_some());
}

#[test]
fn timeout_returns_a_settled_ambiguous_target() {
    let mut state = RefActionPollState::default();
    state.record_resolve_error(
        &AdapterError::ambiguous_target("Multiple live elements match the stored identity")
            .with_details(json!({
                "kind": "resolve_ambiguous",
                "complete": true,
                "retryable": false,
            })),
    );

    let error = timeout(&state, Deadline::after(1).expect("deadline"));

    assert_eq!(error.code, ErrorCode::AmbiguousTarget);
}

#[test]
fn timeout_keeps_timeout_when_the_resolve_search_was_incomplete() {
    let mut state = RefActionPollState::default();
    state.record_resolve_error(
        &AdapterError::stale_ref_because("Strict resolution slice expired").with_details(json!({
            "kind": "resolve_no_candidate",
            "complete": false,
            "retryable": true,
        })),
    );

    let error = timeout(&state, Deadline::after(1).expect("deadline"));

    assert_eq!(error.code, ErrorCode::Timeout);
    assert_eq!(
        error.details.expect("timeout details")["kind"],
        "actionability_timeout"
    );
}

#[test]
fn timeout_prefers_an_earlier_settled_stale_ref_over_a_later_cutoff() {
    let mut state = RefActionPollState::default();
    state.record_resolve_error(
        &AdapterError::stale_ref_because("Stored ref does not match any live element")
            .with_details(json!({
                "kind": "resolve_no_candidate",
                "complete": true,
                "retryable": true,
            })),
    );
    state.record_resolve_error(
        &AdapterError::timeout("Operation exceeded its deadline")
            .with_details(json!({ "kind": "deadline" })),
    );

    let error = timeout(&state, Deadline::after(1).expect("deadline"));

    assert_eq!(error.code, ErrorCode::StaleRef);
}

#[test]
fn timeout_forgets_the_settled_stale_ref_once_an_attempt_resolves() {
    let mut state = RefActionPollState::default();
    state.record_resolve_error(
        &AdapterError::stale_ref_because("Stored ref does not match any live element")
            .with_details(json!({
                "kind": "resolve_no_candidate",
                "complete": true,
                "retryable": true,
            })),
    );
    state.note_resolved();

    let error = timeout(&state, Deadline::after(1).expect("deadline"));

    assert_eq!(error.code, ErrorCode::Timeout);
}

#[test]
fn timeout_preserves_transient_ambiguity_evidence() {
    let state = RefActionPollState {
        saw_ambiguity: true,
        ..Default::default()
    };
    let error = timeout(&state, Deadline::after(1).expect("deadline"));

    assert_eq!(
        error.details.expect("timeout details")["transient_ambiguity"],
        true
    );
}

#[test]
fn incomplete_live_reads_report_the_tool_limitation() {
    let mut state = RefActionPollState::default();
    state.record_preflight_error(
        &AdapterError::new(ErrorCode::AppUnresponsive, "incomplete").with_details(json!({
            "kind": "live_element_evidence",
            "complete": false,
            "query_stats": {
                "reads": { "native_read_failures": 2 },
                "traversal": { "nodes_visited": 1 },
            },
        })),
    );

    let error = timeout(&state, Deadline::after(1).expect("deadline"));
    assert_eq!(error.code, ErrorCode::ActionFailed);
    let details = error.details.expect("structured details");
    assert_eq!(details["kind"], "live_read_incomplete");
    assert_eq!(details["native_read_failures"], 2);
    assert_eq!(details["nodes_visited"], 1);
    let hint = error.suggestion.expect("recovery suggestion");
    assert!(!hint.contains("busy or unresponsive"));
    assert!(!hint.contains("--headed"), "{hint}");
    assert!(hint.contains("fresh ref"), "{hint}");
}

#[test]
fn a_read_cut_off_by_the_deadline_keeps_the_last_complete_report() {
    let mut state = RefActionPollState::default();
    state.record_preflight_error(
        &AdapterError::new(
            ErrorCode::ActionFailed,
            "Target is not actionable: enabled (live enabled state is false)",
        )
        .with_details(json!({
            "actionable": false,
            "checks": [{
                "check": "enabled",
                "status": "fail",
                "reason": "live enabled state is false",
            }],
        })),
    );
    let deadline = Deadline::after(1).expect("deadline");
    std::thread::sleep(Duration::from_millis(5));

    let error = handle_actionability_failure(&mut state, deadline.timeout_error(), deadline)
        .expect_err("the deadline ended the wait");

    assert_eq!(error.code, ErrorCode::Timeout);
    let details = error.details.expect("timeout details");
    assert_eq!(details["kind"], "actionability_timeout");
    assert_eq!(
        details["last_report"]["report"]["checks"][0]["check"],
        "enabled"
    );
}

#[test]
fn a_target_that_stayed_disabled_gets_advice_that_can_enable_it() {
    let mut state = RefActionPollState::default();
    state.record_preflight_error(
        &AdapterError::new(ErrorCode::ActionFailed, "not actionable").with_details(json!({
            "checks": [{ "check": "enabled", "status": "fail", "reason": "live enabled state is false" }]
        })),
    );
    let error = timeout(&state, Deadline::after(5_000).unwrap());
    let advice = error.suggestion.unwrap();
    assert!(advice.contains("stayed disabled"), "{advice}");
    assert!(!advice.contains("retry once"), "{advice}");
}

const AFTER_GRACE: Duration = Duration::from_millis(1_000);
const BEFORE_GRACE: Duration = Duration::from_millis(999);

#[test]
fn every_input_combination_refuses_only_a_headless_disabled_target_in_a_background_app_after_the_grace()
 {
    for headed in [false, true] {
        for enabled_failed in [false, true] {
            for elapsed in [BEFORE_GRACE, AFTER_GRACE] {
                for frontmost in [None, Some(true), Some(false)] {
                    let refused =
                        refuses_inactive_app(headed, enabled_failed, elapsed, || frontmost);
                    let expected = !headed
                        && enabled_failed
                        && elapsed >= DISABLED_GRACE
                        && frontmost == Some(false);
                    assert_eq!(refused, expected);
                }
            }
        }
    }
}

#[test]
fn the_frontmost_question_is_asked_only_when_every_cheaper_condition_holds() {
    let asked = std::cell::Cell::new(0);
    let ask = || {
        asked.set(asked.get() + 1);
        Some(false)
    };
    assert!(!refuses_inactive_app(true, true, AFTER_GRACE, ask));
    assert!(!refuses_inactive_app(false, false, AFTER_GRACE, ask));
    assert!(!refuses_inactive_app(false, true, BEFORE_GRACE, ask));
    assert_eq!(asked.get(), 0);
    assert!(refuses_inactive_app(false, true, AFTER_GRACE, ask));
    assert_eq!(asked.get(), 1);
}

#[test]
fn the_refusal_names_the_cause_sends_nothing_and_points_at_headed_mode() {
    let error = inactive_app_error();
    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    assert_eq!(
        error.details.unwrap()["kind"],
        "target_disabled_app_inactive"
    );
    let suggestion = error.suggestion.unwrap();
    assert!(suggestion.contains("--headed"));
    assert!(!suggestion.contains("busy or unresponsive"));
}
