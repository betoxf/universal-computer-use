use std::time::Duration;

use agent_desktop_core::{AdapterError, Deadline, ErrorCode};

use super::script::{Close, Handle, Script, ScriptedPortal};
use super::*;
use crate::tree::test_support::atspi_seam::drive;
use crate::tree::test_support::helpers::deadline;

const TOKEN: &str = "adtoken1";
const PREFIX: &str = "system::capture::wayland_portal_call::tests::";

fn run_script(test: &str, script: Script, check: impl FnOnce(Result<String, AdapterError>)) {
    drive(
        &format!("{PREFIX}{test}"),
        &[],
        |seam| {
            (
                ScriptedPortal::serve(seam.session_address(), script),
                Vec::new(),
            )
        },
        |_| check(screenshot_uri(TOKEN, deadline(2_500))),
    );
}

fn cancellation_of(error: &AdapterError) -> Option<&str> {
    error.details.as_ref()?["cancellation"].as_str()
}

#[test]
fn the_request_path_follows_the_portal_naming() {
    assert_eq!(
        request_path(":1.42", TOKEN),
        "/org/freedesktop/portal/desktop/request/1_42/adtoken1"
    );
}

#[test]
fn response_two_does_not_send_the_caller_only_to_the_privacy_settings() {
    let error = refused(2, Duration::ZERO);
    let hint = error.suggestion.expect("a hint");
    assert!(hint.contains("dialog left open"), "{hint}");
    assert!(hint.contains("25 seconds"), "{hint}");
    assert!(hint.contains("backend"), "{hint}");
    let refusal = refused(1, Duration::ZERO);
    assert!(
        !refusal
            .suggestion
            .expect("a hint")
            .contains("dialog left open")
    );
}

#[test]
fn response_two_after_the_portal_patience_is_a_timeout_not_a_refusal() {
    let error = refused(2, PORTAL_PATIENCE);
    assert_eq!(error.code, ErrorCode::Timeout);
    assert_eq!(
        error.disposition,
        agent_desktop_core::DeliverySemantics::uncertain()
    );
    assert!(!error.permits_retry_by_default());
    assert_eq!(
        error.details.as_ref().expect("details")["dialog_may_be_open"],
        true
    );
    assert_eq!(refused(2, Duration::ZERO).code, ErrorCode::PermDenied);
}

#[test]
fn response_one_never_reads_as_a_timeout_and_names_deny_and_dismissal() {
    let error = refused(1, PORTAL_PATIENCE);
    assert_eq!(error.code, ErrorCode::PermDenied);
    let hint = error.suggestion.expect("a hint");
    assert!(hint.contains("chose Deny or closed"), "{hint}");
    assert!(hint.contains("if a Deny was remembered"), "{hint}");
}

#[test]
fn a_granted_request_returns_the_portals_uri() {
    run_script(
        "a_granted_request_returns_the_portals_uri",
        Script::answering(0, Some("file:///tmp/x.png".into())),
        |outcome| assert_eq!(outcome.expect("granted"), "file:///tmp/x.png"),
    );
}

#[test]
fn a_response_that_beats_the_call_reply_is_still_seen() {
    let mut script = Script::answering(0, Some("file:///tmp/early.png".into()));
    script.early = true;
    run_script(
        "a_response_that_beats_the_call_reply_is_still_seen",
        script,
        |outcome| {
            assert_eq!(
                outcome.expect("the early response is kept"),
                "file:///tmp/early.png"
            )
        },
    );
}

#[test]
fn a_grant_without_a_file_is_an_action_failure() {
    run_script(
        "a_grant_without_a_file_is_an_action_failure",
        Script::answering(0, None),
        |outcome| assert_eq!(outcome.expect_err("no file").code, ErrorCode::ActionFailed),
    );
}

#[test]
fn response_two_and_one_map_to_their_refusals_over_the_bus() {
    run_script(
        "response_two_and_one_map_to_their_refusals_over_the_bus",
        Script::answering(1, None),
        |outcome| assert_eq!(outcome.expect_err("denied").code, ErrorCode::PermDenied),
    );
}

