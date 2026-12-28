use agent_desktop_core::{Action, ActionResult, ActionStep, AdapterError};

use super::call::Target;
use super::dispatch::has_no_verb;
use super::select::select_route::{Pointer, already_satisfied, pointer_required_for};
use super::toggle_state::{
    Flag, action_for, guard_role, read_flag, settle_flag, unread_state_refusal,
};
use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};

pub(super) fn click_until_flag(
    action: &Action,
    wanted: bool,
    current: Flag,
    click: impl FnOnce() -> Result<Vec<ActionStep>, AdapterError>,
    settle: impl FnOnce() -> Flag,
) -> Result<ActionResult, AdapterError> {
    if current == Flag::Unknown {
        return Err(unread_state_refusal());
    }
    if current.is_wanted(wanted) {
        return Ok(already_satisfied(action.name()));
    }
    let mut steps = click()?;
    let after = settle();
    let verified = after.is_wanted(wanted);
    if let Some(last) = steps.last_mut() {
        last.verified = Some(verified).filter(|proved| *proved);
    }
    let result = ActionResult::delivered_unverified(action.name()).with_steps(steps);
    Ok(if verified {
        result.with_verified_delivery()
    } else {
        result
    })
}

pub(super) fn toggle_by_pointer(
    target: &Target<'_>,
    desired: Option<bool>,
    pointer: &dyn Pointer,
) -> Result<ActionResult, AdapterError> {
    let action = action_for(desired);
    let view = target.view()?;
    guard_role(view.role(), &action)?;
    let current = read_flag(&view)?;
    let wanted = desired.unwrap_or(current == Flag::Off);
    click_until_flag(
        &action,
        wanted,
        current,
        || pointer.click(target.element),
        || settle_flag(target, wanted),
    )
}

/// The refusal of a headless toggle the element offers no verb for. Where a
/// headed click can carry it the policy refuses it; elsewhere the refusal is
/// kept.
pub(super) fn headless_refusal(error: AdapterError, session: &SessionCapabilities) -> AdapterError {
    if !(has_no_verb(&error) && matches!(session.desktop(), DesktopTransport::X11Native(_))) {
        return error;
    }
    pointer_required_for(
        "Only a pointer click changes this element, which the interaction policy does not allow",
        agent_desktop_core::headed_mode_suggestion("moves the pointer to click the element on X11"),
    )
}

#[cfg(test)]
#[path = "toggle_pointer_tests.rs"]
mod tests;
