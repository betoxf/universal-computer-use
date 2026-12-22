//! What a native action does to the user's foreground session. The classifier
//! names the reason an action takes the foreground, and `require` refuses an
//! effect the interaction policy does not permit before the application is
//! touched, so headless delivery never shows the user a menu or a dialog.
//! Writing `AXFocused` moves focus only inside the target application
//! (M-W0-14), so it has no effect here and headless `focus` is delivered.
//!
//! The reasons are `shows_menu`, `opens_dialog` and `popover_command`. A menu overlay is drawn
//! over the user's window, takes their focused element, and AppKit orders the
//! owning window front; no AX path selects a popup item or opens a context
//! menu without it. A dialog is predicted by an owner-judgment rule: a label
//! that ends in an ellipsis ("…" U+2026 or "..."), after trailing whitespace
//! is trimmed, is the convention shared by GTK, Qt and macOS applications for
//! a control that opens a dialog. It is a predictor, not a proof: no
//! accessibility property says that a control opens a window. A label that
//! cannot be read counts as one. A button inside a popover runs a command
//! that can start a service whose window the platform brings to the front (a
//! share item opens the AirDrop panel), and nothing in the tree tells which. A
//! status item in the system's extras menu bar always presents the surface it
//! anchors: its own menu, a popover, or the panel its host presents. A press on
//! one therefore shows a menu whatever its label says, while an item of an
//! application's own menu runs its command and shows nothing.

use agent_desktop_core::{
    Action, ActionRequest, AdapterError, Deadline, DeclaredEffect, Effect, InteractionPolicy,
};

use crate::tree::AXElement;
use crate::tree::shell_surface::{self, StatusItemPlacement};

const MENU_OWNER_ROLES: &[&str] = &["AXPopUpButton", "AXMenuButton", "AXComboBox"];
const ELLIPSES: &[&str] = &["\u{2026}", "..."];
const SHOWS_MENU: &str = "shows_menu";
const OPENS_DIALOG: &str = "opens_dialog";
const POPOVER_COMMAND: &str = "popover_command";
const ACTIVATES_ITEM: &str = "activates_item";
const WITHHELD_PRESS: &str = "AXPress";

/// Refuses `operation` with `POLICY_DENIED` when `policy` does not permit
/// `effect`, and reports `kind` as the reason the action takes the foreground.
pub(crate) fn require(
    policy: InteractionPolicy,
    effect: Effect,
    operation: &str,
    kind: &'static str,
) -> Result<(), AdapterError> {
    policy.require(effect, operation).map_err(|error| {
        error.with_details(serde_json::json!({ "foreground_effect": true, "kind": kind }))
    })
}

/// Whether an action may show the user a menu or a dialog: the policy lets it
/// take the foreground, or the caller keeps the user's front window itself.
pub(crate) fn may_show(policy: InteractionPolicy) -> bool {
    policy.allow_focus_steal || crate::system::caller::KEEPS_FRONT
}

/// As [`require`], for an operation that shows the user a menu or a dialog.
pub(crate) fn require_shown(
    policy: InteractionPolicy,
    effect: Effect,
    operation: &str,
    kind: &'static str,
) -> Result<(), AdapterError> {
    if may_show(policy) {
        return Ok(());
    }
    require(policy, effect, operation, kind)
}

/// The foreground effect of an element action: a menu or a dialog takes the
/// user's focus. Only a press-type action reads the target, and only when the
/// policy denies focus, because no other policy refuses it.
pub(crate) fn foreground_effect(
    element: &AXElement,
    request: &ActionRequest,
    deadline: Deadline,
) -> Option<DeclaredEffect> {
    if may_show(request.policy) {
        return None;
    }
    let kind = action_effect(&request.action, || read_target(element, deadline))?;
    Some(DeclaredEffect {
        effect: Effect::FocusSteal,
        kind,
    })
}

/// The foreground the press a selection falls back to would take, from what its
/// candidate declares. `None` when the policy already permits the foreground.
pub(crate) fn press_fallback_effect(
    candidate: &AXElement,
    policy: InteractionPolicy,
    deadline: Deadline,
) -> Option<DeclaredEffect> {
    if may_show(policy) {
        return None;
    }
    let mut request = ActionRequest::headless(Action::Click);
    request.policy = policy;
    foreground_effect(candidate, &request, deadline)
}

/// Authorizes the press a selection falls back to. The effect its candidate
/// declares keeps its own reason, and a press that declares nothing is refused
/// as an activation, because no selection write would have opened anything. The
/// refusal names the withheld press, as every foreground refusal does.
pub(crate) fn authorize_press_fallback(
    policy: InteractionPolicy,
    declared: Option<DeclaredEffect>,
) -> Result<(), AdapterError> {
    if may_show(policy) {
        return Ok(());
    }
    let refusal = match declared {
        Some(declared) => require(policy, declared.effect, "select", declared.kind),
        None => require(policy, Effect::FocusSteal, "select", ACTIVATES_ITEM),
    };
    refusal.map_err(|error| {
        error.with_details(serde_json::json!({
            "check": "foreground",
            "mechanisms": [WITHHELD_PRESS],
        }))
    })
}

