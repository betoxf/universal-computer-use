use std::time::Duration;

use serde_json::json;

use crate::{
    ActionRequest, AdapterError, Deadline, DeliverySemantics, ErrorCode, NativeHandle,
    ref_action::ref_action_context::RefActionContext,
    ref_action::ref_action_poll_state::RefActionPollState,
    ref_action::ref_action_wait_context::RefActionWaitContext,
    ref_action::ref_action_wait_evidence::{failed_check, should_scroll_after_preflight},
    ref_action::ref_action_wait_support::{trace_resolve_error, trace_resolve_ok},
    ref_action::{ResolvedRefAction, into_adapter_error, preflight_resolved},
    refs::ref_landing::RefLanding,
    refs::ref_resolve_deadline::attempt_within_deadline,
    refs::resolve_attempt_outcome::ResolveAttemptOutcome,
    wait::deadline::{POLL_INTERVAL, STABILITY_POLL_INTERVAL},
};

/// Waits until the target looks actionable and returns the counters and the
/// handle it proved. This loop runs *before* the interaction lease is taken,
/// because the lease is a cross-process lock and holding it for the whole wait
/// budget, or for a slow whole-window read, would serialize every
/// agent-desktop process on the machine. It lands the ref provisionally while
/// it waits, then counts the live matches once, when the target looks
/// actionable, so an action pays for one whole-window read, outside the lease.
/// Dispatch confirms the handle under the lease with a read of that element
/// alone, and that confirmation is the correctness boundary. A headed action
/// that focuses a window first hands no handle on: the focus can change what
/// the window shows, so dispatch resolves after it, under the lease.
pub(crate) fn execute_poll_loop(
    context: RefActionWaitContext<'_>,
    request: &ActionRequest,
    deadline: Deadline,
) -> Result<(RefActionPollState, Option<NativeHandle>), AdapterError> {
    let mut state = RefActionPollState {
        expected_bounds_hash: context
            .entry
            .geometry
            .bounds_hash
            .filter(|_| request.policy == crate::InteractionPolicy::headless()),
        ..Default::default()
    };
    loop {
        state.resolve_attempts = state.resolve_attempts.saturating_add(1);
        let counted = std::cell::Cell::new(false);
        let landing = std::cell::Cell::new(RefLanding::Original);
        match attempt_within_deadline(deadline, |slice| {
            crate::refs::resolve_saved_ref::saved_ref_landing::land_saved_ref_counted(
                context.adapter,
                context.entry,
                slice,
            )
            .map(|(handle, was_counted, how)| {
                counted.set(was_counted);
                landing.set(how);
                handle
            })
        }) {
            ResolveAttemptOutcome::DeadlinePassed => return Err(timeout(&state, deadline)),
            ResolveAttemptOutcome::Failed(error) => {
                handle_resolve_failure(
                    context,
                    &mut state,
                    crate::ref_action::mark_pre_dispatch_resolution_failure(error),
                    deadline,
                )?;
            }
            ResolveAttemptOutcome::Resolved(landed) => {
                let mut handle = landed;
                trace_resolve_ok(context.context, context.ref_id);
                state.note_resolved();
                ensure_before_deadline(deadline, &state)?;
                let proof_entry = (landing.get() == RefLanding::Replacement)
                    .then(|| crate::ref_action::capture_proof_entry(context.entry));
                let judged = RefActionWaitContext {
                    entry: proof_entry.as_ref().unwrap_or(context.entry),
                    ..context
                };
                let target =
                    ResolvedRefAction::new(RefActionContext::new(judged, deadline), &handle);
                state.preflight_attempts = state.preflight_attempts.saturating_add(1);
                if let Err(error) = preflight_resolved(&target, request, state.stability()) {
                    let error = into_adapter_error(error);
                    let focus_pending =
                        request.headed_focus().is_some() && failed_check(&error, "receives_events");
                    let scroll_can_help = should_scroll_after_preflight(request, &error)
                        && !failed_check(&error, "enabled");
                    if !focus_pending && !scroll_can_help {
                        if let Some(refusal) =
                            inactive_app_refusal(context, request, &error, deadline)
                        {
                            return Err(state.attach_error_metrics(refusal));
                        }
                        handle_actionability_failure(&mut state, error, deadline)?;
                        continue;
                    }
                }
                ensure_before_deadline(deadline, &state)?;
                let focus_first = request.headed_focus().is_some();
                if !counted.get() && !focus_first {
                    match attempt_within_deadline(deadline, |slice| {
                        crate::refs::resolve_saved_ref::resolve_saved_ref(
                            context.adapter,
                            context.entry,
                            slice,
                            None,
                        )
                    }) {
                        ResolveAttemptOutcome::DeadlinePassed => {
                            return Err(timeout(&state, deadline));
                        }
                        ResolveAttemptOutcome::Failed(error) => {
                            handle_resolve_failure(
                                context,
                                &mut state,
                                crate::ref_action::mark_pre_dispatch_resolution_failure(error),
                                deadline,
                            )?;
                            continue;
                        }
                        ResolveAttemptOutcome::Resolved(counted_handle) => {
                            handle = counted_handle;
                        }
                    }
                }
                return Ok((state, (!focus_first).then_some(handle)));
            }
        }
    }
}

