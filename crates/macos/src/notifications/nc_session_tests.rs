use super::{NcSession, NcSessionOps};
use agent_desktop_core::{
    AdapterError, AppError, Deadline, DeliveryDisposition, DeliverySemantics, ErrorCode,
    ErrorPayload, NotificationInfo, ProcessIdentity, RetryDisposition,
};

#[test]
fn closed_notification_center_is_policy_denied_headlessly() {
    let error = crate::tree::notification_center::closed_center_policy_error(
        agent_desktop_core::InteractionPolicy::headless(),
    );

    assert_eq!(error.code, ErrorCode::PolicyDenied);
    assert!(error.message.contains("headless"));
    assert!(
        error
            .suggestion
            .as_deref()
            .is_some_and(|value| value.contains("--headed"))
    );
}

#[test]
fn cleanup_retries_only_the_failed_step_with_a_fresh_budget() {
    let mut session = NcSession {
        pid: 7,
        close_pending: true,
        previous_app: Some(ProcessIdentity::new(9_u32, "instance")),
        cleanup_on_drop: false,
    };
    let mut close_attempts = 0;
    let mut restore_attempts = 0;

    let error = session
        .cleanup_with(
            |deadline| {
                assert!(!deadline.is_expired());
                close_attempts += 1;
                Err(AdapterError::timeout("close failed"))
            },
            |_, deadline| {
                assert!(!deadline.is_expired());
                restore_attempts += 1;
                Ok(())
            },
        )
        .expect_err("close failure must be reported");

    assert_eq!(error.code, ErrorCode::Timeout);
    assert_eq!(close_attempts, 1);
    assert_eq!(restore_attempts, 1);
    assert!(session.close_pending);
    assert!(session.previous_app.is_none());

    session
        .cleanup_with(
            |deadline| {
                assert!(!deadline.is_expired());
                close_attempts += 1;
                Ok(())
            },
            |_, _| panic!("successful restoration must not repeat"),
        )
        .unwrap();
    assert_eq!(close_attempts, 2);
    assert!(!session.close_pending);
}

#[test]
fn a_completed_dismissal_stays_retry_unsafe_when_focus_restoration_fails() {
    let mut session = NcSession {
        pid: 7,
        close_pending: false,
        previous_app: Some(ProcessIdentity::new(9_u32, "instance")),
        cleanup_on_drop: false,
    };
    let restore_attempts = std::cell::Cell::new(0);

    let cleanup = session
        .close_with(
            |_| Ok(()),
            |_, _| {
                restore_attempts.set(restore_attempts.get() + 1);
                Err(crate::system::focus::map_ax_read_error(
                    accessibility_sys::kAXErrorCannotComplete,
                    "restore focus to the previous app",
                ))
            },
        )
        .expect_err("focus restoration fails twice");

    assert_eq!(
        cleanup.suggestion.as_deref(),
        Some("Refresh the target and retry"),
        "the teardown failure carries the real focus-restoration advice"
    );

    assert_eq!(
        restore_attempts.get(),
        2,
        "close_with retries the failed cleanup step once"
    );

    let dismissed = NotificationInfo {
        index: 1,
        app_name: "Mail".into(),
        title: "Hello".into(),
        body: None,
        actions: Vec::new(),
    };
    let error = DeliverySemantics::merge_session_cleanup(
        Ok::<_, AdapterError>(dismissed),
        Err(cleanup),
        |_| DeliverySemantics::delivered_verified(),
    )
    .expect_err("the teardown failure is still reported");

    assert_eq!(error.code, ErrorCode::Timeout);
    assert_eq!(error.disposition.retry(), RetryDisposition::Unsafe);

    let payload = ErrorPayload::from_app_error(&AppError::Adapter(error));
    assert_eq!(
        payload.disposition.delivery(),
        DeliveryDisposition::DeliveredVerified
    );
    assert_eq!(payload.disposition.retry(), RetryDisposition::Unsafe);
    assert!(
        payload.recovery.is_none(),
        "a completed dismissal must not advertise a safe retry"
    );
    let suggestion = payload.suggestion.as_deref().unwrap_or_default();
    assert!(
        !suggestion.to_lowercase().contains("retry"),
        "the teardown suggestion must not offer a retry: {suggestion}"
    );
    assert!(
        suggestion.contains("Inspect the current desktop state"),
        "the teardown suggestion must name what to inspect: {suggestion}"
    );
}

