//! Finish rules for an action result that already carries echo evidence.

use crate::tree::value_matches::normalize_text;
use crate::typing::EchoStatus;
use crate::{
    Action, ActionResult,
    adapter::{NativeHandle, PlatformAdapter},
};

pub(super) fn finish_if_echo(
    result: ActionResult,
    action: &Action,
    adapter: &dyn PlatformAdapter,
    handle: &NativeHandle,
    deadline: crate::Deadline,
) -> std::ops::ControlFlow<ActionResult, ActionResult> {
    use std::ops::ControlFlow::{Break, Continue};
    match result.typing_evidence {
        Some(EchoStatus::Confirmed) => Break(confirmed(result, action, adapter, handle, deadline)),
        Some(EchoStatus::Contradicted) => Break(contradicted(result)),
        Some(EchoStatus::Unavailable) => Break(unavailable(result)),
        _ => Continue(result),
    }
}

fn confirmed(
    mut result: ActionResult,
    action: &Action,
    adapter: &dyn PlatformAdapter,
    handle: &NativeHandle,
    deadline: crate::Deadline,
) -> ActionResult {
    if result.post_state.is_none() {
        if let Ok(observed) = adapter.get_live_element(handle, deadline) {
            result.post_state = Some(observed.state);
        }
    }
    if let (Action::TypeText(text), Some(value)) = (
        action,
        result
            .post_state
            .as_ref()
            .and_then(|state| state.value.as_deref()),
    ) {
        if !text.is_empty() && !normalize_text(value).contains(normalize_text(text).as_ref()) {
            return contradicted(result);
        }
    }
    result = result.with_verified_delivery();
    let details = result.details.get_or_insert_with(|| serde_json::json!({}));
    if let Some(details) = details.as_object_mut() {
        details.insert("verification_scope".into(), "element_value".into());
        details.insert("application_commit".into(), "not_verified".into());
        details.remove("verification_reason");
    }
    result
}

fn contradicted(mut result: ActionResult) -> ActionResult {
    result = result.with_unverified_delivery();
    let details = result.details.get_or_insert_with(|| serde_json::json!({}));
    if let Some(details) = details.as_object_mut() {
        details.insert("verification_scope".into(), "unavailable".into());
        details.insert(
            "verification_reason".into(),
            "postcondition_mismatch".into(),
        );
        details.insert("application_commit".into(), "not_verified".into());
    }
    result
}

fn unavailable(mut result: ActionResult) -> ActionResult {
    result = result.with_unverified_delivery();
    let details = result.details.get_or_insert_with(|| serde_json::json!({}));
    if let Some(details) = details.as_object_mut() {
        details.insert("verification_scope".into(), "unavailable".into());
        details.insert("verification_reason".into(), "insufficient_evidence".into());
        details.insert("application_commit".into(), "not_verified".into());
    }
    result
}

#[cfg(test)]
#[path = "post_action_typing_tests.rs"]
mod tests;
