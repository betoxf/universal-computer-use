#![cfg(target_os = "macos")]

use crate::actions::DeliveryTracker;
use crate::actions::chain::chain_disclosure_steps::imp::{
    DisclosureVerdict, after_delivery, disclosed_state, judge_disclosure, prepare,
    still_closed_failure, verify_disclosure,
};
use crate::tree::AXElement;
use agent_desktop_core::{
    AdapterError, Deadline, DeliveryObservation, DeliveryOutcome, DeliverySemantics,
};

pub(super) fn open_combo_box(
    element: &AXElement,
    expanded: bool,
    deadline: Deadline,
) -> Result<DeliveryOutcome, AdapterError> {
    let role = crate::tree::surface_read::string(element, "AXRole", deadline)?;
    let state = disclosed_state(element, deadline)?;
    if !(expanded && role.as_deref() == Some("AXComboBox") && state != Some(true)) {
        return Ok(DeliveryOutcome::NotDelivered);
    }
    open_by_show_menu_or_press(element, expanded, deadline)
}

/// AppKit pop-up and menu buttons expose no `AXExpanded` and only `AXShowMenu`
/// and `AXPress` to open. Their open state is the `AXMenu` child, which exists
/// only while the menu is shown; `AXCancel` on that child closes it.
pub(super) fn opens_a_menu(role: Option<&str>) -> bool {
    matches!(role, Some("AXPopUpButton" | "AXMenuButton"))
}

pub(super) fn set_menu_open(
    element: &AXElement,
    expanded: bool,
    current: Option<bool>,
    deadline: Deadline,
) -> Result<DeliveryOutcome, AdapterError> {
    if current == Some(expanded) {
        return Ok(DeliveryOutcome::Satisfied);
    }
    if expanded {
        return open_by_show_menu_or_press(element, expanded, deadline);
    }
    let Some(menu) = open_menu(element, deadline)? else {
        return Ok(DeliveryOutcome::NotDelivered);
    };
    prepare(&menu, deadline)?;
    if crate::actions::ax_helpers::try_ax_action_or_err(&menu, "AXCancel", deadline)? {
        return verify_disclosure(element, expanded, deadline).map_err(after_delivery);
    }
    Ok(DeliveryOutcome::NotDelivered)
}

pub(super) fn open_menu(
    element: &AXElement,
    deadline: Deadline,
) -> Result<Option<AXElement>, AdapterError> {
    for child in crate::tree::surface_read::elements(element, "AXChildren", deadline)? {
        if crate::tree::surface_read::string(&child, "AXRole", deadline)?.as_deref()
            == Some("AXMenu")
        {
            return Ok(Some(child));
        }
    }
    Ok(None)
}

/// What `AXShowMenu` proved. Only a settled menu, an absent action or a menu
/// observed still closed allow anything to follow; an unreadable or failed
/// dispatch stops the chain because a second mutation could undo the first.
enum ShowMenuRoute {
    Absent,
    Settled(DeliveryOutcome),
    StillClosed(AdapterError),
    Unobserved,
    Undetermined(AdapterError),
}

/// A menu button can answer `AXShowMenu` with success and show no menu, so the
/// documented `AXShowMenu` then `AXPress` fallback runs only when the menu was
/// not sent or was positively observed still closed. The outcome keeps every
/// dispatch on record: a later unverified or failed attempt never reports that
/// nothing was delivered.
fn open_by_show_menu_or_press(
    element: &AXElement,
    expanded: bool,
    deadline: Deadline,
) -> Result<DeliveryOutcome, AdapterError> {
    let show_menu = judge_show_menu(element, expanded, deadline);
    let mut press = || press_open(element, expanded, deadline);
    settle_open(show_menu, &mut press)
}

fn judge_show_menu(element: &AXElement, expanded: bool, deadline: Deadline) -> ShowMenuRoute {
    let dispatched = match prepare(element, deadline) {
        Ok(()) => crate::actions::ax_helpers::try_ax_action_or_err(element, "AXShowMenu", deadline),
        Err(error) => Err(error),
    };
    route_after_show_menu(dispatched, || judge_disclosure(element, expanded, deadline))
}

fn route_after_show_menu(
    dispatched: Result<bool, AdapterError>,
    judge: impl FnOnce() -> Result<DisclosureVerdict, AdapterError>,
) -> ShowMenuRoute {
    match dispatched {
        Ok(false) => ShowMenuRoute::Absent,
        Ok(true) => match judge() {
            Ok(DisclosureVerdict::Opened) => {
                ShowMenuRoute::Settled(DeliveryOutcome::Delivered(DeliveryObservation::Verified))
            }
            Ok(DisclosureVerdict::StillClosed) => {
                ShowMenuRoute::StillClosed(still_closed_failure())
            }
            Ok(DisclosureVerdict::Unobserved) => ShowMenuRoute::Unobserved,
            Err(error) => ShowMenuRoute::Undetermined(after_delivery(error)),
        },
        Err(error) => ShowMenuRoute::Undetermined(error),
    }
}

fn press_open(
    element: &AXElement,
    expanded: bool,
    deadline: Deadline,
) -> Result<DeliveryOutcome, AdapterError> {
    prepare(element, deadline)?;
    if !crate::actions::ax_helpers::try_ax_action_or_err(element, "AXPress", deadline)? {
        return Ok(DeliveryOutcome::NotDelivered);
    }
    verify_disclosure(element, expanded, deadline).map_err(after_delivery)
}

fn settle_open(
    show_menu: ShowMenuRoute,
    press: &mut dyn FnMut() -> Result<DeliveryOutcome, AdapterError>,
) -> Result<DeliveryOutcome, AdapterError> {
    let mut tracker = DeliveryTracker::default();
    let mut failure = match show_menu {
        ShowMenuRoute::Settled(settled) => return Ok(settled),
        ShowMenuRoute::Unobserved => {
            return Ok(DeliveryOutcome::Delivered(DeliveryObservation::Unverified));
        }
        ShowMenuRoute::Undetermined(error) => return Err(tracker.annotate(error)),
        ShowMenuRoute::Absent => None,
        ShowMenuRoute::StillClosed(error) => {
            tracker.mark_delivered();
            Some(error)
        }
    };
    match press() {
        Ok(DeliveryOutcome::NotDelivered) => {}
        Ok(
            settled @ (DeliveryOutcome::Satisfied
            | DeliveryOutcome::Delivered(DeliveryObservation::Verified)),
        ) => return Ok(settled),
        Ok(DeliveryOutcome::Delivered(_)) => tracker.mark_delivered(),
        Err(error) => {
            if error.disposition != DeliverySemantics::not_delivered() {
                tracker.mark_delivered();
            }
            failure = Some(tracker.annotate(error));
        }
    }
    if let Some(error) = failure {
        return Err(error);
    }
    if tracker.delivered_units() > 0 {
        return Ok(DeliveryOutcome::Delivered(DeliveryObservation::Unverified));
    }
    Ok(DeliveryOutcome::NotDelivered)
}

#[cfg(test)]
#[path = "chain_disclosure_menu_tests.rs"]
mod tests;
