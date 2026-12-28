use super::*;

#[test]
fn a_refusal_without_a_disposition_is_not_delivered_and_safe() {
    for action in [Action::Click, Action::Select("x".into())] {
        for code in [ErrorCode::ActionNotSupported, ErrorCode::InvalidArgs] {
            let mut adapter = adapter(element(None, &[]), element(None, &[]));
            adapter.execution = Err(AdapterError::new(code, "refused"));
            let error = execute(&adapter, action.clone()).unwrap_err();
            assert_eq!(error.disposition, DeliverySemantics::not_delivered());
        }
    }
}

#[test]
fn a_refusal_that_reports_a_send_keeps_its_disposition() {
    let mut adapter = adapter(element(None, &[]), element(None, &[]));
    adapter.execution = Err(AdapterError::new(ErrorCode::ActionNotSupported, "late")
        .with_disposition(DeliverySemantics::delivered_unverified()));
    let error = execute(&adapter, Action::Click).unwrap_err();
    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
}

#[test]
fn an_error_of_another_kind_without_a_disposition_is_uncertain_and_unsafe() {
    let mut adapter = adapter(element(None, &[]), element(None, &[]));
    adapter.execution = Err(AdapterError::timeout("late"));
    let error = execute(&adapter, Action::Click).unwrap_err();
    assert_eq!(error.disposition, DeliverySemantics::uncertain());
}

#[test]
fn an_action_failed_with_an_uncertain_disposition_stays_uncertain() {
    let mut adapter = adapter(element(None, &[]), element(None, &[]));
    adapter.execution = Err(AdapterError::new(ErrorCode::ActionFailed, "after dispatch")
        .with_disposition(DeliverySemantics::uncertain()));
    let error = execute(&adapter, Action::Click).unwrap_err();
    assert_eq!(error.disposition, DeliverySemantics::uncertain());
}

#[test]
fn a_delivered_write_whose_target_is_replaced_is_unverified_not_failed() {
    let mut adapter = adapter(element(Some("old"), &[]), element(Some("new"), &[]));
    adapter.after = Err(crate::AdapterError::stale_ref_because(
        "Element became invalid",
    ));
    let result = execute(&adapter, Action::SetValue("new".into())).unwrap();
    assert_eq!(
        result.disposition(),
        DeliverySemantics::delivered_unverified()
    );
    let details = result.details.unwrap();
    assert_eq!(
        details["verification_reason"],
        "target_replaced_after_action"
    );
}

#[test]
fn a_read_failure_that_is_not_a_replaced_target_stays_an_error() {
    let mut adapter = adapter(element(Some("old"), &[]), element(Some("new"), &[]));
    adapter.after = Err(crate::AdapterError::new(ErrorCode::Timeout, "slow"));
    let error = execute(&adapter, Action::SetValue("new".into())).unwrap_err();
    assert_eq!(error.code, ErrorCode::Timeout);
}
