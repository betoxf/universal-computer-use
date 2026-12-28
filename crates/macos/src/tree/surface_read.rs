use agent_desktop_core::{AdapterError, Deadline, ErrorCode};

pub(crate) fn elements(
    element: &super::AXElement,
    attribute: &str,
    deadline: Deadline,
) -> Result<Vec<super::AXElement>, AdapterError> {
    elements_with_reader(attribute, deadline, |attribute| {
        super::query::child_read::read_attribute_children(
            element,
            attribute,
            agent_desktop_core::ObservationBudget::default().max_children_per_node,
            deadline,
        )
    })
}

/// Up to `limit` children the element answered with. A list cut at `limit` is
/// not a failure, because the caller asked for a bounded window, but a source
/// that did not answer is an error: an unreadable list is never an empty one.
pub(crate) fn answered_elements_bounded(
    element: &super::AXElement,
    attribute: &str,
    limit: usize,
    deadline: Deadline,
) -> Result<Vec<super::AXElement>, AdapterError> {
    bounded_with_reader(attribute, deadline, |attribute| {
        super::query::child_read::read_attribute_children(element, attribute, limit, deadline)
    })
}

/// One resilient child read, before any caller-specific judgment of it: a
/// permission failure and an invalid element are reported as they are.
fn read_children(
    attribute: &str,
    deadline: Deadline,
    read_attribute: impl FnMut(&str) -> super::query::child_read::ChildRead,
) -> Result<super::query::child_read::ChildRead, AdapterError> {
    let read = super::query::child_source::read_resilient(&[attribute], deadline, read_attribute);
    if read.status.api_disabled {
        return Err(map_error(attribute, accessibility_sys::kAXErrorAPIDisabled));
    }
    ensure_before_deadline(deadline)?;
    if read.status.invalid_element {
        return Err(map_error(
            attribute,
            accessibility_sys::kAXErrorInvalidUIElement,
        ));
    }
    Ok(read)
}

fn bounded_with_reader(
    attribute: &str,
    deadline: Deadline,
    read_attribute: impl FnMut(&str) -> super::query::child_read::ChildRead,
) -> Result<Vec<super::AXElement>, AdapterError> {
    let read = read_children(attribute, deadline, read_attribute)?;
    if !read.complete || !read.answered() {
        return Err(AdapterError::new(
            ErrorCode::AppUnresponsive,
            format!("Accessibility source did not answer for {attribute}"),
        )
        .with_details(serde_json::json!({
            "kind": "surface_array_unavailable",
            "attribute": attribute,
            "answered": read.answered(),
        }))
        .with_disposition(agent_desktop_core::DeliverySemantics::not_delivered()));
    }
    Ok(read.elements)
}

fn elements_with_reader(
    attribute: &str,
    deadline: Deadline,
    read_attribute: impl FnMut(&str) -> super::query::child_read::ChildRead,
) -> Result<Vec<super::AXElement>, AdapterError> {
    let read = read_children(attribute, deadline, read_attribute)?;
    if !read.complete || read.truncated() {
        return Err(AdapterError::new(
            ErrorCode::AppUnresponsive,
            format!("Accessibility surface read was incomplete for {attribute}"),
        )
        .with_details(serde_json::json!({
            "kind": "surface_array_incomplete",
            "retryable": !read.complete
                && read.total_count <= agent_desktop_core::ObservationBudget::default().max_children_per_node
                && (read.status.count_changed || read.status.health.cannot_complete > 0),
            "attribute": attribute,
            "complete": false,
            "total_count": read.total_count,
            "loaded_count": read.elements.len(),
            "count_changed": read.status.count_changed,
            "ax_error": native_ax_error(
                read.status.api_disabled,
                read.status.invalid_element,
                read.status.health.cannot_complete,
            ),
            "read_health": read.status.health,
        })));
    }
    Ok(read.elements)
}

fn native_ax_error(api_disabled: bool, invalid_element: bool, cannot_complete: u64) -> Option<i32> {
    if api_disabled {
        Some(accessibility_sys::kAXErrorAPIDisabled)
    } else if invalid_element {
        Some(accessibility_sys::kAXErrorInvalidUIElement)
    } else if cannot_complete > 0 {
        Some(accessibility_sys::kAXErrorCannotComplete)
    } else {
        None
    }
}

pub(crate) fn element(
    source: &super::AXElement,
    attribute: &str,
    deadline: Deadline,
) -> Result<Option<super::AXElement>, AdapterError> {
    prepare(source, deadline)?;
    finish(
        super::properties::attributes::copy_element_attr_result(source, attribute, deadline),
        attribute,
        deadline,
    )
}

