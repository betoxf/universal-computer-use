use super::*;
use crate::{AdapterError, AppError, ErrorCode, ErrorPayload, RetryDisposition};

fn focus_restoration_failure() -> AdapterError {
    AdapterError::timeout("Could not restore focus through accessibility")
        .with_suggestion("Refresh the target and retry")
        .with_disposition(DeliverySemantics::not_delivered())
}

#[test]
fn canonical_json_roundtrips() {
    for semantics in [
        DeliverySemantics::unknown(),
        DeliverySemantics::not_delivered(),
        DeliverySemantics::uncertain(),
        DeliverySemantics::delivered_unverified(),
        DeliverySemantics::delivered_verified(),
    ] {
        let value = serde_json::to_value(semantics).unwrap();
        assert_eq!(
            serde_json::from_value::<DeliverySemantics>(value).unwrap(),
            semantics
        );
    }
}

#[test]
fn impossible_retry_safe_delivery_is_rejected() {
    for disposition in [
        serde_json::json!({
            "delivery": "delivered_unverified",
            "retry": "safe",
        }),
        serde_json::json!({
            "delivery": "delivered_verified",
            "retry": "safe",
        }),
    ] {
        let error = serde_json::from_value::<DeliverySemantics>(disposition).unwrap_err();
        assert!(error.to_string().contains("inconsistent"));
    }
}

#[test]
fn merged_reports_not_delivered_when_nothing_was_sent() {
    assert_eq!(
        DeliverySemantics::merged(0, &[DeliverySemantics::not_delivered()]),
        DeliverySemantics::not_delivered()
    );
    assert_eq!(
        DeliverySemantics::merged(0, &[]),
        DeliverySemantics::not_delivered()
    );
}

#[test]
fn merged_reports_unverified_when_any_failure_may_have_been_sent() {
    for failure in [
        DeliverySemantics::unknown(),
        DeliverySemantics::uncertain(),
        DeliverySemantics::delivered_unverified(),
        DeliverySemantics::delivered_verified(),
    ] {
        assert_eq!(
            DeliverySemantics::merged(0, &[failure]),
            DeliverySemantics::delivered_unverified()
        );
        assert_eq!(
            DeliverySemantics::merged(
                1,
                &[
                    DeliverySemantics::not_delivered(),
                    DeliverySemantics::not_delivered(),
                    failure,
                ]
            ),
            DeliverySemantics::delivered_unverified()
        );
    }
}

#[test]
fn merged_reports_verified_when_every_entry_was_dismissed() {
    assert_eq!(
        DeliverySemantics::merged(2, &[]),
        DeliverySemantics::delivered_verified()
    );
}

#[test]
fn merged_reports_verified_for_partial_batch_with_unsent_failures() {
    let merged = DeliverySemantics::merged(
        1,
        &[
            DeliverySemantics::not_delivered(),
            DeliverySemantics::not_delivered(),
        ],
    );
    assert_eq!(merged, DeliverySemantics::delivered_verified());
    assert_eq!(
        merged.retry(),
        crate::RetryDisposition::Unsafe,
        "a re-run captures a fresh listing and can dismiss new arrivals"
    );
}

#[test]
fn at_least_orders_the_whole_lattice_and_never_lowers_a_disposition() {
    let lattice = [
        DeliverySemantics::unknown(),
        DeliverySemantics::not_delivered(),
        DeliverySemantics::uncertain(),
        DeliverySemantics::delivered_unverified(),
        DeliverySemantics::delivered_verified(),
    ];

    for (position, disposition) in lattice.iter().enumerate() {
        for (floor_position, floor) in lattice.iter().enumerate() {
            assert_eq!(
                disposition.at_least(*floor),
                lattice[position.max(floor_position)],
                "{disposition:?} raised to {floor:?}"
            );
        }
    }
}

#[test]
fn a_completed_mutation_stays_unsafe_to_retry_when_cleanup_fails() {
    let error = DeliverySemantics::merge_session_cleanup(
        Ok::<_, AdapterError>("dismissed"),
        Err(focus_restoration_failure()),
        |_| DeliverySemantics::delivered_verified(),
    )
    .expect_err("the cleanup failure is still reported");

    assert_eq!(error.code, ErrorCode::Timeout);
    assert_eq!(error.disposition, DeliverySemantics::delivered_verified());

    let payload = ErrorPayload::from_app_error(&AppError::Adapter(error));
    assert_eq!(payload.disposition.retry(), RetryDisposition::Unsafe);
    assert!(
        payload.recovery.is_none(),
        "a completed mutation must not advertise a safe retry"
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
fn a_completed_read_stays_safe_to_retry_when_cleanup_fails() {
    let error = DeliverySemantics::merge_session_cleanup(
        Ok::<_, AdapterError>(vec!["notification"]),
        Err(focus_restoration_failure()),
        |_| DeliverySemantics::not_delivered(),
    )
    .expect_err("the cleanup failure is still reported");

    assert_eq!(error.disposition, DeliverySemantics::not_delivered());
    assert_eq!(error.disposition.retry(), RetryDisposition::Safe);
    assert_eq!(
        error.suggestion.as_deref(),
        Some("Refresh the target and retry"),
        "a retry-safe read keeps its own teardown advice"
    );
}

#[test]
fn the_floor_rises_from_the_completed_value_and_never_lowers_cleanup_evidence() {
    let error = DeliverySemantics::merge_session_cleanup(
        Ok::<_, AdapterError>((0_usize, 2_usize)),
        Err(focus_restoration_failure()),
        |(dismissed, failures)| {
            if *failures > 0 {
                DeliverySemantics::delivered_unverified()
            } else if *dismissed > 0 {
                DeliverySemantics::delivered_verified()
            } else {
                DeliverySemantics::not_delivered()
            }
        },
    )
    .expect_err("the cleanup failure is still reported");

    assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());

    let already_stronger =
        DeliverySemantics::merge_session_cleanup(
            Ok::<_, AdapterError>("listed"),
            Err(focus_restoration_failure()
                .with_disposition(DeliverySemantics::delivered_unverified())),
            |_| DeliverySemantics::not_delivered(),
        )
        .expect_err("the cleanup failure is still reported");

    assert_eq!(
        already_stronger.disposition,
        DeliverySemantics::delivered_unverified()
    );
    assert!(
        !already_stronger
            .suggestion
            .as_deref()
            .unwrap_or_default()
            .to_lowercase()
            .contains("retry"),
        "cleanup evidence that is already retry-unsafe also loses its retry advice"
    );
}

#[test]
fn merge_session_cleanup_reports_the_operations_own_error_unchanged() {
    let operation = AdapterError::new(ErrorCode::ElementNotFound, "operation failed");
    let cleanup = focus_restoration_failure();

    let with_clean_shutdown =
        DeliverySemantics::merge_session_cleanup::<()>(Err(operation), Ok(()), |_| {
            DeliverySemantics::delivered_verified()
        })
        .expect_err("the operation error survives");
    assert_eq!(with_clean_shutdown.code, ErrorCode::ElementNotFound);
    assert_eq!(
        with_clean_shutdown.disposition,
        DeliverySemantics::unknown()
    );

    let with_failed_cleanup = DeliverySemantics::merge_session_cleanup::<()>(
        Err(AdapterError::new(
            ErrorCode::ElementNotFound,
            "operation failed",
        )),
        Err(cleanup),
        |_| DeliverySemantics::delivered_verified(),
    )
    .expect_err("the operation error wins over the cleanup error");
    assert_eq!(with_failed_cleanup.code, ErrorCode::ElementNotFound);
}