fn handle_actionability_failure(
    state: &mut RefActionPollState,
    error: AdapterError,
    deadline: Deadline,
) -> Result<(), AdapterError> {
    if is_permanent_actionability_error(&error.code) || !error.permits_retry_by_default() {
        return Err(error);
    }
    if error.code == ErrorCode::Timeout && deadline.is_expired() {
        return Err(timeout(state, deadline));
    }
    let stability_changed = failed_check(&error, "stable");
    state.record_preflight_error(&error);
    ensure_before_deadline(deadline, state)?;
    deadline.pause(if stability_changed {
        STABILITY_POLL_INTERVAL
    } else {
        POLL_INTERVAL
    });
    Ok(())
}

fn handle_resolve_failure(
    context: RefActionWaitContext<'_>,
    state: &mut RefActionPollState,
    error: AdapterError,
    deadline: Deadline,
) -> Result<(), AdapterError> {
    if error.code == ErrorCode::StaleRef
        && error
            .details
            .as_ref()
            .and_then(|details| details.get("complete"))
            .and_then(serde_json::Value::as_bool)
            == Some(true)
    {
        trace_resolve_error(context.context, context.ref_id, &error);
        return Err(error);
    }
    if !error.is_retryable_resolution_failure() {
        trace_resolve_error(context.context, context.ref_id, &error);
        return Err(error);
    }
    state.saw_ambiguity |= error.code == ErrorCode::AmbiguousTarget;
    state.record_resolve_error(&error);
    deadline.pause(POLL_INTERVAL);
    Ok(())
}

fn ensure_before_deadline(
    deadline: Deadline,
    state: &RefActionPollState,
) -> Result<(), AdapterError> {
    if deadline.is_expired() {
        return Err(timeout(state, deadline));
    }
    Ok(())
}

pub(crate) fn is_permanent_error(code: &ErrorCode) -> bool {
    matches!(
        code,
        ErrorCode::PermDenied
            | ErrorCode::AppNotFound
            | ErrorCode::ActionNotSupported
            | ErrorCode::InvalidArgs
            | ErrorCode::PolicyDenied
            | ErrorCode::Internal
    )
}

fn is_permanent_actionability_error(code: &ErrorCode) -> bool {
    is_permanent_error(code) || matches!(code, ErrorCode::StaleRef | ErrorCode::AmbiguousTarget)
}

fn timeout(state: &RefActionPollState, deadline: Deadline) -> AdapterError {
    if state.only_live_read_incomplete() {
        return live_read_incomplete(state, deadline);
    }
    if let Some(error) = state.settled_identity_error() {
        return settled_identity(error, state, deadline);
    }
    let mut details = json!({
        "kind": "actionability_timeout",
        "timeout_ms": deadline.timeout_ms(),
        "elapsed_ms": deadline.elapsed().as_millis(),
    });
    if let Some(last_report) = state.last_report.clone()
        && let Some(object) = details.as_object_mut()
    {
        object.insert("last_report".into(), last_report);
    }
    if state.saw_ambiguity
        && let Some(object) = details.as_object_mut()
    {
        object.insert("transient_ambiguity".into(), true.into());
    }
    let mut error =
        AdapterError::timeout("Target did not become actionable within the wait budget")
            .with_details(details)
            .with_disposition(crate::DeliverySemantics::not_delivered());
    if state.target_stayed_disabled() {
        error = error.with_suggestion(
            "The target stayed disabled and nothing was sent. Waiting longer does not enable it: change the app state that disables it (for example fill a required field), then take a fresh snapshot and retry.",
        );
    }
    error
}