pub(crate) fn string(
    element: &super::AXElement,
    attribute: &str,
    deadline: Deadline,
) -> Result<Option<String>, AdapterError> {
    prepare(element, deadline)?;
    finish(
        super::properties::attributes::copy_string_attr_result(element, attribute, deadline),
        attribute,
        deadline,
    )
}

pub(crate) fn boolean(
    element: &super::AXElement,
    attribute: &str,
    deadline: Deadline,
) -> Result<Option<bool>, AdapterError> {
    prepare(element, deadline)?;
    finish(
        super::properties::attributes::copy_bool_attr_result(element, attribute, deadline),
        attribute,
        deadline,
    )
}

pub(crate) fn ensure_before_deadline(deadline: Deadline) -> Result<(), AdapterError> {
    if deadline.is_expired() {
        return Err(deadline_error());
    }
    Ok(())
}

/// The deadline a surface read must still have before it touches the element.
/// Every attribute read installs the element's messaging timeout itself, so a
/// read that installed one here first paid for a second round trip per
/// attribute instead of adding any protection.
pub(super) fn prepare(_element: &super::AXElement, deadline: Deadline) -> Result<(), AdapterError> {
    ensure_before_deadline(deadline)
}

pub(super) fn finish<T>(
    result: Result<Option<T>, i32>,
    attribute: &str,
    deadline: Deadline,
) -> Result<Option<T>, AdapterError> {
    if result
        .as_ref()
        .is_err_and(|error| *error == accessibility_sys::kAXErrorAPIDisabled)
    {
        return Err(map_error(attribute, accessibility_sys::kAXErrorAPIDisabled));
    }
    ensure_before_deadline(deadline)?;
    result.map_err(|error| map_error(attribute, error))
}

pub(crate) fn map_error(attribute: &str, error: i32) -> AdapterError {
    use accessibility_sys::{
        kAXErrorAPIDisabled, kAXErrorCannotComplete, kAXErrorIllegalArgument,
        kAXErrorInvalidUIElement,
    };

    let (code, suggestion) = if error == kAXErrorAPIDisabled {
        (
            ErrorCode::PermDenied,
            "Grant Accessibility permission, then retry",
        )
    } else if error == kAXErrorInvalidUIElement || error == kAXErrorIllegalArgument {
        (
            ErrorCode::StaleRef,
            "The element no longer exists. Run 'snapshot' to refresh, then retry with the updated ref.",
        )
    } else if error == kAXErrorCannotComplete {
        (
            ErrorCode::Timeout,
            "Retry after the application finishes updating its accessibility surfaces",
        )
    } else {
        (
            ErrorCode::ActionFailed,
            "Run 'snapshot' to read the current surfaces, then retry",
        )
    };
    AdapterError::new(
        code,
        format!("Accessibility surface read failed for {attribute}"),
    )
    .with_details(serde_json::json!({
        "attribute": attribute,
        "ax_error": error,
        "kind": "surface_read",
        "complete": false,
        "retryable": error == kAXErrorCannotComplete,
    }))
    .with_suggestion(suggestion)
}

fn deadline_error() -> AdapterError {
    AdapterError::timeout("Accessibility surface resolution exceeded its absolute deadline")
}

#[cfg(test)]
mod tests {
    use super::*;
    use accessibility_sys::{
        kAXErrorAPIDisabled, kAXErrorCannotComplete, kAXErrorInvalidUIElement,
    };

    #[test]
    fn classifier_preserves_permission_timeout_and_incomplete_observation() {
        assert_eq!(
            map_error("AXRole", kAXErrorAPIDisabled).code,
            ErrorCode::PermDenied
        );
        assert_eq!(
            map_error("AXRole", kAXErrorCannotComplete).code,
            ErrorCode::Timeout
        );
        assert_eq!(
            map_error("AXRole", kAXErrorInvalidUIElement).code,
            ErrorCode::StaleRef
        );
        let stale = map_error("AXRole", kAXErrorInvalidUIElement);
        let details = stale.details.unwrap();
        assert_eq!(details["complete"], false);
        assert_eq!(details["retryable"], false);
        assert_eq!(details["ax_error"], kAXErrorInvalidUIElement);
        assert_eq!(
            map_error("AXRole", accessibility_sys::kAXErrorIllegalArgument).code,
            ErrorCode::StaleRef
        );
        let suggestion = map_error("AXRole", kAXErrorInvalidUIElement)
            .suggestion
            .unwrap();
        assert!(suggestion.contains("snapshot"), "{suggestion}");
    }

