use agent_desktop_core::{
    AdapterError, DeliveryObservation, DeliveryOutcome, DeliverySemantics, ErrorCode,
};

use super::*;

fn invalid() -> AdapterError {
    AdapterError::new(ErrorCode::InvalidArgs, "bad range")
        .with_disposition(DeliverySemantics::not_delivered())
}

fn uncertain() -> AdapterError {
    AdapterError::new(ErrorCode::Timeout, "no reply")
        .with_disposition(DeliverySemantics::uncertain())
}

fn assert_ignored(error: &AdapterError) {
    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
    let cause = error.details.as_ref().and_then(|d| d.get("cause"));
    assert_eq!(cause.and_then(|c| c.as_str()), Some("write_ignored"));
}

fn selection(start: usize, end: usize) -> Vec<std::ops::Range<usize>> {
    std::iter::once(std::ops::Range { start, end }).collect()
}

fn set(
    reply: Result<WriteReply, AdapterError>,
    before: Option<&str>,
    after: Option<&str>,
    text: &str,
) -> Result<DeliveryOutcome, AdapterError> {
    set_verdict(reply, before, after, text, false)
}

#[test]
fn a_true_set_with_the_wrong_read_back_is_terminal_and_never_tries_rung_two() {
    let outcome = set(Ok(WriteReply::Done), Some("old"), Some("hell"), "hello").expect("delivered");
    assert_eq!(
        outcome,
        DeliveryOutcome::Delivered(DeliveryObservation::Unverified)
    );
}

#[test]
fn a_set_that_reads_back_the_text_is_verified_and_an_absent_set_falls_through() {
    assert_eq!(
        set(Ok(WriteReply::Done), Some("old"), Some("new"), "new").unwrap(),
        DeliveryOutcome::Delivered(DeliveryObservation::Verified)
    );
    assert_eq!(
        set(Ok(WriteReply::Absent), Some("old"), None, "new").unwrap(),
        DeliveryOutcome::NotDelivered
    );
}

#[test]
fn an_absent_set_falls_to_delete_then_insert() {
    let plan = rewrite_plan(Some("old"), "hi", LengthUnit::Utf8Bytes)
        .unwrap()
        .unwrap();
    assert_eq!(
        plan,
        RewritePlan {
            delete: Some((0, 3)),
            insert: Some((0, 2))
        }
    );
}

#[test]
fn a_delete_that_lands_before_a_failed_insert_is_delivered_unverified() {
    let Step::Stopped(Err(error)) = insert_step(Err(invalid()), true, "hi", false) else {
        panic!("a failed insert stops the write");
    };
    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
    assert!(error.suggestion.expect("a hint").contains("Read the field"));
}

#[test]
fn an_insert_that_answers_false_after_a_landed_delete_is_delivered_unverified() {
    let Step::Stopped(Err(error)) = insert_step(Ok(WriteReply::Absent), true, "hi", false) else {
        panic!("a refused insert stops the write");
    };
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
}

#[test]
fn a_transport_failure_after_a_landed_delete_stays_uncertain() {
    let Step::Stopped(Err(error)) = insert_step(Err(uncertain()), true, "hi", false) else {
        panic!("a failed insert stops the write");
    };
    assert_eq!(error.disposition, DeliverySemantics::uncertain());
}

#[test]
fn a_failed_first_delete_is_not_a_partial_write() {
    let Step::Stopped(Err(error)) = delete_step(Err(invalid()), "hi", false) else {
        panic!("a failed delete stops the write");
    };
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    assert!(matches!(
        delete_step(Ok(WriteReply::Done), "hi", false),
        Step::Landed
    ));
    assert!(matches!(
        delete_step(Ok(WriteReply::Absent), "hi", false),
        Step::Stopped(Ok(DeliveryOutcome::NotDelivered))
    ));
}

