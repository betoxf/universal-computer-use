//! Which headless actions take the foreground on Mutter. Opening a GTK 4
//! popover, drop down or menu button that offers no `Selection` interface
//! moves the keyboard into the popup (L-W0-12); `ShowMenu` opens a menu over
//! the user's window; a GTK 4 or Qt control that opens a dialog activates it
//! (wave0 C3); `Component.GrabFocus` raises and activates a GTK 3 window
//! (L-W0-17), so focusing an element takes the foreground on every toolkit
//! here. GTK 3 popover toggles and dialog openers stay below the user's
//! window (L-W0-13, C3) and are not refused. Core denies a request whose policy
//! forbids that foreground before it checks anything else.

use std::sync::Arc;
use std::time::Duration;

use agent_desktop_core::{
    Action, ActionRequest, ActionResult, AdapterError, ChainRung, Deadline, DeclaredEffect,
    DeliveryOutcome, DeliverySemantics, Effect, ErrorCode, NativeHandle, StepMechanism,
};
use serde_json::json;

use super::call::Target;
use super::click::POLL_STEP;
use super::select::advertises_selection;
use super::select::select_popup::{displayed_value, value_already_shown};
use super::select::select_route::Pointer;
use super::write::mutation::{WriteKind, WriteReply};
use super::write::write_call::{Call, invoke};
use crate::actions::call::run_semantic_chain;
use crate::system::SharedBus;
use crate::system::display::session_capabilities::SessionCapabilities;
use crate::tree::capabilities::action_read::{NodeView, read_node_view};
use crate::tree::live_read::live_offscreen::toolkit_of;
use crate::tree::properties::toolkit_trust::{ToolkitKind, kind};
use crate::tree::vocabulary::states::{EDITABLE, FOCUSED, HAS_POPUP, READ_ONLY};
use crate::tree::{COMPONENT_INTERFACE, atspi_element};

const FOCUS_SETTLE: Duration = Duration::from_millis(500);
const GRAB_FOCUS_LABEL: &str = "Component.GrabFocus";
const GRAB_FOCUS_REJECTED: &str = "grab_focus_rejected";
const FOCUS_WINDOW_HINT: &str = "Use focus-window to focus the owning window. This application does not let accessibility clients move focus to an element inside it";

pub(super) fn corroborated(first: Option<bool>, second: Option<bool>) -> Option<bool> {
    match first {
        Some(true) => second,
        other => other,
    }
}

fn grab_rejected() -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionFailed,
        "The application rejected Component.GrabFocus, so keyboard focus did not move to the element",
    )
    .with_suggestion(FOCUS_WINDOW_HINT)
    .with_details(json!({ "cause": GRAB_FOCUS_REJECTED }))
    .with_disposition(DeliverySemantics::not_delivered())
}

fn pointer_click_unproven() -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionFailed,
        "The application rejected Component.GrabFocus and a pointer click on the field did not show keyboard focus on it",
    )
    .with_suggestion(FOCUS_WINDOW_HINT)
    .with_details(json!({ "cause": GRAB_FOCUS_REJECTED, "pointer_click_sent": true }))
    .with_disposition(DeliverySemantics::uncertain())
}

pub(super) enum PointerFocus {
    NotApplicable,
    Clicked(Option<bool>),
}

pub(super) fn judge_focus(
    focused_before: Option<bool>,
    grab: impl FnOnce() -> Result<WriteReply, AdapterError>,
    observe: impl FnOnce() -> Option<bool>,
    by_pointer: impl FnOnce() -> Result<PointerFocus, AdapterError>,
) -> Result<DeliveryOutcome, AdapterError> {
    if focused_before == Some(true) {
        return Ok(DeliveryOutcome::Satisfied);
    }
    match grab()? {
        WriteReply::Done => Ok(DeliveryOutcome::observed(observe())),
        WriteReply::Absent => match by_pointer()? {
            PointerFocus::NotApplicable => Err(grab_rejected()),
            PointerFocus::Clicked(Some(true)) => Ok(DeliveryOutcome::observed(Some(true))),
            PointerFocus::Clicked(_) => Err(pointer_click_unproven()),
        },
    }
}

fn grab_focus(target: &Target<'_>) -> Result<WriteReply, AdapterError> {
    invoke(
        target,
        Call {
            interface: COMPONENT_INTERFACE,
            method: "GrabFocus",
            body: &(),
            kind: WriteKind::GrabFocus,
        },
    )
}

fn focus_read_back(target: &Target<'_>) -> Option<bool> {
    let read = || target.view().ok().and_then(|after| after.state(FOCUSED));
    let first = target
        .deadline
        .poll_until(FOCUS_SETTLE, POLL_STEP, read, |focused| {
            *focused == Some(true)
        });
    if first == Some(true) {
        std::thread::sleep(POLL_STEP);
    }
    corroborated(first, read())
}

fn click_into_field(
    target: &Target<'_>,
    pointer: Option<&dyn Pointer>,
) -> Result<PointerFocus, AdapterError> {
    let Some(pointer) = pointer else {
        return Ok(PointerFocus::NotApplicable);
    };
    let view = target.view()?;
    if view.state(EDITABLE) != Some(true) || view.state(READ_ONLY) == Some(true) {
        return Ok(PointerFocus::NotApplicable);
    }
    pointer.click(target.element)?;
    Ok(PointerFocus::Clicked(focus_read_back(target)))
}

