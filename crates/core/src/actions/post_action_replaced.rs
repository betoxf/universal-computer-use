use super::verification_error;
use crate::{ActionResult, AdapterError, DeliverySemantics};

/// A delivered write whose target is gone at the read-back is not a failed
/// write: the application committed it and replaced the element. Any other
/// read failure, and any result that delivered nothing, stays an error.
pub(super) fn target_replaced_or_error(
    mut result: ActionResult,
    error: AdapterError,
) -> Result<ActionResult, AdapterError> {
    let delivered = result.disposition() != DeliverySemantics::not_delivered();
    if error.code != crate::ErrorCode::StaleRef || !delivered {
        return Err(verification_error(&result, None, error));
    }
    result = result.with_unverified_delivery();
    let details = result.details.get_or_insert_with(|| serde_json::json!({}));
    if let Some(details) = details.as_object_mut() {
        details.insert("verification_scope".into(), "unavailable".into());
        details.insert(
            "verification_reason".into(),
            "target_replaced_after_action".into(),
        );
        details.insert("application_commit".into(), "not_verified".into());
    }
    Ok(result)
}
