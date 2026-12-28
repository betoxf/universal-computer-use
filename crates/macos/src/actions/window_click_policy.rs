//! Which window-relative clicks a policy refuses before anything is sent. A
//! right click and a Ctrl-click show a context menu, and the element under the
//! point can open a menu or a dialog of its own, so a headless click on either
//! would take the user's foreground. A target that cannot be read, or whose
//! ancestor cannot be read, counts as one that may open a dialog, because an
//! unverifiable click is never assumed safe. The refusal is `POLICY_DENIED`,
//! nothing is sent, and `details.kind` names the reason.

use agent_desktop_core::{
    Action, ActionRequest, AdapterError, Deadline, DeclaredEffect, Effect, InteractionPolicy,
    Modifier, MouseButton, MouseEvent,
};

use crate::actions::background_effect;
use crate::tree::{AXElement, surface_read};

const OPERATION: &str = "mouse-click";
const SHOWS_MENU: &str = "shows_menu";
const OPENS_DIALOG: &str = "opens_dialog";
const ANCESTOR_LIMIT: usize = 4;

/// What a window-relative click could take from the user: a context menu, and
/// the element under the point may declare a menu or a dialog itself, at that
/// element or within four ancestors of it.
#[derive(Debug, Clone, Copy)]
pub(super) struct ClickForeground {
    shows_menu: bool,
    declared: Option<DeclaredEffect>,
}

impl ClickForeground {
    pub(super) fn read(
        event: &MouseEvent,
        hit: Option<&AXElement>,
        policy: InteractionPolicy,
        deadline: Deadline,
    ) -> Result<Self, AdapterError> {
        let shows_menu = shows_context_menu(event);
        let declared = match hit {
            _ if shows_menu => None,
            Some(hit) => declared_effect(hit, policy, deadline)?,
            None if policy.allow_focus_steal => None,
            None => Some(declared_unreadable()),
        };
        Ok(Self {
            shows_menu,
            declared,
        })
    }
}

/// Runs the PID-targeted click only when `policy` permits the foreground
/// `effects` names, so a refused click never falls through to a second send.
pub(super) fn deliver_pid_click(
    effects: ClickForeground,
    policy: InteractionPolicy,
    deliver: impl FnOnce() -> Result<(), AdapterError>,
) -> Result<(), AdapterError> {
    refuse(effects, policy)?;
    deliver()
}

/// Refuses unsent when `policy` does not permit what `effects` declares.
fn refuse(effects: ClickForeground, policy: InteractionPolicy) -> Result<(), AdapterError> {
    if effects.shows_menu {
        return background_effect::require(policy, Effect::FocusSteal, OPERATION, SHOWS_MENU);
    }
    match effects.declared {
        Some(declared) => {
            background_effect::require(policy, declared.effect, OPERATION, declared.kind)
        }
        None => Ok(()),
    }
}

/// Refuses unsent when a press on `element`, or on one of its four nearest
/// ancestors, declares a foreground effect.
pub(super) fn refuse_press(
    element: &AXElement,
    policy: InteractionPolicy,
    deadline: Deadline,
) -> Result<(), AdapterError> {
    refuse(
        ClickForeground {
            shows_menu: false,
            declared: declared_effect(element, policy, deadline)?,
        },
        policy,
    )
}

/// Whether the platform answers the click with a context menu: any right click,
/// and a left click held with Ctrl, which macOS treats the same way.
fn shows_context_menu(event: &MouseEvent) -> bool {
    let controlled = event
        .modifiers
        .iter()
        .any(|modifier| modifier.generic() == Modifier::Ctrl);
    match event.button {
        MouseButton::Right => true,
        MouseButton::Left => controlled,
        MouseButton::Middle => false,
    }
}

fn declared_unreadable() -> DeclaredEffect {
    DeclaredEffect {
        effect: Effect::FocusSteal,
        kind: OPENS_DIALOG,
    }
}

/// The foreground effect `element` or one of its four nearest ancestors
/// declares. A parent that cannot be read ends the walk as one that may open a
/// dialog, so an unverifiable ancestor is never assumed safe.
fn declared_effect(
    element: &AXElement,
    policy: InteractionPolicy,
    deadline: Deadline,
) -> Result<Option<DeclaredEffect>, AdapterError> {
    if policy.allow_focus_steal {
        return Ok(None);
    }
    let mut request = ActionRequest::headless(Action::Click);
    request.policy = policy;
    let mut current = element.clone();
    for _ in 0..=ANCESTOR_LIMIT {
        if let Some(declared) = background_effect::foreground_effect(&current, &request, deadline) {
            return Ok(Some(declared));
        }
        match surface_read::element(&current, "AXParent", deadline) {
            Ok(Some(parent)) => current = parent,
            Ok(None) => return Ok(None),
            Err(_) => return Ok(Some(declared_unreadable())),
        }
    }
    Ok(None)
}

#[cfg(test)]
#[path = "window_click_policy_tests.rs"]
mod tests;
