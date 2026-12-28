use agent_desktop_core::{AdapterError, Deadline, DeliverySemantics, Rect};

use super::window_geometry_watch::{GeometryAxis, GeometryVerdict, GeometryWatch};

pub(crate) const TOLERANCE: f64 = 2.0;

pub(crate) fn wait_for_geometry(
    element: &crate::tree::AXElement,
    axis: GeometryAxis,
    expected: Rect,
    deadline: Deadline,
) -> Result<Option<Rect>, AdapterError> {
    let mut watch = GeometryWatch::new(axis, expected);
    let mut clamped = None;
    wait_until(deadline, || {
        let bounds = crate::tree::element_bounds::read_bounds_with_deadline(element, deadline)?;
        Ok(match bounds.map(|actual| watch.observe(actual)) {
            Some(GeometryVerdict::Reached) => true,
            Some(GeometryVerdict::Clamped(actual)) => {
                clamped = Some(actual);
                true
            }
            _ => false,
        })
    })?;
    Ok(clamped)
}

pub(crate) fn wait_for_minimized(
    element: &crate::tree::AXElement,
    expected: bool,
    deadline: Deadline,
) -> Result<(), AdapterError> {
    wait_until(deadline, || {
        Ok(crate::tree::surface_read::boolean(element, "AXMinimized", deadline)? == Some(expected))
    })
}

fn wait_until(
    deadline: Deadline,
    complete: impl FnMut() -> Result<bool, AdapterError>,
) -> Result<(), AdapterError> {
    let step = std::time::Duration::from_millis(10);
    let reached = deadline
        .poll_until(deadline.remaining(), step, complete, |read| match read {
            Ok(reached) => *reached,
            Err(error) => !error.is_transient_incomplete_read(),
        })
        .map_err(after_delivery)?;
    if reached {
        return Ok(());
    }
    Err(after_delivery(AdapterError::timeout(
        "Window operation did not reach its requested postcondition",
    )))
}

fn after_delivery(error: AdapterError) -> AdapterError {
    error.with_disposition(DeliverySemantics::delivered_unverified())
}

#[cfg(test)]
mod tests {
    use super::*;
    use accessibility_sys::{kAXErrorAPIDisabled, kAXErrorCannotComplete};

    fn generous_deadline() -> Deadline {
        Deadline::after(5_000).expect("deadline")
    }

    #[test]
    fn transient_read_errors_do_not_end_the_postcondition_poll() {
        let mut failures_left = 2;
        let mut reads = 0;
        let result = wait_until(generous_deadline(), || {
            reads += 1;
            if failures_left > 0 {
                failures_left -= 1;
                return Err(crate::tree::surface_read::map_error(
                    "AXMinimized",
                    kAXErrorCannotComplete,
                ));
            }
            Ok(true)
        });

        assert!(result.is_ok());
        assert_eq!(reads, 3);
    }

    #[test]
    fn terminal_read_errors_end_the_postcondition_poll_at_once() {
        let mut reads = 0;
        let error = wait_until(generous_deadline(), || {
            reads += 1;
            Err(crate::tree::surface_read::map_error(
                "AXMinimized",
                kAXErrorAPIDisabled,
            ))
        })
        .expect_err("terminal error");

        assert_eq!(reads, 1);
        assert_eq!(error.disposition, DeliverySemantics::delivered_unverified());
    }
}
