use agent_desktop_core::actions::TypingMode;
use agent_desktop_core::typing::{TypingDetails, TypingEvidence, TypingReport, execute};
use agent_desktop_core::{
    ActionRequest, ActionResult, ActionStep, AdapterError, Deadline, DeliverySemantics, ErrorCode,
    StepMechanism,
};

use crate::input::keyboard;
use crate::tree::AXElement;

pub(crate) fn execute_type(
    element: &AXElement,
    text: &str,
    request: &ActionRequest,
    deadline: Deadline,
) -> Result<ActionResult, AdapterError> {
    if !is_text_target(element, deadline)? {
        return Err(AdapterError::new(
            ErrorCode::ActionNotSupported,
            "Type requires a text field, secure text field, or combo box",
        ));
    }
    let headed = request.policy.is_headed();
    let focused = !headed && crate::actions::cell_editor::holds_focus(element, deadline)?;
    if crate::actions::echo_typing::should_echo(request.typing_mode, headed || focused) {
        return echo_type(element, text, request, deadline);
    }
    let step = if headed {
        crate::actions::physical_keyboard::type_text(element, text, request.policy, deadline)?;
        keyboard_step()
    } else if focused {
        crate::actions::background_keyboard::type_text(element, text, deadline)?;
        keyboard_step()
    } else {
        insert_selected_text(element, text, deadline)?;
        semantic_step()
    };
    let result = ActionResult::from_execution(&request.action, vec![step]);
    if request.typing_mode == TypingMode::EchoPaced {
        let report = unavailable(usize::from(!text.is_empty()));
        return Ok(result.with_details(serde_json::json!({
            "typing": TypingDetails::from_report(&report),
        })));
    }
    Ok(result)
}

fn echo_type(
    element: &AXElement,
    text: &str,
    request: &ActionRequest,
    deadline: Deadline,
) -> Result<ActionResult, AdapterError> {
    keyboard::preflight_text(text, deadline)?;
    let result = ActionResult::from_execution(&request.action, vec![keyboard_step()]);
    let Some(mut target) = crate::actions::echo_typing::prepare(element, request.policy, deadline)?
    else {
        send_without_echo(element, text, request, deadline)?;
        return unavailable(sent_chunks(text)).apply(result);
    };
    let report = execute(text, deadline, &mut target).map_err(|error| target.annotate(error))?;
    if crate::actions::echo_typing::needs_blind_send(&report) {
        send_without_echo(element, text, request, deadline)
            .map_err(|error| target.annotate(error))?;
        return unavailable(sent_chunks(text)).apply(result);
    }
    report.apply(result)
}

fn send_without_echo(
    element: &AXElement,
    text: &str,
    request: &ActionRequest,
    deadline: Deadline,
) -> Result<(), AdapterError> {
    if request.policy.is_headed() {
        crate::actions::physical_keyboard::type_text(element, text, request.policy, deadline)
    } else {
        crate::actions::background_keyboard::type_text(element, text, deadline)
    }
}

fn sent_chunks(text: &str) -> usize {
    keyboard::text_chunks(text).map_or(1, |chunks| chunks.len())
}

fn unavailable(chunks: usize) -> TypingReport {
    TypingReport {
        chunks,
        confirmed_units: 0,
        p50_echo_ms: None,
        evidence: TypingEvidence::Unavailable,
    }
}

fn keyboard_step() -> ActionStep {
    ActionStep::succeeded(crate::actions::cell_editor::TYPE_LABEL)
        .with_mechanism(StepMechanism::PhysicalSynthetic)
        .with_verified(false)
}

fn semantic_step() -> ActionStep {
    ActionStep::succeeded("AXSelectedText")
        .with_mechanism(StepMechanism::SemanticApi)
        .with_verified(false)
}

fn insert_selected_text(
    element: &AXElement,
    text: &str,
    deadline: Deadline,
) -> Result<(), AdapterError> {
    prepare(element, deadline)?;
    write_selected_text(text, |attribute, value| {
        crate::actions::ax_helpers::set_ax_string_or_err(element, attribute, value, deadline)
    })?;
    if deadline.is_expired() {
        return Err(deadline
            .timeout_error()
            .with_details(serde_json::json!({ "operation": "AXSelectedText" }))
            .with_disposition(DeliverySemantics::delivered_unverified()));
    }
    Ok(())
}

fn write_selected_text(
    text: &str,
    write: impl FnOnce(&str, &str) -> Result<(), AdapterError>,
) -> Result<(), AdapterError> {
    write("AXSelectedText", text)
}

fn is_text_target(element: &AXElement, deadline: Deadline) -> Result<bool, AdapterError> {
    prepare(element, deadline)?;
    let result =
        crate::tree::properties::attributes::copy_string_attr_result(element, "AXRole", deadline);
    if deadline.is_expired() {
        return Err(deadline.timeout_error());
    }
    let role = result.map_err(|error| {
        AdapterError::new(
            ErrorCode::ActionFailed,
            "Could not read keyboard target role",
        )
        .with_details(serde_json::json!({ "ax_error": error }))
    })?;
    Ok(takes_typed_text(role.as_deref()))
}

/// The roles whose element takes typed text when it holds the keyboard focus.
pub(crate) fn takes_typed_text(role: Option<&str>) -> bool {
    matches!(
        role,
        Some("AXTextField" | "AXTextArea" | "AXSecureTextField" | "AXComboBox")
    )
}

fn prepare(element: &AXElement, deadline: Deadline) -> Result<(), AdapterError> {
    crate::tree::properties::attributes::set_messaging_timeout(element, deadline)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    #[test]
    fn type_writes_the_current_selection_instead_of_the_whole_value() {
        let observed = RefCell::new(None);
        super::write_selected_text("inserted", |attribute, value| {
            observed.replace(Some((attribute.to_owned(), value.to_owned())));
            Ok(())
        })
        .unwrap();

        assert_eq!(
            observed.into_inner(),
            Some(("AXSelectedText".into(), "inserted".into()))
        );
    }
}