fn settled_identity(
    error: &AdapterError,
    state: &RefActionPollState,
    deadline: Deadline,
) -> AdapterError {
    let mut settled = error.clone();
    let mut details = settled.details.take().unwrap_or_else(|| json!({}));
    match details.as_object_mut() {
        Some(object) => {
            object.insert("elapsed_ms".into(), json!(deadline.elapsed().as_millis()));
            if state.saw_ambiguity {
                object.insert("transient_ambiguity".into(), true.into());
            }
        }
        None => {
            details = json!({
                "error_details": details,
                "elapsed_ms": deadline.elapsed().as_millis(),
            });
        }
    }
    settled.details = Some(details);
    settled
}

fn live_read_incomplete(state: &RefActionPollState, deadline: Deadline) -> AdapterError {
    let report = state
        .last_report
        .as_ref()
        .and_then(|last| last.get("report"));
    let stats = report.and_then(|report| report.get("query_stats"));
    AdapterError::new(
        ErrorCode::ActionFailed,
        "Live reads were incomplete before actionability could be determined",
    )
    .with_suggestion("Re-snapshot the window and act on a fresh ref once live reads are complete.")
    .with_details(json!({
        "kind": "live_read_incomplete",
        "retryable": false,
        "timeout_ms": deadline.timeout_ms(),
        "elapsed_ms": deadline.elapsed().as_millis(),
        "native_read_failures": stats
            .and_then(|stats| stats.pointer("/reads/native_read_failures"))
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0),
        "nodes_visited": stats
            .and_then(|stats| stats.pointer("/traversal/nodes_visited"))
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0),
        "last_report": state.last_report,
    }))
    .with_disposition(crate::DeliverySemantics::not_delivered())
}

#[cfg(test)]
pub(crate) fn timeout_with_last_report(last_report: serde_json::Value) -> AdapterError {
    let deadline = Deadline::after(1).expect("test deadline");
    timeout(
        &RefActionPollState {
            last_report: Some(last_report),
            ..Default::default()
        },
        deadline,
    )
}

#[cfg(test)]
#[path = "ref_action_poll_tests.rs"]
mod tests;

/// How long a disabled target may stay disabled before the application is
/// asked whether it is in the background. A control that a prior step just
/// enabled flips within this time, so the grace keeps that sequence working.
const DISABLED_GRACE: Duration = Duration::from_millis(1_000);

/// Whether a target that stays disabled should be refused because its
/// application is not active. Only headless actions qualify: a headed action
/// brings the window forward before it reads the target.
fn refuses_inactive_app(
    headed: bool,
    enabled_failed: bool,
    elapsed: Duration,
    frontmost: impl FnOnce() -> Option<bool>,
) -> bool {
    !headed && enabled_failed && elapsed >= DISABLED_GRACE && frontmost() == Some(false)
}

fn inactive_app_refusal(
    context: RefActionWaitContext<'_>,
    request: &ActionRequest,
    error: &AdapterError,
    deadline: Deadline,
) -> Option<AdapterError> {
    refuses_inactive_app(
        request.policy.is_headed(),
        failed_check(error, "enabled"),
        deadline.elapsed(),
        || {
            context
                .adapter
                .app_is_frontmost(context.entry.process.pid.get(), deadline)
        },
    )
    .then(inactive_app_error)
}

fn inactive_app_error() -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionFailed,
        "The target is disabled while its application is in the background",
    )
    .with_details(json!({
        "kind": "target_disabled_app_inactive",
        "physical_delivery_started": false,
    }))
    .with_disposition(DeliverySemantics::not_delivered())
    .with_suggestion(format!(
        "Some applications disable commands such as Save until they are the active application, and waiting does not enable them. {} If the application is already active, change the state that disables the target, then take a fresh snapshot.",
        crate::headed_mode_suggestion("brings the application forward before it acts")
    ))
}
