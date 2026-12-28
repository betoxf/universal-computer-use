use agent_desktop_core::{
    AdapterError, DeliveryObservation, DeliveryOutcome, DeliverySemantics, ErrorCode,
};

use super::*;
use crate::actions::write::text_write::{
    Step, emptied_outcome, insert_plan, insert_step, rewrite_plan, set_verdict,
};
use crate::tree::capabilities::text_selection::LengthUnit;

const SECRET: &str = "hunter2-correct-horse";

fn leaking(code: ErrorCode) -> AdapterError {
    AdapterError::new(code, format!("rejected {SECRET}"))
        .with_suggestion(format!("retry {SECRET}"))
        .with_platform_detail(format!("body {SECRET}"))
        .with_details(serde_json::json!({ "echo": SECRET }))
        .with_disposition(DeliverySemantics::not_delivered())
}

fn assert_clean(error: &AdapterError) {
    let rendered = format!(
        "{} {:?} {:?} {:?}",
        error.message, error.suggestion, error.platform_detail, error.details
    );
    assert!(!rendered.contains(SECRET), "{rendered}");
}

#[test]
fn a_password_role_is_secure_without_any_read() {
    assert!(is_secure(Some(40), None, false));
}

#[test]
fn the_secure_token_and_the_view_flag_each_mark_a_field_secure() {
    let tokens = vec!["secure".to_owned()];
    assert!(is_secure(Some(61), Some(&tokens), false));
    assert!(is_secure(None, None, true));
}

#[test]
fn an_ordinary_text_box_is_not_secure() {
    let tokens = vec!["editable".to_owned()];
    assert!(!is_secure(Some(61), Some(&tokens), false));
}

#[test]
fn a_secure_field_is_never_read() {
    let value = guarded(true, || panic!("a secure field is never read"));
    assert_eq!(value, None);
    assert_eq!(
        guarded(false, || Some("plain".to_owned())).as_deref(),
        Some("plain")
    );
}

#[test]
fn a_secure_set_carries_no_verdict() {
    let outcome = set_verdict(Ok(WriteReply::Done), None, None, SECRET, true).expect("delivered");
    assert_eq!(
        outcome,
        DeliveryOutcome::Delivered(DeliveryObservation::Unread)
    );
}

#[test]
fn a_secure_clear_carries_no_verdict() {
    assert_eq!(
        emptied_outcome(true, None, None).expect("delivered"),
        DeliveryOutcome::Delivered(DeliveryObservation::Unread)
    );
}

#[test]
fn a_secure_type_carries_no_verdict() {
    let plan =
        insert_plan(Some((0, vec![])), None, SECRET, LengthUnit::Utf8Bytes).expect("planned");
    assert_eq!(plan.expected, None);
}

#[test]
fn a_secure_field_never_falls_to_the_rung_that_needs_the_old_text() {
    assert_eq!(
        rewrite_plan(None, SECRET, LengthUnit::Utf8Bytes).expect("no error"),
        None
    );
    assert_eq!(
        set_verdict(Ok(WriteReply::Absent), None, None, SECRET, true).expect("no error"),
        DeliveryOutcome::NotDelivered
    );
}

#[test]
fn a_failed_secure_set_does_not_echo_the_text() {
    let error = set_verdict(
        Err(leaking(ErrorCode::InvalidArgs)),
        None,
        None,
        SECRET,
        true,
    )
    .expect_err("failed");
    assert_clean(&error);
    assert_eq!(error.code, ErrorCode::InvalidArgs);
}

#[test]
fn a_failed_secure_type_does_not_echo_the_text() {
    let Step::Stopped(Err(error)) =
        insert_step(Err(leaking(ErrorCode::InvalidArgs)), true, SECRET, true)
    else {
        panic!("a failed insert stops the write");
    };
    assert_clean(&error);
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
}

#[test]
fn an_ordinary_error_is_left_as_it_came() {
    let error = scrub(leaking(ErrorCode::InvalidArgs), SECRET, false);
    assert!(error.message.contains(SECRET));
}
