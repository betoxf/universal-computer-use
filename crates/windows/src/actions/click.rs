//! Click.
//!
//! A list item of a native combo box is clicked through the combo's own selection
//! messages (`select_combo`), because the accessibility select route sets the
//! list selection without the selection-change notification the owner needs, so
//! its readback proves the list and not the owner. A tab item of a native tab control is clicked through `TCM_SETCURFOCUS`
//! (`select_tab`). A list or tree item is clicked by selecting it: its LegacyIAccessible
//! default action is "Double Click" or "Expand", not a single press, and
//! Legacy `Select(SELFLAG_TAKESELECTION)` selects it with no foreground
//! change on SysTreeView32, WinForms, WPF and DirectUI items (C8). Every
//! other element is pressed through its LegacyIAccessible default action,
//! which changes no foreground state on Win32, WinForms, WPF and the Ribbon
//! (W-W0-6). InvokePattern takes no foreground either (A31-5), so every
//! policy runs it. A grid cell with none of those routes, the one the snapshot
//! advertises `Click` for, is selected through the item that holds it
//! (`click_container`), the last semantic rung.

use crate::actions::chain::{INVOKE_LABEL, LEGACY_LABEL, SELECTION_ITEM_LABEL, offered, rung};
use crate::actions::select_combo::COMBO_SELECT_LABEL;
use crate::actions::select_tab::TAB_SELECT_LABEL;
use crate::tree::element::UIAElement;
use agent_desktop_core::{ActionStep, AdapterError, Deadline, DeliveryOutcome, InteractionPolicy};
use std::time::Duration;

pub(crate) const SELECT_ITEM_LABEL: &str = "LegacyIAccessible.Select";

/// Whether a selection write's readback proves the effect on the owner. A
/// list item that belongs to a native combo box is written through a route that
/// bypasses the combo's notification, so the readback of the list alone never
/// proves it.
pub(crate) fn readback_proves_effect(owned_by_native_combo: bool, selected: bool) -> bool {
    selected && !owned_by_native_combo
}

const VERIFY_TIMEOUT: Duration = Duration::from_millis(600);

const CLICK_SUGGESTION: &str = "Refresh the snapshot and retry, or target an element that advertises Invoke or a Legacy default action.";

/// How a click may activate a command control.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ClickActivationPolicy {
    /// A ref-addressed `click`, whose target already passed
    /// `foreground_effect::declared`.
    ClassifiedByRef,
    /// A window-relative click. UI Automation cannot prove whether an opaque
    /// `Invoke` or `LegacyIAccessible.DoDefaultAction` handler opens a dialog or
    /// a menu, so both activation rungs require `Effect::FocusSteal`. The
    /// deterministic selection rungs stay headless.
    RequireHeadedActivation,
}

#[derive(Clone, Copy, Default)]
pub(super) struct ClickOffers {
    pub(super) tab_item: bool,
    pub(super) owned_by_native_combo: bool,
    pub(super) item: bool,
    pub(super) default_action: bool,
    pub(super) invokable: bool,
    pub(super) has_container: bool,
}

pub(super) struct ClickHandlers<'a> {
    pub(super) tab: &'a mut dyn FnMut() -> Result<DeliveryOutcome, AdapterError>,
    pub(super) combo: &'a mut dyn FnMut() -> Result<DeliveryOutcome, AdapterError>,
    pub(super) select: &'a mut dyn FnMut() -> Result<DeliveryOutcome, AdapterError>,
    pub(super) press: &'a mut dyn FnMut() -> Result<DeliveryOutcome, AdapterError>,
    pub(super) invoke: &'a mut dyn FnMut() -> Result<DeliveryOutcome, AdapterError>,
    pub(super) select_container: &'a mut dyn FnMut() -> Result<DeliveryOutcome, AdapterError>,
}

/// Runs the production click rung table in order, gating `Legacy` and `Invoke`
/// on `Effect::FocusSteal` whenever `activation` requires headed activation.
pub(super) fn run_click_chain(
    offers: ClickOffers,
    handlers: ClickHandlers<'_>,
    policy: InteractionPolicy,
    deadline: Deadline,
    activation: ClickActivationPolicy,
) -> Result<Vec<ActionStep>, AdapterError> {
    let activation_takes_foreground = activation == ClickActivationPolicy::RequireHeadedActivation;
    agent_desktop_core::execute_chain(
        &mut offered([
            rung(TAB_SELECT_LABEL, offers.tab_item, false, handlers.tab),
            rung(
                COMBO_SELECT_LABEL,
                offers.owned_by_native_combo,
                false,
                handlers.combo,
            ),
            rung(SELECT_ITEM_LABEL, offers.item, false, handlers.select),
            rung(
                LEGACY_LABEL,
                !offers.item && offers.default_action,
                activation_takes_foreground,
                handlers.press,
            ),
            rung(
                INVOKE_LABEL,
                offers.invokable,
                activation_takes_foreground,
                handlers.invoke,
            ),
            rung(
                SELECTION_ITEM_LABEL,
                offers.has_container,
                false,
                handlers.select_container,
            ),
        ]),
        policy,
        deadline,
        CLICK_SUGGESTION,
    )
}

