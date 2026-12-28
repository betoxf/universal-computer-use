use super::*;

#[test]
fn an_unreachable_session_bus_is_a_refusal_that_delivered_nothing() {
    let unreachable = AdapterError::new(
        ErrorCode::PlatformNotSupported,
        "The D-Bus session bus is not available in this session",
    );
    let refused = session_refusal(unreachable);
    assert_eq!(refused.code, ErrorCode::ActionFailed);
    assert_eq!(refused.disposition, DeliverySemantics::not_delivered());
    assert!(
        refused
            .platform_detail
            .as_deref()
            .is_some_and(|detail| detail.contains("session bus"))
    );
}

#[test]
fn a_session_bus_timeout_keeps_its_own_code() {
    let slow = AdapterError::timeout("The session bus did not answer in time");
    assert_eq!(session_refusal(slow).code, ErrorCode::Timeout);
}
