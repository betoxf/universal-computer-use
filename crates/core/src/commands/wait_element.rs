use crate::{
    AppError,
    adapter::PlatformAdapter,
    commands::{
        helpers::load_ref_entry,
        wait_poll::{self, PollOutcome},
        wait_predicate, wait_timeout,
    },
    context::CommandContext,
    refs::ref_resolve_deadline::attempt_within_deadline,
    refs::resolve_attempt_outcome::ResolveAttemptOutcome,
};
use serde_json::{Value, json};

pub(crate) struct ElementWaitInput {
    pub(crate) ref_id: String,
    pub(crate) predicate: wait_predicate::ElementPredicate,
    pub(crate) timeout_ms: u64,
}

pub(crate) fn wait_for_element(
    input: ElementWaitInput,
    adapter: &dyn PlatformAdapter,
    context: &CommandContext,
) -> Result<Value, AppError> {
    let ElementWaitInput {
        ref_id,
        predicate,
        timeout_ms,
    } = input;
    let deadline = crate::Deadline::after(timeout_ms)?;
    let entry = load_ref_entry(&ref_id, context)?;
    let mut last_observed = json!(null);
    let mut expected_bounds_hash = None;

    wait_poll::PollLoop::clock(deadline).run(
        || match attempt_within_deadline(deadline, |slice| {
            crate::refs::resolve_saved_ref::resolve_saved_ref(adapter, &entry, slice, None)
        }) {
            ResolveAttemptOutcome::DeadlinePassed => PollOutcome::Timeout,
            ResolveAttemptOutcome::Resolved(handle) => match wait_predicate::observe(
                &entry,
                &handle,
                &predicate,
                adapter,
                deadline,
                crate::actionability::StabilityExpectation::strict_hash(expected_bounds_hash),
            ) {
                Ok(observed) => {
                    last_observed = observed;
                    if deadline.is_expired() {
                        return PollOutcome::Retry(Some(last_observed.clone()));
                    }
                    if let Some(observed) = last_observed
                        .get("observed_bounds_hash")
                        .and_then(Value::as_u64)
                    {
                        expected_bounds_hash = Some(observed);
                    }
                    if wait_predicate::satisfied(&predicate, &last_observed) {
                        let elapsed = deadline.elapsed().as_millis();
                        return PollOutcome::Ready(json!({
                            "found": true,
                            "ref": ref_id,
                            "predicate": predicate.name(),
                            "observed": last_observed,
                            "elapsed_ms": elapsed
                        }));
                    }
                    PollOutcome::Retry(Some(last_observed.clone()))
                }
                Err(err) if is_retryable_observe_error(&err) => {
                    last_observed = json!({
                        "error": err.code.as_str(),
                        "message": err.message,
                        "details": err.details
                    });
                    PollOutcome::Retry(Some(last_observed.clone()))
                }
                Err(err) => PollOutcome::Fatal(AppError::Adapter(err)),
            },
            ResolveAttemptOutcome::Failed(err) if err.is_explicitly_retryable() => {
                last_observed = json!({
                    "error": err.code.as_str(),
                    "message": err.message
                });
                PollOutcome::Retry(Some(last_observed.clone()))
            }
            ResolveAttemptOutcome::Failed(err) => PollOutcome::Fatal(AppError::Adapter(err)),
        },
        |last_observed| {
            wait_timeout::element(
                &ref_id,
                &predicate,
                timeout_ms,
                last_observed.unwrap_or(Value::Null),
            )
        },
    )
}

fn is_retryable_observe_error(error: &crate::AdapterError) -> bool {
    error.is_explicitly_retryable()
        || matches!(
            error.code,
            crate::ErrorCode::Timeout | crate::ErrorCode::ElementNotFound
        )
}
