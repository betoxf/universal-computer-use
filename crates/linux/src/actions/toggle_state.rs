use std::time::Duration;

use agent_desktop_core::{
    Action, ActionResult, AdapterError, DeliveryObservation, DeliveryOutcome, ErrorCode,
};
use serde_json::json;

use super::call::{Target, resolve_verb};
use super::click::{
    POLL_STEP, POPUP_SETTLE, invoke_through, invoke_verb, names_of, opens_popup, popup_inner,
    refusal, run_single_rung,
};
use super::write::mutation::WriteReply;
use crate::tree::capabilities::action_names::verbs_for;
use crate::tree::capabilities::action_read::NodeView;
use crate::tree::vocabulary::role_numbers::TOGGLE_BUTTON;
use crate::tree::vocabulary::role_numbers::carries_checked;
use crate::tree::vocabulary::states::{
    CHECKED, EXPANDABLE, EXPANDED, HAS_POPUP, INDETERMINATE, PRESSED,
};

const TOGGLE_SETTLE: Duration = Duration::from_millis(1000);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Flag {
    On,
    Off,
    Unknown,
}

impl Flag {
    pub(super) fn of(value: Option<bool>) -> Self {
        match value {
            Some(true) => Self::On,
            Some(false) => Self::Off,
            None => Self::Unknown,
        }
    }

    pub(super) fn is_wanted(self, wanted: bool) -> bool {
        self == Self::of(Some(wanted))
    }
}

fn checked_flag(
    role: u32,
    checked: Option<bool>,
    pressed: Option<bool>,
    indeterminate: Option<bool>,
) -> Result<Flag, AdapterError> {
    if indeterminate == Some(true) {
        return Err(refusal(
            ErrorCode::ActionFailed,
            "The element is in the indeterminate state, so no checked state is known",
            json!({ "checked": "indeterminate" }),
        ));
    }
    if role != TOGGLE_BUTTON {
        return Ok(Flag::of(checked));
    }
    Ok(match (checked, pressed) {
        (Some(true), _) | (_, Some(true)) => Flag::On,
        (Some(false), Some(false)) => Flag::Off,
        _ => Flag::Unknown,
    })
}

pub(super) fn read_flag(view: &NodeView) -> Result<Flag, AdapterError> {
    let role = view.role().ok_or_else(|| {
        refusal(
            ErrorCode::ActionFailed,
            "The role of the element could not be read",
            json!({ "role": "unread" }),
        )
    })?;
    checked_flag(
        role,
        view.state(CHECKED),
        view.state(PRESSED),
        view.state(INDETERMINATE),
    )
}

pub(super) fn unread_state_refusal() -> AdapterError {
    refusal(
        ErrorCode::ActionFailed,
        "The state of the element could not be read before the action",
        json!({ "state": "unread" }),
    )
}

pub(super) fn action_for(desired: Option<bool>) -> Action {
    match desired {
        None => Action::Toggle,
        Some(true) => Action::Check,
        Some(false) => Action::Uncheck,
    }
}

pub(super) fn read_target_flag(target: &Target<'_>) -> Flag {
    target
        .view()
        .ok()
        .and_then(|after| read_flag(&after).ok())
        .unwrap_or(Flag::Unknown)
}

pub(super) fn settle_flag(target: &Target<'_>, wanted: bool) -> Flag {
    target.deadline.poll_until(
        TOGGLE_SETTLE,
        POLL_STEP,
        || read_target_flag(target),
        |flag| flag.is_wanted(wanted),
    )
}

pub(super) fn guard_role(role: Option<u32>, action: &Action) -> Result<(), AdapterError> {
    match role {
        Some(role) if carries_checked(role) => Ok(()),
        Some(_) => Err(refusal(
            ErrorCode::ActionNotSupported,
            format!("The role of the element cannot carry {}", action.name()),
            json!({ "role_cannot_be_checked": true }),
        )),
        None => Err(refusal(
            ErrorCode::ActionFailed,
            "The role of the element could not be read",
            json!({ "role": "unread" }),
        )),
    }
}

