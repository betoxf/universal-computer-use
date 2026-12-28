use std::time::Duration;

use agent_desktop_core::{
    ActionResult, ActionStep, AdapterError, Deadline, DeliverySemantics, ErrorCode,
};
use serde_json::json;

use super::select_route::Pointer;
use crate::actions::call::Target;
use crate::actions::click::POLL_STEP;
use crate::actions::select::handle_of;
use crate::tree::AtspiElement;
use crate::tree::capabilities::action_read::read_node_view;
use crate::tree::surfaces::window_extents::read_window_extents;
use crate::tree::vocabulary::role_numbers::COMBO_BOX;
use crate::tree::vocabulary::states::{EXPANDED, SHOWING};

const OPTION_WAIT: Duration = Duration::from_millis(2000);
pub(in crate::actions) const OPTION_NOT_SHOWN_KIND: &str = "option_not_shown";

fn combo_reads(target: &Target<'_>, owner: &AtspiElement, expanded: bool) -> bool {
    read_node_view(target.bus, &handle_of(owner), target.deadline).is_ok_and(|view| {
        view.role() == Some(COMBO_BOX)
            && view.state(EXPANDED) == Some(expanded)
            && view.state(SHOWING) == Some(true)
    })
}

fn choice_shown(target: &Target<'_>, choice: &AtspiElement) -> bool {
    read_node_view(target.bus, &handle_of(choice), target.deadline)
        .is_ok_and(|view| view.state(SHOWING) == Some(true))
        && read_window_extents(target.bus, choice, target.deadline)
            .is_some_and(|extents| extents.width > 0 && extents.height > 0)
}

fn option_not_shown() -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionFailed,
        "The choice did not show on screen after the pointer clicked its collapsed combo",
    )
    .with_suggestion(
        "The combo may be open now. Take a fresh snapshot before any other action; no automatic retry is safe.",
    )
    .with_details(json!({ "kind": OPTION_NOT_SHOWN_KIND, "opener_clicked": true }))
    .with_disposition(DeliverySemantics::delivered_unverified())
}

/// Opens the collapsed combo that holds a choice: one pointer click on the
/// combo, then a bounded wait until the combo reads expanded and the choice
/// shows with a rectangle. A collapsed combo's list is not on screen whatever
/// its choices report: Qt keeps `showing` on the choices of a closed combo.
/// No combo, or a combo that is open or off screen, needs no click and gives no
/// steps. `collapsed` reads whether the combo is collapsed and on screen;
/// `opened` whether it reads expanded and the choice shows.
pub(in crate::actions) fn open_owner(
    pointer: &dyn Pointer,
    owner: &AtspiElement,
    deadline: Deadline,
    collapsed: impl FnOnce() -> bool,
    mut opened: impl FnMut() -> bool,
) -> Result<Vec<ActionStep>, AdapterError> {
    if !collapsed() {
        return Ok(Vec::new());
    }
    let clicked = pointer.click(owner)?;
    if deadline.poll_until(OPTION_WAIT, POLL_STEP, &mut opened, |open| *open) {
        Ok(clicked)
    } else {
        Err(option_not_shown())
    }
}

/// The answer once a combo was opened before its choice was clicked: the
/// opening steps come first, and a refusal of the choice click no longer says
/// nothing was sent, because the click that opened the combo was.
pub(in crate::actions) fn after_opened(
    opened: Vec<ActionStep>,
    answer: Result<ActionResult, AdapterError>,
) -> Result<ActionResult, AdapterError> {
    if opened.is_empty() {
        return answer;
    }
    match answer {
        Ok(mut result) => {
            let chosen = std::mem::take(&mut result.steps);
            Ok(result.with_steps(opened.into_iter().chain(chosen).collect()))
        }
        Err(error) if error.disposition == DeliverySemantics::not_delivered() => {
            Err(error.with_disposition(DeliverySemantics::delivered_unverified()))
        }
        Err(error) => Err(error),
    }
}

/// Opens the collapsed combo of `choice` when its list does not show it.
pub(in crate::actions) fn open_combo_of(
    target: &Target<'_>,
    choice: &AtspiElement,
    pointer: &dyn Pointer,
) -> Result<Vec<ActionStep>, AdapterError> {
    let Some(owner) = choice
        .ancestry()
        .combo_owner()
        .or_else(|| target.element.ancestry().combo_owner())
    else {
        return Ok(Vec::new());
    };
    open_owner(
        pointer,
        &owner,
        target.deadline,
        || combo_reads(target, &owner, false),
        || combo_reads(target, &owner, true) && choice_shown(target, choice),
    )
}

#[cfg(test)]
#[path = "select_open_tests.rs"]
mod tests;
