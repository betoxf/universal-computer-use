use agent_desktop_core::{
    ActionResult, ActionStep, AdapterError, DeliveryDisposition, DeliverySemantics, ErrorCode,
};

use super::*;
use crate::actions::select::select_index::unproven;
use crate::actions::select::select_popup::Search;
use crate::actions::select::select_test_support::{RecordingPointer, row};
use crate::actions::select::{miss_error, no_route};

fn clicked_and_matched(pointer: &dyn Pointer) -> Result<ActionResult, AdapterError> {
    let steps = pointer.click(&row())?;
    by_pointer_result(steps, DeliveryObservation::Verified)
}

#[test]
fn only_the_unproven_index_refusal_is_one_a_pointer_takes_over() {
    assert!(is_unproven_index(&unproven()));
    let others = [
        no_route(),
        miss_error(&Search::NotFound { selectable: true }),
        AdapterError::new(ErrorCode::ActionNotSupported, "another refusal")
            .with_disposition(DeliverySemantics::not_delivered()),
        unproven().with_disposition(DeliverySemantics::delivered_unverified()),
    ];
    for other in others {
        assert!(!is_unproven_index(&other), "{other:?}");
    }
}

#[test]
fn a_headed_select_goes_on_by_pointer_after_an_unproven_index_and_records_the_refusal() {
    let pointer = RecordingPointer::default();
    let result = after_unproven_index(Some(&pointer), || Err(unproven()), clicked_and_matched)
        .expect("the pointer delivers");
    assert_eq!(pointer.clicks(), 1);
    assert_eq!(
        result.disposition().delivery(),
        DeliveryDisposition::DeliveredVerified
    );
    let labels: Vec<&str> = result.steps.iter().map(ActionStep::label).collect();
    assert_eq!(labels, ["Selection.SelectChild", "XTEST.click"]);
    let details = result.details.expect("the refusal is recorded");
    assert_eq!(
        details["semantic_refusal"]["details"]["kind"],
        "selection_index_unproven"
    );
}

#[test]
fn a_headless_select_keeps_the_unproven_index_refusal_and_reaches_no_pointer() {
    let error = after_unproven_index(None, || Err(unproven()), |_| panic!("headless input"))
        .expect_err("the refusal stands");
    assert!(is_unproven_index(&error));
}

#[test]
fn a_headed_select_that_failed_for_another_reason_is_not_retried_by_pointer() {
    let pointer = RecordingPointer::default();
    let error = after_unproven_index(Some(&pointer), || Err(no_route()), clicked_and_matched)
        .expect_err("the refusal stands");
    assert_eq!(error.code, ErrorCode::ActionNotSupported);
    assert_eq!(pointer.clicks(), 0);
}

#[test]
fn a_semantic_select_that_delivered_is_never_repeated_by_pointer() {
    let pointer = RecordingPointer::default();
    let delivered = || Ok(ActionResult::delivered_unverified("select"));
    after_unproven_index(Some(&pointer), delivered, clicked_and_matched).expect("delivered");
    assert_eq!(pointer.clicks(), 0);
}

#[test]
fn a_pointer_select_is_verified_only_by_the_read_back() {
    let steps = || vec![ActionStep::succeeded("XTEST.click")];
    let matched = by_pointer_result(steps(), DeliveryObservation::Verified).expect("matched");
    assert_eq!(
        matched.disposition().delivery(),
        DeliveryDisposition::DeliveredVerified
    );
    assert_eq!(matched.steps[0].verified(), Some(true));
    let unread = by_pointer_result(steps(), DeliveryObservation::Unread).expect("unread");
    assert_eq!(
        unread.disposition().delivery(),
        DeliveryDisposition::DeliveredUnverified
    );
    assert_eq!(unread.steps[0].verified(), None);
    let unselected =
        by_pointer_result(steps(), DeliveryObservation::Unverified).expect("unselected");
    assert_eq!(
        unselected.disposition().delivery(),
        DeliveryDisposition::DeliveredUnverified
    );
}

#[test]
fn a_headless_pointer_only_select_is_a_policy_refusal_with_nothing_sent() {
    let error = pointer_required();
    assert_eq!(error.code, ErrorCode::PolicyDenied);
    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    let suggestion = error.suggestion.expect("suggestion");
    assert!(suggestion.contains("--headed") && suggestion.contains("X11"));
    let details = error.details.expect("details");
    assert_eq!(details["kind"], "pointer_required");
    assert_eq!(details["physical_delivery_started"], false);
}