#[test]
fn clear_by_deleting_issues_no_insert() {
    let plan = rewrite_plan(Some("old"), "", LengthUnit::Utf8Bytes)
        .unwrap()
        .unwrap();
    assert_eq!(
        plan,
        RewritePlan {
            delete: Some((0, 3)),
            insert: None
        }
    );
    assert_eq!(
        emptied_outcome(true, Some("old"), Some("")).unwrap(),
        DeliveryOutcome::Delivered(DeliveryObservation::Verified)
    );
}

#[test]
fn clearing_an_already_empty_field_whose_set_is_absent_is_satisfied() {
    let plan = rewrite_plan(Some(""), "", LengthUnit::Utf8Bytes)
        .unwrap()
        .unwrap();
    assert_eq!(
        plan,
        RewritePlan {
            delete: None,
            insert: None
        }
    );
    assert_eq!(
        emptied_outcome(false, Some(""), None).unwrap(),
        DeliveryOutcome::Satisfied
    );
    assert_ignored(&emptied_outcome(true, Some("old"), Some("old")).unwrap_err());
}

#[test]
fn type_inserts_once_at_the_caret_with_no_delete() {
    let plan = insert_plan(
        Some((3, vec![])),
        Some("abcdef"),
        "XY",
        LengthUnit::Utf8Bytes,
    )
    .unwrap();
    assert_eq!(plan.delete, None);
    assert_eq!(plan.at, (3, 2));
    assert_eq!(plan.expected.as_deref(), Some("abcXYdef"));
    assert_eq!(
        observe(Some("abcdef"), Some("abcXYdef"), "abcXYdef").unwrap(),
        DeliveryObservation::Verified
    );
}

#[test]
fn type_over_a_selection_deletes_it_then_inserts_at_its_start() {
    let plan = insert_plan(
        Some((2, selection(1, 2))),
        Some("abcdef"),
        "Z",
        LengthUnit::Utf8Bytes,
    )
    .unwrap();
    assert_eq!(plan.delete, Some((1, 2)));
    assert_eq!(plan.at, (1, 1));
    assert_eq!(plan.expected.as_deref(), Some("aZcdef"));
}

#[test]
fn an_empty_selection_range_is_not_deleted() {
    let plan = insert_plan(
        Some((1, selection(1, 1))),
        Some("abc"),
        "Z",
        LengthUnit::Utf8Bytes,
    )
    .unwrap();
    assert_eq!(plan.delete, None);
    assert_eq!(plan.at, (1, 1));
}

#[test]
fn an_unreadable_caret_writes_nothing_and_is_not_delivered() {
    let error = insert_plan(None, Some("abc"), "Z", LengthUnit::Utf8Bytes).unwrap_err();
    assert_eq!(error.code, ErrorCode::ActionFailed);
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
}

#[test]
fn a_failed_insert_after_a_landed_selection_delete_is_delivered_unverified() {
    let Step::Stopped(Err(error)) = insert_step(Err(invalid()), true, "Z", false) else {
        panic!("a failed insert stops the write");
    };
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
    assert!(error.suggestion.expect("a hint").contains("Read the field"));
}

#[test]
fn a_failed_insert_with_nothing_deleted_stays_not_delivered() {
    let Step::Stopped(Err(error)) = insert_step(Err(invalid()), false, "Z", false) else {
        panic!("a failed insert stops the write");
    };
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
}

#[test]
fn an_absent_insert_with_nothing_deleted_falls_through_as_not_delivered() {
    assert!(matches!(
        insert_step(Ok(WriteReply::Absent), false, "Z", false),
        Step::Stopped(Ok(DeliveryOutcome::NotDelivered))
    ));
}

#[test]
fn an_unreadable_field_leaves_the_insert_unobserved() {
    assert_eq!(
        observe(None, None, "x").unwrap(),
        DeliveryObservation::Unread
    );
    let plan = insert_plan(Some((1, vec![])), None, "Z", LengthUnit::Utf8Bytes).unwrap();
    assert_eq!(plan.expected, None);
}