#[test]
fn a_failed_call_is_reported_with_the_portals_error() {
    let mut script = Script::answering(0, None);
    script.fail_call = true;
    run_script(
        "a_failed_call_is_reported_with_the_portals_error",
        script,
        |outcome| {
            let error = outcome.expect_err("failed");
            assert_eq!(error.code, ErrorCode::ActionFailed);
            assert_eq!(cancellation_of(&error), None);
        },
    );
}

#[test]
fn another_handle_closed_by_the_portal_is_an_action_failure_without_a_dialog_hint() {
    let mut script = Script::answering(0, None);
    script.handle = Handle::Other;
    run_script(
        "another_handle_closed_by_the_portal_is_an_action_failure_without_a_dialog_hint",
        script,
        |outcome| {
            let error = outcome.expect_err("mismatch");
            assert_eq!(error.code, ErrorCode::ActionFailed);
            assert_eq!(cancellation_of(&error), None);
        },
    );
}

#[test]
fn another_handle_whose_close_never_replies_reports_cancellation_unconfirmed() {
    let mut script = Script::silent(Close::Never);
    script.handle = Handle::Other;
    run_script(
        "another_handle_whose_close_never_replies_reports_cancellation_unconfirmed",
        script,
        |outcome| {
            let error = outcome.expect_err("mismatch");
            assert_eq!(error.code, ErrorCode::ActionFailed);
            assert_eq!(cancellation_of(&error), Some("unconfirmed"));
            let details = error.details.as_ref().expect("details");
            assert_eq!(details["dialog_may_be_open"], true);
            assert_eq!(details["retryable"], false);
            assert_eq!(
                error.disposition,
                agent_desktop_core::DeliverySemantics::uncertain()
            );
        },
    );
}

#[test]
fn another_handle_whose_close_is_refused_reports_cancellation_unconfirmed() {
    let mut script = Script::silent(Close::NoRequest);
    script.handle = Handle::Other;
    run_script(
        "another_handle_whose_close_is_refused_reports_cancellation_unconfirmed",
        script,
        |outcome| {
            let error = outcome.expect_err("mismatch");
            assert_eq!(error.code, ErrorCode::ActionFailed);
            assert_eq!(cancellation_of(&error), Some("unconfirmed"));
        },
    );
}

#[test]
fn an_unanswered_request_times_out_and_a_close_that_replies_confirms_it() {
    run_script(
        "an_unanswered_request_times_out_and_a_close_that_replies_confirms_it",
        Script::silent(Close::Replies),
        |outcome| {
            let error = outcome.expect_err("unanswered");
            assert_eq!(error.code, ErrorCode::Timeout);
            assert_eq!(cancellation_of(&error), None);
            assert_eq!(
                error.details.as_ref().expect("details")["dialog_may_be_open"],
                true
            );
        },
    );
}

#[test]
fn an_unanswered_request_whose_close_never_replies_is_unconfirmed() {
    run_script(
        "an_unanswered_request_whose_close_never_replies_is_unconfirmed",
        Script::silent(Close::Never),
        |outcome| {
            let error = outcome.expect_err("unanswered");
            assert_eq!(error.code, ErrorCode::Timeout);
            assert_eq!(cancellation_of(&error), Some("unconfirmed"));
        },
    );
}

#[test]
fn the_close_of_a_request_gets_its_own_time_after_the_command_deadline_expired() {
    let expired = Deadline::detached_after(1).expect("a deadline");
    std::thread::sleep(Duration::from_millis(5));
    assert!(expired.is_expired());
    let context = agent_desktop_core::CommandContext::new(None, None, false)
        .expect("a context")
        .with_inherited_deadline(expired);
    let _scope = context.command_scope("screenshot").expect("a scope");
    assert!(!close_grace().expect("a grace").is_expired());
}