pub(crate) fn focus(
    target: &Target<'_>,
    pointer: Option<&dyn Pointer>,
) -> Result<ActionResult, AdapterError> {
    let focused_before = target.view()?.state(FOCUSED);
    let run = || {
        judge_focus(
            focused_before,
            || grab_focus(target),
            || focus_read_back(target),
            || click_into_field(target, pointer),
        )
    };
    let mut rungs = [ChainRung {
        label: GRAB_FOCUS_LABEL,
        effects: &[],
        mechanism: StepMechanism::SemanticApi,
        run: Box::new(run),
    }];
    run_semantic_chain(
        &Action::SetFocus,
        &mut rungs,
        target.deadline,
        FOCUS_WINDOW_HINT,
    )
}

const SHOW_MENU: &str = "ShowMenu";

/// The foreground effect of `request` on the element `handle` names. Only a
/// policy that denies focus is read, because no other policy refuses it.
pub(crate) fn foreground_effect(
    bus: &SharedBus,
    caps: &Arc<SessionCapabilities>,
    handle: &NativeHandle,
    request: &ActionRequest,
    deadline: Deadline,
) -> Result<Option<DeclaredEffect>, AdapterError> {
    let opens = matches!(
        request.action,
        Action::Click
            | Action::RightClick
            | Action::Toggle
            | Action::Check
            | Action::Uncheck
            | Action::Expand
            | Action::Select(_)
    );
    let Ok(element) = atspi_element(handle) else {
        return Ok(None);
    };
    if request.policy.allow_focus_steal {
        return Ok(None);
    }
    if matches!(request.action, Action::SetFocus) {
        return Ok(Some(DeclaredEffect {
            effect: Effect::FocusSteal,
            kind: "focus",
        }));
    }
    if !opens {
        return Ok(None);
    }
    let view = read_node_view(bus, handle, deadline)?;
    let toolkit = kind(&toolkit_of(bus, element, deadline));
    let owner = || {
        let ancestry = element.ancestry();
        ancestry
            .combo_owner()
            .or_else(|| ancestry.button_parent())
            .map(|owner| read_node_view(bus, &owner.into_native_handle(), deadline))
            .transpose()
    };
    let target = Target {
        bus,
        caps,
        handle,
        element,
        deadline,
    };
    Ok(takes_foreground(&request.action, &view, toolkit, owner)?
        .filter(|_| !already_selected(&target, &request.action))
        .map(|kind| DeclaredEffect {
            effect: Effect::FocusSteal,
            kind,
        }))
}

/// A drop down that already shows the wanted choice is answered without
/// opening anything, and `select_in_popup` opens one only when the policy lets
/// it take the keyboard, so that select takes no foreground.
fn already_selected(target: &Target<'_>, action: &Action) -> bool {
    match action {
        Action::Select(value) => value_already_shown(displayed_value(target), value),
        _ => false,
    }
}

/// The toggle inside a drop down or a menu button carries no popup state of
/// its own; `owner` reads the combo or button that holds it, only when the
/// element itself does not already decide. A field the read could not answer
/// counts as taking the foreground: unread evidence never proves an action
/// safe. The answer is the reason it takes the foreground, `None` when it
/// does not.
fn takes_foreground(
    action: &Action,
    view: &NodeView,
    toolkit: ToolkitKind,
    owner: impl FnOnce() -> Result<Option<NodeView>, AdapterError>,
) -> Result<Option<&'static str>, AdapterError> {
    if view.action_names().is_none_or(shows_menu) {
        return Ok(Some("shows_menu"));
    }
    if toolkit == ToolkitKind::Gtk3 {
        return Ok(None);
    }
    if opens_dialog(action, view.resolved_name()) {
        return Ok(Some("opens_dialog"));
    }
    if opens_popup_without_selection(view) {
        return Ok(Some("opens_popup"));
    }
    Ok(owner()?
        .is_some_and(|owner| opens_popup_without_selection(&owner))
        .then_some("opens_popup"))
}

fn shows_menu(names: &[String]) -> bool {
    names
        .iter()
        .any(|name| name.eq_ignore_ascii_case(SHOW_MENU))
}

/// Owner-judgment rule: a label that ends in an ellipsis is the convention
/// GTK and Qt applications share for a control that opens a dialog. It is a
/// predictor, not a proof; nothing in AT-SPI says a control opens a window.
fn opens_dialog(action: &Action, name: Option<Option<String>>) -> bool {
    let activates = matches!(
        action,
        Action::Click | Action::Toggle | Action::Check | Action::Uncheck
    );
    activates
        && name.is_none_or(|name| {
            name.as_deref()
                .map(str::trim_end)
                .is_some_and(|name| name.ends_with('…') || name.ends_with("..."))
        })
}

fn opens_popup_without_selection(view: &NodeView) -> bool {
    view.state(HAS_POPUP) != Some(false) && !advertises_selection(view)
}

#[cfg(test)]
#[path = "focus_tests.rs"]
mod focus_tests;

#[cfg(test)]
#[path = "foreground_tests.rs"]
mod foreground_tests;