fn action_effect(
    action: &Action,
    read: impl FnOnce() -> Option<PressTarget>,
) -> Option<&'static str> {
    match action {
        Action::RightClick => Some(SHOWS_MENU),
        Action::Click | Action::Expand | Action::Toggle | Action::Check | Action::Uncheck => {
            press_effect(action, &read())
        }
        _ => None,
    }
}

/// Whether a press on `element` shows a menu or opens a dialog. An element
/// whose role or label cannot be read counts as one that does. The click
/// fallback skips such a descendant under any policy, and a value write that
/// presses such a cell declares the foreground.
pub(crate) fn press_disturbs(element: &AXElement, deadline: Deadline) -> bool {
    !crate::system::caller::KEEPS_FRONT
        && press_effect(&Action::Click, &read_target(element, deadline)).is_some()
}

/// `None` when the role or a label could not be read.
#[derive(Debug, Default)]
struct PressTarget {
    role: Option<String>,
    labels: Vec<String>,
    in_popover: bool,
    status_item: bool,
}

fn press_effect(action: &Action, target: &Option<PressTarget>) -> Option<&'static str> {
    let Some(target) = target else {
        return Some(OPENS_DIALOG);
    };
    if target.status_item {
        return Some(SHOWS_MENU);
    }
    let menu_owner = target
        .role
        .as_deref()
        .is_some_and(|role| MENU_OWNER_ROLES.contains(&role));
    if menu_owner && matches!(action, Action::Click | Action::Expand) {
        return Some(SHOWS_MENU);
    }
    if target.in_popover && matches!(action, Action::Click) {
        return Some(POPOVER_COMMAND);
    }
    let opens_dialog = target.labels.iter().any(|label| {
        let label = label.trim_end();
        ELLIPSES.iter().any(|ellipsis| label.ends_with(ellipsis))
    });
    (!matches!(action, Action::Expand) && opens_dialog).then_some(OPENS_DIALOG)
}

/// Whether a press on this element presents the surface a status item anchors. A
/// menu item the application's own menu bar owns runs its command and shows
/// nothing, and that is decided before the extras bar is read, so a bar that
/// cannot be read never denies an ordinary in-app menu item. Every other answer
/// fails closed: an unknown placement is never read as "no".
fn status_item_press(element: &AXElement, role: &str, deadline: Deadline) -> bool {
    shell_surface::is_status_item_role(Some(role))
        && !crate::tree::native_menu::is_native_menu(element, deadline).unwrap_or(false)
        && placement_shows_surface(shell_surface::status_item_placement(
            element,
            Some(role),
            deadline,
        ))
}

/// Whether a status item's placement says a press on it presents a surface. An
/// unreadable placement counts as one, so an unknown answer is never read as
/// "no" and never lets a headless press through.
fn placement_shows_surface(placement: Result<Option<StatusItemPlacement>, AdapterError>) -> bool {
    !matches!(placement, Ok(None))
}

fn read_target(element: &AXElement, deadline: Deadline) -> Option<PressTarget> {
    use crate::tree::properties::node_attribute_status::{
        DESCRIPTION, LABEL, ROLE, TITLE, TITLE_ELEMENT,
    };
    let requirements = agent_desktop_core::EvidenceRequirements {
        role: true,
        name: true,
        ..Default::default()
    };
    let mut usage = crate::tree::observation_usage::ObservationUsage::with_defaults();
    let read = crate::tree::properties::element::fetch_node_attrs_with_status_for(
        element,
        requirements,
        crate::tree::properties::node_attribute_names::ValueReadMode::Explicit,
        deadline,
        &mut usage,
    );
    let status = read.status;
    if [ROLE, TITLE, LABEL, DESCRIPTION, TITLE_ELEMENT]
        .iter()
        .any(|i| status.field_unknown(*i))
    {
        return None;
    }
    let names = read.attrs.name_evidence;
    let role = read.attrs.role.as_deref()?;
    let in_popover = match role {
        "AXButton" => inside_popover(element, deadline)?,
        _ => false,
    };
    let status_item = status_item_press(element, role, deadline);
    Some(PressTarget {
        in_popover,
        status_item,
        role: read.attrs.role,
        labels: [
            names.native_title,
            names.explicit_label,
            names.description,
            names.labelled_by_text,
        ]
        .into_iter()
        .flatten()
        .collect(),
    })
}

/// Whether a popover holds `element`, from a walk up its ancestors to its
/// window or application. None when an ancestor cannot be read, which is also
/// how the walk ends once the deadline runs out, so an unknown answer is never
/// read as "no".
fn inside_popover(element: &AXElement, deadline: Deadline) -> Option<bool> {
    let mut current = element.clone();
    loop {
        let Some(parent) =
            crate::tree::surface_read::element(&current, "AXParent", deadline).ok()?
        else {
            return Some(false);
        };
        let role = crate::tree::surface_read::string(&parent, "AXRole", deadline).ok()?;
        if role.as_deref() == Some("AXPopover") {
            return Some(true);
        }
        if role.as_deref() == Some("AXApplication") {
            return Some(false);
        }
        let subrole = crate::tree::surface_read::string(&parent, "AXSubrole", deadline).ok()?;
        if subrole.as_deref() == Some("AXPopover") {
            return Some(true);
        }
        if role.as_deref() == Some("AXWindow") {
            return Some(false);
        }
        current = parent;
    }
}

#[cfg(test)]
#[path = "background_effect_tests.rs"]
mod tests;
