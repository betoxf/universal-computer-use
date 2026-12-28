//! Click on a button whose only declared behavior is ExpandCollapse.
//!
//! Such a button has no Invoke pattern, so the generic click chain falls to
//! `LegacyIAccessible.DoDefaultAction`. Chromium accepts that call for a
//! popover invoker or a `<summary>` and changes nothing, which leaves the
//! caller with an unverified click that had no effect. Toggling the declared
//! ExpandCollapse state is the click's meaning for these buttons, and the
//! disclosure chain verifies the new state.

use crate::actions::disclosure::ExpandKind;

/// The state a click on a button with no Invoke toggles to: expand a
/// collapsed one, collapse an expanded one, nothing for any other state.
pub(crate) fn toggle_goal(state: Option<ExpandKind>) -> Option<bool> {
    match state {
        Some(ExpandKind::Collapsed) => Some(true),
        Some(ExpandKind::Expanded) => Some(false),
        _ => None,
    }
}

/// The goal of a disclosure click, read only for a button the caller found
/// without Invoke.
#[cfg(target_os = "windows")]
pub(crate) fn disclosure_goal(
    element: &crate::tree::element::UIAElement,
    invoke: bool,
) -> Option<bool> {
    use crate::tree::properties::property_ids::TreeProperty;
    use uiautomation::types::ControlType;

    let is_button = !invoke
        && crate::tree::properties::read_one(element, TreeProperty::ControlType).number()
            == Some(ControlType::Button as i32);
    is_button
        .then(|| toggle_goal(crate::actions::disclosure::expand_state(element)))
        .flatten()
}

#[cfg(test)]
#[path = "click_disclosure_tests.rs"]
mod tests;