pub(super) fn drive_to(
    wanted: bool,
    current: Flag,
    invoke: impl FnOnce() -> Result<WriteReply, AdapterError>,
    read_after: impl FnOnce() -> Flag,
) -> Result<DeliveryOutcome, AdapterError> {
    if current == Flag::Unknown {
        return Err(unread_state_refusal());
    }
    if current.is_wanted(wanted) {
        return Ok(DeliveryOutcome::Satisfied);
    }
    match invoke()? {
        WriteReply::Absent => Ok(DeliveryOutcome::NotDelivered),
        WriteReply::Done => Ok(DeliveryOutcome::Delivered(match read_after() {
            after if after.is_wanted(wanted) => DeliveryObservation::Verified,
            Flag::Unknown => DeliveryObservation::Unread,
            _ => DeliveryObservation::Unverified,
        })),
    }
}

pub(super) fn toggle_reporting(
    target: &Target<'_>,
    desired: Option<bool>,
    clicked: bool,
    verbs: &[&str],
) -> Result<ActionResult, AdapterError> {
    let action = action_for(desired);
    let view = target.view()?;
    guard_role(view.role(), &action)?;
    let current = read_flag(&view)?;
    let names = names_of(&view)?;
    let wanted = desired.unwrap_or(current == Flag::Off);
    let run = || {
        drive_to(
            wanted,
            current,
            || invoke_verb(target, &action, names, verbs),
            || settle_flag(target, wanted),
        )
    };
    super::popup_verify::run(target, &view, Some(wanted), || {
        run_single_rung(
            if clicked { &Action::Click } else { &action },
            target.deadline,
            run,
        )
    })
}

const DISCLOSURE_SETTLE: Duration = Duration::from_millis(1000);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct DisclosureFacts {
    pub(super) expandable: Option<bool>,
    pub(super) expanded: Option<bool>,
    pub(super) has_popup: Option<bool>,
}

impl DisclosureFacts {
    fn of(view: &NodeView) -> Self {
        Self {
            expandable: view.state(EXPANDABLE),
            expanded: view.state(EXPANDED),
            has_popup: view.state(HAS_POPUP),
        }
    }
}

pub(super) fn plan_disclosure(
    facts: DisclosureFacts,
    action: &Action,
) -> Result<Flag, AdapterError> {
    let (Some(expandable), Some(expanded)) = (facts.expandable, facts.expanded) else {
        return Err(refusal(
            ErrorCode::ActionFailed,
            "The expanded state of the element could not be read completely",
            json!({ "expanded": "unread" }),
        ));
    };
    if !(expandable || expanded || facts.has_popup == Some(true)) {
        return Err(refusal(
            ErrorCode::ActionNotSupported,
            format!("The element is a leaf and cannot take {}", action.name()),
            json!({ "expandable": false }),
        ));
    }
    Ok(Flag::of(Some(expanded)))
}

fn read_expanded(view: &NodeView) -> Flag {
    Flag::of(view.state(EXPANDED))
}

pub(crate) fn set_expanded(
    target: &Target<'_>,
    expanded: bool,
) -> Result<ActionResult, AdapterError> {
    let action = if expanded {
        Action::Expand
    } else {
        Action::Collapse
    };
    let view = target.view()?;
    let current = plan_disclosure(DisclosureFacts::of(&view), &action)?;
    let names = names_of(&view)?;
    let verbs = verbs_for(&action);
    let (budget, step) = if opens_popup(&view) {
        (POPUP_SETTLE, POLL_STEP)
    } else {
        (DISCLOSURE_SETTLE, POLL_STEP)
    };
    let inner = if current.is_wanted(expanded)
        || resolve_verb(names, verbs).is_some()
        || !opens_popup(&view)
    {
        None
    } else {
        popup_inner(target, verbs)?
    };
    let run = || {
        drive_to(
            expanded,
            current,
            || invoke_through(target, inner.as_ref(), &action, names, verbs),
            || {
                target.deadline.poll_until(
                    budget,
                    step,
                    || {
                        target
                            .view()
                            .map_or(Flag::Unknown, |after| read_expanded(&after))
                    },
                    |flag| flag.is_wanted(expanded),
                )
            },
        )
    };
    super::popup_verify::run(target, &view, Some(expanded), || {
        run_single_rung(&action, target.deadline, run)
    })
}

#[cfg(test)]
#[path = "toggle_state_tests.rs"]
mod toggle_state_tests;

#[cfg(test)]
#[path = "disclosure_tests.rs"]
mod disclosure_tests;