#[test]
fn explicit_close_returns_success_when_bounded_retry_recovers() {
    let mut session = NcSession {
        pid: 7,
        close_pending: true,
        previous_app: None,
        cleanup_on_drop: true,
    };
    let attempts = std::cell::Cell::new(0);

    let result = session.close_with(
        |_| {
            attempts.set(attempts.get() + 1);
            if attempts.get() == 1 {
                Err(AdapterError::timeout("transient close failure"))
            } else {
                Ok(())
            }
        },
        |_, _| Ok(()),
    );

    assert!(result.is_ok());
    assert_eq!(attempts.get(), 2);
    assert!(!session.cleanup_on_drop);
}

#[test]
fn explicit_close_returns_final_error_without_arming_drop_retry() {
    let mut session = NcSession {
        pid: 7,
        close_pending: true,
        previous_app: None,
        cleanup_on_drop: true,
    };
    let attempts = std::cell::Cell::new(0);

    let error = session
        .close_with(
            |_| {
                attempts.set(attempts.get() + 1);
                Err(AdapterError::timeout(format!(
                    "close attempt {} failed",
                    attempts.get()
                )))
            },
            |_, _| Ok(()),
        )
        .unwrap_err();

    assert_eq!(attempts.get(), 2);
    assert!(error.message.contains("attempt 2"));
    assert!(!session.cleanup_on_drop);
}

#[test]
fn partial_open_failure_closes_center_and_restores_previous_app() {
    let previous = ProcessIdentity::new(9_u32, "instance");
    let mut close_attempts = 0;
    let mut restore_attempts = 0;

    let result = NcSession::open_with(
        Some(previous.clone()),
        Deadline::after(0).unwrap(),
        NcSessionOps {
            open: |_| Ok(()),
            wait_until_ready: |_| Err(AdapterError::timeout("readiness failed")),
            close: |deadline| {
                assert!(!deadline.is_expired());
                close_attempts += 1;
                Ok(())
            },
            reactivate: |app, deadline| {
                assert_eq!(app, &previous);
                assert!(!deadline.is_expired());
                restore_attempts += 1;
                Ok(())
            },
        },
    );
    let error = match result {
        Ok(_) => panic!("readiness failure must be preserved"),
        Err(error) => error,
    };

    assert_eq!(error.code, ErrorCode::Timeout);
    assert_eq!(close_attempts, 1);
    assert_eq!(restore_attempts, 1);
}

#[test]
fn close_delay_does_not_consume_focus_restoration_budget() {
    let mut session = NcSession {
        pid: 7,
        close_pending: true,
        previous_app: Some(ProcessIdentity::new(9_u32, "instance")),
        cleanup_on_drop: false,
    };
    let mut restore_attempted = false;
    let close_deadline = std::cell::Cell::new(None);

    session
        .cleanup_with(
            |deadline| {
                close_deadline.set(Some(deadline));
                std::thread::sleep(std::time::Duration::from_millis(200));
                Err(AdapterError::timeout("close timed out"))
            },
            |_, deadline| {
                restore_attempted = true;
                assert_ne!(Some(deadline), close_deadline.get());
                assert!(!deadline.is_expired());
                Ok(())
            },
        )
        .expect_err("close failure must remain visible");

    assert!(restore_attempted);
    assert!(session.previous_app.is_none());
    session.close_pending = false;
}