#[cfg(target_os = "windows")]
mod imp {
    use super::{
        ActionStep, AdapterError, ClickActivationPolicy, ClickHandlers, ClickOffers, Deadline,
        InteractionPolicy, UIAElement, VERIFY_TIMEOUT, run_click_chain,
    };
    use crate::actions::chain::{
        invoke_available, legacy_default_action_available, legacy_select, poll_until,
        selection_item_select,
    };
    use crate::actions::click_container::clicked_item;
    use crate::actions::click_disclosure::disclosure_goal;
    use crate::actions::disclosure::disclosure_steps;
    use crate::actions::invoke_dispatch::{default_action_bounded, invoke_bounded};
    use crate::actions::select_combo::{owning_native_combo, select_native_combo};
    use crate::actions::select_tab::{is_tab_item, select_native_tab};
    use crate::tree::properties::property_ids::TreeProperty;
    use crate::tree::properties::read_one;
    use agent_desktop_core::DeliveryOutcome;
    use uiautomation::types::ControlType;

    pub(crate) fn click_steps(
        element: &UIAElement,
        policy: InteractionPolicy,
        deadline: Deadline,
        activation: ClickActivationPolicy,
    ) -> Result<Vec<ActionStep>, AdapterError> {
        let item = is_selectable_item(element);
        let tab_item = is_tab_item(element);
        let default_action = legacy_default_action_available(element);
        let invokable = invoke_available(element);
        if let Some(want_expanded) = disclosure_goal(element, invokable) {
            return disclosure_steps(element, want_expanded, policy, deadline);
        }
        let container = if tab_item || item || default_action || invokable {
            None
        } else {
            clicked_item(element, deadline)
        };
        let mut combo_owner = if item {
            owning_native_combo(element)
        } else {
            None
        };
        let owned_by_native_combo = combo_owner.is_some();
        let mut combo = || {
            let (Some(owner), Some(name)) = (
                combo_owner.take(),
                read_one(element, TreeProperty::Name).non_blank_text(),
            ) else {
                return Ok(DeliveryOutcome::NotDelivered);
            };
            Ok(select_native_combo(owner, &name, deadline)?
                .unwrap_or(DeliveryOutcome::NotDelivered))
        };
        let mut select = || {
            if !legacy_select(element)? {
                return Ok(DeliveryOutcome::NotDelivered);
            }
            let selected = poll_until(deadline, VERIFY_TIMEOUT, || {
                read_one(element, TreeProperty::SelectionItemIsSelected).flag() == Some(true)
            });
            Ok(DeliveryOutcome::from_delivery(
                true,
                super::readback_proves_effect(owned_by_native_combo, selected),
            ))
        };
        let mut tab =
            || Ok(select_native_tab(element, deadline)?.unwrap_or(DeliveryOutcome::NotDelivered));
        let mut press = || default_action_bounded(element, deadline);
        let mut invoke = || invoke_bounded(element, deadline);
        let mut select_container = || {
            let Some(target) = container.as_ref() else {
                return Ok(DeliveryOutcome::NotDelivered);
            };
            if !selection_item_select(target)? {
                return Ok(DeliveryOutcome::NotDelivered);
            }
            let selected = poll_until(deadline, VERIFY_TIMEOUT, || {
                read_one(target, TreeProperty::SelectionItemIsSelected).flag() == Some(true)
            });
            Ok(DeliveryOutcome::from_delivery(true, selected))
        };
        run_click_chain(
            ClickOffers {
                tab_item,
                owned_by_native_combo,
                item,
                default_action,
                invokable,
                has_container: container.is_some(),
            },
            ClickHandlers {
                tab: &mut tab,
                combo: &mut combo,
                select: &mut select,
                press: &mut press,
                invoke: &mut invoke,
                select_container: &mut select_container,
            },
            policy,
            deadline,
            activation,
        )
    }

    /// Whether a click reaches one of the rungs `click_steps` offers, including
    /// selecting a grid cell through the item that holds it.
    pub(crate) fn clickable(element: &UIAElement, deadline: Deadline) -> bool {
        is_selectable_item(element)
            || is_tab_item(element)
            || legacy_default_action_available(element)
            || {
                let invokable = invoke_available(element);
                invokable || disclosure_goal(element, invokable).is_some()
            }
            || clicked_item(element, deadline).is_some()
    }

    fn is_selectable_item(element: &UIAElement) -> bool {
        let control_type = read_one(element, TreeProperty::ControlType).number();
        matches!(control_type, Some(id) if id == ControlType::ListItem as i32 || id == ControlType::TreeItem as i32)
            && read_one(element, TreeProperty::SelectionItemAvailable).flag() == Some(true)
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use super::{
        ActionStep, AdapterError, ClickActivationPolicy, Deadline, InteractionPolicy, UIAElement,
    };

    pub(crate) fn click_steps(
        _: &UIAElement,
        _: InteractionPolicy,
        _: Deadline,
        _: ClickActivationPolicy,
    ) -> Result<Vec<ActionStep>, AdapterError> {
        Err(AdapterError::not_supported("Click"))
    }
}

pub(crate) use imp::click_steps;
#[cfg(target_os = "windows")]
pub(crate) use imp::clickable;

#[cfg(test)]
#[path = "click_tests.rs"]
mod tests;