    #[test]
    fn permission_failure_survives_expiry_but_success_never_does() {
        let expired = Deadline::after(0).unwrap();
        let permission = finish::<()>(Err(kAXErrorAPIDisabled), "AXRole", expired).unwrap_err();
        assert_eq!(permission.code, ErrorCode::PermDenied);
        assert_eq!(
            finish(Ok(Some(())), "AXRole", expired).unwrap_err().code,
            ErrorCode::Timeout
        );
        let permission = elements_with_reader("AXChildren", expired, |_| {
            let mut read = super::super::query::child_read::ChildRead::empty(false);
            read.status.api_disabled = true;
            read
        })
        .err()
        .expect("permission failure must reject the array read");
        assert_eq!(permission.code, ErrorCode::PermDenied);
        assert_eq!(
            elements_with_reader("AXChildren", expired, |_| {
                super::super::query::child_read::ChildRead::empty(true)
            })
            .err()
            .expect("expired deadline must reject the successful array read")
            .code,
            ErrorCode::Timeout
        );
    }

    #[test]
    fn a_bounded_read_refuses_a_source_that_did_not_answer() {
        let deadline = Deadline::after(60_000).unwrap();
        let error = bounded_with_reader("AXChildren", deadline, |_| {
            super::super::query::child_read::ChildRead::unanswered()
        })
        .err()
        .expect("an unanswered source is never an empty answer");
        assert_eq!(error.code, ErrorCode::AppUnresponsive);
        assert_eq!(error.details.unwrap()["kind"], "surface_array_unavailable");
        assert!(
            bounded_with_reader("AXChildren", deadline, |_| {
                let mut read = super::super::query::child_read::ChildRead::empty(true);
                read.total_count = 10;
                read
            })
            .expect("a bounded window may be shorter than the list")
            .is_empty()
        );
    }

    #[test]
    fn a_busy_read_is_retryable_while_a_terminal_one_is_not() {
        assert!(map_error("AXRole", kAXErrorCannotComplete).is_transient_incomplete_read());
        assert!(!map_error("AXRole", kAXErrorAPIDisabled).is_transient_incomplete_read());
        assert!(!map_error("AXRole", kAXErrorInvalidUIElement).is_transient_incomplete_read());
    }

    #[test]
    fn expired_deadline_fails_without_native_reads() {
        let error =
            ensure_before_deadline(Deadline::after(0).unwrap()).expect_err("expired deadline");

        assert_eq!(error.code, ErrorCode::Timeout);
    }

    #[test]
    fn native_ax_error_prioritizes_permission_over_other_signals() {
        assert_eq!(native_ax_error(true, true, 5), Some(kAXErrorAPIDisabled));
    }

    #[test]
    fn native_ax_error_reports_cannot_complete_when_reads_were_merely_busy() {
        assert_eq!(
            native_ax_error(false, false, 1),
            Some(kAXErrorCannotComplete)
        );
    }

    #[test]
    fn native_ax_error_is_absent_without_any_native_failure() {
        assert_eq!(native_ax_error(false, false, 0), None);
    }

    #[test]
    fn array_retryability_comes_from_native_transience_not_truncation() {
        for variant in 0..6 {
            let error = elements_with_reader("AXChildren", Deadline::after(1000).unwrap(), |_| {
                let mut read =
                    super::super::query::child_read::ChildRead::empty(matches!(variant, 2 | 5));
                match variant {
                    0 => read.status.health.cannot_complete = 1,
                    1 => read.status.count_changed = true,
                    2 | 4 | 5 => {
                        read.total_count = agent_desktop_core::ObservationBudget::default()
                            .max_children_per_node
                            + 1;
                        if variant >= 4 {
                            read.status.health.cannot_complete = 1;
                            read.status.count_changed = true;
                        }
                    }
                    _ => read.status.health.native_read_failures = 1,
                }
                if variant == 5 {
                    read.complete = false;
                    read.prefix_certain = false;
                }
                read
            })
            .err()
            .expect("incomplete array read must fail");
            assert_eq!(error.code, ErrorCode::AppUnresponsive);
            assert_eq!(error.is_transient_incomplete_read(), variant < 2);
            assert_eq!(error.permits_retry_by_default(), variant < 2);
        }
    }

    #[test]
    fn surface_read_recovers_transient_failure_before_reporting_missing_windows() {
        let mut calls = 0;
        let result =
            elements_with_reader("AXWindows", Deadline::after(60000).unwrap(), |attribute| {
                assert_eq!(attribute, "AXWindows");
                calls += 1;
                let mut read = super::super::query::child_read::ChildRead::empty(calls > 1);
                read.status.health.cannot_complete = u64::from(calls == 1);
                read
            });
        assert_eq!(calls, 2);
        assert!(result.unwrap().is_empty());
    }
}