#[test]
fn an_insert_the_field_ignored_is_effect_not_observed_and_delivered_unverified() {
    assert_ignored(&observe(Some("abc"), Some("abc"), "aZbc").unwrap_err());
}

#[test]
fn a_set_the_field_ignored_is_effect_not_observed_and_delivered_unverified() {
    assert_ignored(&set(Ok(WriteReply::Done), Some("old"), Some("old"), "new").unwrap_err());
}

#[test]
fn an_unreadable_old_value_cannot_prove_the_write_ignored() {
    assert_eq!(
        set(Ok(WriteReply::Done), Some("old"), None, "new").unwrap(),
        DeliveryOutcome::Delivered(DeliveryObservation::Unread)
    );
    assert_eq!(
        set(Ok(WriteReply::Done), None, Some("old"), "new").unwrap(),
        DeliveryOutcome::Delivered(DeliveryObservation::Unverified)
    );
}

#[test]
fn a_setter_that_runs_its_handler_and_restores_the_old_text_is_not_reported_as_not_delivered() {
    let error = set(Ok(WriteReply::Done), Some("old"), Some("old"), "new").unwrap_err();
    assert_ignored(&error);
    assert_ne!(error.disposition, DeliverySemantics::not_delivered());
}

#[test]
fn the_read_only_refusal_is_action_not_supported_and_not_delivered() {
    let error = read_only_field();
    assert_eq!(error.code, ErrorCode::ActionNotSupported);
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
}

#[test]
fn a_qt_field_is_sent_the_utf16_length_so_it_reads_no_garbage_past_the_text() {
    let lengths = |text: &str| {
        insert_plan(Some((0, vec![])), Some(""), text, LengthUnit::Utf16Units)
            .expect("planned")
            .at
    };
    assert_eq!(lengths("\u{e9}"), (0, 1));
    assert_eq!(lengths("\u{1F600}"), (0, 2));
    let bytes = insert_plan(
        Some((0, vec![])),
        Some(""),
        "\u{1F600}",
        LengthUnit::Utf8Bytes,
    )
    .expect("planned");
    assert_eq!(bytes.at, (0, 4));
}

#[test]
fn the_gecko_refusal_is_not_supported_not_delivered_and_names_its_cause() {
    for policy in [
        InteractionPolicy::headless(),
        InteractionPolicy::focus_fallback(),
        InteractionPolicy::headed(),
    ] {
        let error = editable_text_ignored(policy, "set-value");
        assert_eq!(error.code, ErrorCode::ActionNotSupported);
        assert_eq!(error.disposition, DeliverySemantics::not_delivered());
        assert_eq!(
            error.details.expect("details")["cause"],
            "toolkit_ignores_editable_text"
        );
        let hint = error.suggestion.expect("recovery hint");
        assert_eq!(
            hint.contains("only if the user explicitly asked"),
            !policy.is_headed(),
            "{hint}"
        );
        if policy.is_headed() {
            assert!(hint.contains("'type' in the current headed mode"), "{hint}");
            assert!(!hint.contains("--headed"), "{hint}");
        }
    }
}

#[test]
fn ignored_semantic_type_does_not_repeat_an_exhausted_physical_route() {
    let error = editable_text_ignored(InteractionPolicy::headed(), "type");
    let hint = error.suggestion.expect("recovery hint");
    assert!(
        hint.contains("physical route and semantic text writes are unavailable"),
        "{hint}"
    );
    assert!(!hint.contains("Use 'type'"), "{hint}");
    assert!(!hint.contains("--headed"), "{hint}");
}

#[test]
fn a_field_is_writable_unless_read_only_is_set_or_editable_is_clear() {
    for (read_only, editable, expected) in [
        (None, None, true),
        (Some(false), Some(true), true),
        (Some(true), Some(true), false),
        (Some(false), Some(false), false),
        (Some(true), None, false),
        (None, Some(false), false),
    ] {
        assert_eq!(
            writable(read_only, editable),
            expected,
            "{read_only:?} {editable:?}"
        );
    }
}
