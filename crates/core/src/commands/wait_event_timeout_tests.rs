use super::*;
use crate::ErrorPayload;
use crate::adapter::NoopAdapter;

fn expired_event_wait() -> AdapterError {
    expired_with(Some(Ok(crate::SignalBaseline::default())))
}

fn expired_without_baseline() -> AdapterError {
    expired_with(None)
}

fn expired_with(seed: Option<Result<crate::SignalBaseline, AdapterError>>) -> AdapterError {
    let request = EventWaitInput {
        event: "window-opened".into(),
        app: None,
        window_id: None,
        window_title: None,
        timeout_ms: 0,
    };
    let error = wait_for_event(request, &NoopAdapter, seed)
        .expect_err("a zero timeout must end the event wait");
    let AppError::Adapter(error) = error else {
        panic!("expected an adapter timeout")
    };
    error
}

#[test]
fn event_timeout_is_not_retryable_by_default() {
    let error = expired_event_wait();

    assert_eq!(error.code, ErrorCode::Timeout);
    assert!(!error.is_explicitly_retryable());
    assert!(!error.permits_retry_by_default());
}

#[test]
fn a_timeout_without_a_baseline_keeps_the_generic_retry_advice() {
    let error = expired_without_baseline();

    assert!(error.permits_retry_by_default());
    assert!(!error.suggestion.unwrap_or_default().contains("baseline"));
}

#[test]
fn event_timeout_wire_carries_no_retry_hint() {
    let error = expired_event_wait();
    let payload = ErrorPayload::from_app_error(&AppError::Adapter(error));
    let wire = serde_json::to_value(&payload).expect("payload serializes");

    assert!(wire.get("recovery").is_none());
    assert_ne!(wire["disposition"]["delivery"], "delivery_uncertain");
    assert_eq!(wire["details"]["retryable"], false);
}
