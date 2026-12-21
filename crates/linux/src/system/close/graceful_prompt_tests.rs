use agent_desktop_core::{AdapterError, DeliverySemantics, ErrorCode, RetryDisposition};

use super::super::refusal::{self, Standing, is_dialog};
use super::tests::{clean, dialog, nested, request, standing, timeout, window};
use super::{Waited, looks_for_dialogs, prompt_refusal, settle_read, wait_verdict};
use crate::system::process::liveness::Liveness;
use crate::system::x11::protocol::Toplevel;

#[test]
fn an_open_dialog_window_is_reported_before_any_request() {
    let refusal = prompt_refusal(&clean(vec![window(1), dialog(2)]), &request()).expect("prompt");
    assert_eq!(refusal.code, ErrorCode::ActionFailed);
    assert_eq!(refusal.disposition, DeliverySemantics::not_delivered());
    assert!(refusal.message.contains("no close request was sent"));
    let details = refusal.details.expect("details");
    assert_eq!(details["cause"], "dialog_pending");
    assert_eq!(details["dialogs"], 1);
    assert_eq!(details["windows_remaining"], 1);
    assert_eq!(details["dialog"], "dialog 2");
}

#[test]
fn a_dialog_drawn_inside_a_window_is_pending_even_from_an_incomplete_scan() {
    for complete in [true, false] {
        let read = standing(vec![window(1)], Some(nested(&["Save Changes?"], complete)));
        let refusal = prompt_refusal(&read, &request()).expect("prompt");
        let details = refusal.details.expect("details");
        assert_eq!(details["cause"], "dialog_pending");
        assert_eq!(details["dialogs"], 1);
        assert_eq!(details["windows_remaining"], 1);
        assert_eq!(details["dialog"], "Save Changes?");
        assert_eq!(refusal.disposition, DeliverySemantics::not_delivered());
    }
}

#[test]
fn an_unreadable_dialog_check_refuses_the_close_before_any_send() {
    for read in [
        standing(vec![window(1)], Some(nested(&[], false))),
        standing(vec![window(1)], None),
    ] {
        let refusal = prompt_refusal(&read, &request()).expect("unknown");
        assert_eq!(refusal.code, ErrorCode::ActionFailed);
        assert_eq!(refusal.disposition, DeliverySemantics::not_delivered());
        assert_eq!(
            refusal.details.expect("details")["cause"],
            "dialogs_unknown"
        );
    }
}

#[test]
fn a_window_with_no_prompt_and_a_complete_scan_has_no_refusal() {
    assert!(prompt_refusal(&clean(vec![window(1)]), &request()).is_none());
}

#[test]
fn a_dialog_scan_that_runs_out_the_deadline_is_a_timeout_and_any_other_failure_is_unknown() {
    let expired = Standing::from_reads(vec![window(1)], Err(timeout())).expect_err("timeout");
    assert_eq!(expired.code, ErrorCode::Timeout);
    let failed = Standing::from_reads(
        vec![window(1)],
        Err(AdapterError::internal("bus unavailable")),
    )
    .expect("read with unknown dialogs");
    assert!(failed.nested.is_none());
    assert!(failed.dialogs_unknown());
}

#[test]
fn a_dialog_is_a_dialog_kind_window_or_a_transient_one() {
    assert!(is_dialog(&dialog(1)));
    let transient = Toplevel {
        transient: true,
        ..window(2)
    };
    assert!(is_dialog(&transient));
    assert!(!is_dialog(&window(3)));
}

#[test]
fn the_wait_ends_as_soon_as_the_process_is_gone() {
    assert_eq!(
        wait_verdict(Liveness::Gone, None, false),
        Some(Waited::Gone)
    );
    assert_eq!(
        wait_verdict(Liveness::Gone, Some(clean(vec![dialog(1)])), true),
        Some(Waited::Gone)
    );
}

#[test]
fn a_dialog_that_opens_after_the_request_ends_the_wait_at_once() {
    let read = standing(vec![window(1), dialog(99)], Some(nested(&[], true)));
    assert_eq!(
        wait_verdict(Liveness::Alive, Some(read.clone()), false),
        Some(Waited::Dialog(read))
    );
    let inside = standing(vec![window(1)], Some(nested(&["Save Changes?"], true)));
    assert!(matches!(
        wait_verdict(Liveness::Alive, Some(inside), false),
        Some(Waited::Dialog(_))
    ));
}

#[test]
fn the_wait_goes_on_until_the_budget_is_spent() {
    assert_eq!(wait_verdict(Liveness::Alive, None, false), None);
    assert_eq!(
        wait_verdict(Liveness::Alive, Some(clean(vec![window(1)])), false),
        None
    );
    assert_eq!(
        wait_verdict(Liveness::Stopped, None, true),
        Some(Waited::TimedOut)
    );
}

#[test]
fn the_wait_looks_for_dialogs_on_every_fourth_turn() {
    let looks: Vec<u32> = (0..9).filter(|tick| looks_for_dialogs(*tick)).collect();
    assert_eq!(looks, vec![0, 4, 8]);
}

#[test]
fn a_second_prompt_raised_by_the_same_request_is_counted_from_one_read() {
    let first = standing(vec![window(1), dialog(99)], Some(nested(&[], true)));
    let second = standing(
        vec![window(1), dialog(99), dialog(98)],
        Some(nested(&[], true)),
    );
    let (kept, more) = settle_read(first, Some(second.clone()));
    assert!(more);
    assert_eq!(kept, second);
    let error = refusal::dialog_pending(&request(), &kept, true);
    let details = error.details.expect("details");
    assert_eq!(details["dialogs"], 2);
    assert_eq!(details["dialog_titles"].as_array().map(Vec::len), Some(2));
    assert_eq!(details["windows_remaining"], 1);
    assert!(
        error.message.contains("2 open dialog(s)"),
        "{}",
        error.message
    );
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
}

#[test]
fn settling_stops_when_two_reads_agree_or_the_prompt_is_gone_or_unreadable() {
    let prompt = standing(vec![window(1), dialog(99)], Some(nested(&[], true)));
    let (kept, more) = settle_read(prompt.clone(), Some(prompt.clone()));
    assert!(!more);
    assert_eq!(kept, prompt);
    let (kept, more) = settle_read(prompt.clone(), Some(clean(vec![window(1)])));
    assert!(!more);
    assert_eq!(kept, prompt);
    let (kept, more) = settle_read(prompt.clone(), None);
    assert!(!more);
    assert_eq!(kept, prompt);
}

#[test]
fn a_graceful_timeout_is_the_envelope_macos_and_windows_pin() {
    let windows = [window(1), dialog(2)];
    let error = refusal::waited_out(timeout(), &request(), Some(&windows));
    assert_eq!(error.code, ErrorCode::Timeout);
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
    assert_eq!(error.disposition.retry(), RetryDisposition::Unsafe);
    let details = error.details.expect("details");
    assert_eq!(details["windows_remaining"], 1);
    assert_eq!(details["dialogs"], 1);
    assert!(error.suggestion.expect("suggestion").contains("prompt"));
}

#[test]
fn a_timeout_with_no_window_and_no_dialog_names_the_resident_app() {
    let error = refusal::waited_out(timeout(), &request(), Some(&[]));
    assert_eq!(error.code, ErrorCode::Timeout);
    let suggestion = error.suggestion.expect("suggestion");
    assert!(
        suggestion.contains("every window of the app closed"),
        "{suggestion}"
    );
    assert!(suggestion.contains("'list-apps'"), "{suggestion}");
    assert!(
        !suggestion.contains("run 'wait --event app-terminated"),
        "{suggestion}"
    );
    assert!(
        suggestion.contains("Do not use --force yet"),
        "{suggestion}"
    );
    assert!(!suggestion.contains("prompt"), "{suggestion}");
}
