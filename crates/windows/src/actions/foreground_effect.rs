//! What a Windows press does to the user's foreground session, and the gate
//! that refuses one under a policy without focus steal.
//!
//! The client is created with `AutoSetFocus` off, so a control pattern call
//! takes no foreground (A31-1, A31-2, A31-5). A menu bar, a menu and a menu item
//! show a menu, and so does a right click; a combo box, a split button and any
//! control advertising ExpandCollapse open a popup (C5, C6); a label ending in
//! an ellipsis ("…" U+2026 or "..."), trailing whitespace trimmed, predicts a
//! dialog. It predicts rather than proves, and `IsDialog` only shows the element
//! is a dialog surface: no property says a press opens a window.
//!
//! A property left unanswered, or answered in a form that is not evidence, is
//! never read as "no effect": `Unknown` counts as one that may open a dialog,
//! while `Absent` is a provider that does not implement it. A window-relative
//! click reads the element under the point and every ancestor up to the window
//! that owns it, and only an element reporting both that window's handle and its
//! process ends the walk; a chain that runs out, leaves the window or cannot be
//! read is refused, not sent.

use crate::tree::properties::{PropertyOutcome, PropertyValue};
use agent_desktop_core::{
    Action, AdapterError, Deadline, DeclaredEffect, Effect, InteractionPolicy,
};

/// The operation a window-relative click reports a refusal as.
const OPERATION: &str = "mouse-click";

/// `details.kind` for a press that shows the user a menu.
const SHOWS_MENU: &str = "shows_menu";
/// `details.kind` for a press that opens a popup over the user's window.
const OPENS_POPUP: &str = "opens_popup";
/// `details.kind` for a press that may open a window.
const OPENS_DIALOG: &str = "opens_dialog";

/// The control types a press shows a menu from: menu bar (50010), menu (50009)
/// and menu item (50011).
const MENU_SURFACES: [i32; 3] = [50010, 50009, 50011];

/// The control types a press opens a popup from: combo box (50003) and split
/// button (50031).
const POPUP_OWNERS: [i32; 2] = [50003, 50031];

/// A tree item (50024) uses `ExpandCollapse` for inline branch expansion and
/// selects on click without opening a popup.
const TREE_ITEM: i32 = 50024;

/// How many ancestors a window-relative click reads before the chain counts as
/// unproven: deep enough for a framed document, bounded for a broken chain.
const ANCESTOR_LIMIT: usize = 16;

/// What a press can take from the user's foreground.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ForegroundEffect {
    ShowsMenu,
    OpensPopup,
    OpensDialog,
}

impl ForegroundEffect {
    fn declare(self) -> DeclaredEffect {
        DeclaredEffect {
            effect: Effect::FocusSteal,
            kind: match self {
                Self::ShowsMenu => SHOWS_MENU,
                Self::OpensPopup => OPENS_POPUP,
                Self::OpensDialog => OPENS_DIALOG,
            },
        }
    }
}

/// What one press target reports, each property keeping its three read states.
#[derive(Debug, Clone, PartialEq)]
struct PressTarget {
    control_type: PropertyOutcome,
    name: PropertyOutcome,
    expands: PropertyOutcome,
    dialog: PropertyOutcome,
}

impl PressTarget {
    /// Whether a property went unanswered or is not evidence, so the target was
    /// never fully observed.
    fn has_unread(&self) -> bool {
        [&self.control_type, &self.name, &self.expands, &self.dialog]
            .into_iter()
            .any(|outcome| !matches!(outcome, PropertyOutcome::Known(_) | PropertyOutcome::Absent))
    }

    /// Whether the name ends in an ellipsis, the mark of a command that opens a
    /// window.
    fn asks_a_question(&self) -> bool {
        let PropertyOutcome::Known(PropertyValue::Text(name)) = &self.name else {
            return false;
        };
        let name = name.trim_end();
        name.ends_with('…') || name.ends_with("...")
    }
}

/// The effect `action` on `target` declares. A menu surface declares for every
/// press; a popup opens from a click or an expand only; and a select picks a
/// value out of a list that is already open, so it predicts no dialog.
fn press_effect(action: &Action, target: &PressTarget) -> Option<ForegroundEffect> {
    if matches!(action, Action::RightClick) {
        return Some(ForegroundEffect::ShowsMenu);
    }
    if !presses(action) {
        return None;
    }
    if target.has_unread() {
        return Some(ForegroundEffect::OpensDialog);
    }
    let Some(control_type) = target.control_type.number() else {
        return Some(ForegroundEffect::OpensDialog);
    };
    if MENU_SURFACES.contains(&control_type) {
        return Some(ForegroundEffect::ShowsMenu);
    }
    if opens_the_popup(action)
        && (POPUP_OWNERS.contains(&control_type)
            || (control_type != TREE_ITEM && target.expands.flag() == Some(true)))
    {
        return Some(ForegroundEffect::OpensPopup);
    }
    (presses_a_command(action) && target.asks_a_question()).then_some(ForegroundEffect::OpensDialog)
}

fn presses(action: &Action) -> bool {
    matches!(action, Action::RightClick)
        || opens_the_popup(action)
        || presses_a_command(action)
        || matches!(action, Action::Select(_))
}

/// Whether `action` opens the popup a control holds its choices in.
fn opens_the_popup(action: &Action) -> bool {
    matches!(action, Action::Click | Action::Expand)
}

/// Whether `action` presses a control the way a pointing device does.
fn presses_a_command(action: &Action) -> bool {
    matches!(
        action,
        Action::Click | Action::Toggle | Action::Check | Action::Uncheck
    )
}

/// The top-level window a point was verified to belong to, and its process.
#[derive(Debug, Clone, Copy)]
pub(crate) struct WindowScope {
    pub hwnd: isize,
    pub pid: u32,
}

/// Where an element's own window handle and process put it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WindowStep {
    /// The window's own element, which ends a walk.
    Boundary,
    /// Inside the window, below the element that reported its handle.
    Inside,
    /// Another process's element, so the walk has left the window.
    Outside,
    /// The handle or the process could not be read.
    Unknown,
}

/// The step an element that reported `hwnd` for `pid` takes. Only the window's
/// own element ends a walk; a foreign process or an unreadable pair proves
/// nothing.
fn window_step(identity: Option<(isize, u32)>, window: WindowScope) -> WindowStep {
    match identity {
        Some((_, pid)) if pid != window.pid => WindowStep::Outside,
        Some((hwnd, _)) if hwnd == window.hwnd => WindowStep::Boundary,
        Some(_) => WindowStep::Inside,
        None => WindowStep::Unknown,
    }
}

/// One step up a press chain, from the element under a point toward the window
/// that owns it.
#[derive(Debug)]
enum Climb<Node> {
    Inside(Node),
    Boundary,
    Unknown,
}

/// The chain step a window step and its parent decide; anything else is unproven.
fn chain_step<Node>(step: WindowStep, parent: Option<Node>) -> Climb<Node> {
    match (step, parent) {
        (WindowStep::Boundary, _) => Climb::Boundary,
        (WindowStep::Inside, Some(parent)) => Climb::Inside(parent),
        _ => Climb::Unknown,
    }
}

/// The first effect `action` declares along a press chain from `start` up to the
/// window that owns it. A chain that runs out or cannot be read is unproven.
fn chain_effect<Node>(
    action: &Action,
    start: Node,
    mut target: impl FnMut(&Node) -> PressTarget,
    mut climb: impl FnMut(&Node) -> Climb<Node>,
    expired: impl Fn() -> bool,
) -> Option<ForegroundEffect> {
    if !presses(action) {
        return None;
    }
    let mut current = start;
    for _ in 0..=ANCESTOR_LIMIT {
        if expired() {
            return Some(ForegroundEffect::OpensDialog);
        }
        if let Some(effect) = press_effect(action, &target(&current)) {
            return Some(effect);
        }
        match climb(&current) {
            Climb::Inside(parent) => current = parent,
            Climb::Boundary => return None,
            Climb::Unknown => return Some(ForegroundEffect::OpensDialog),
        }
    }
    Some(ForegroundEffect::OpensDialog)
}

/// Refuses a window-relative click `policy` does not allow, as unsent, and
/// presses nothing when it does.
pub(crate) fn gated<T>(
    policy: InteractionPolicy,
    declared: Option<DeclaredEffect>,
    press: impl FnOnce() -> Result<T, AdapterError>,
) -> Result<T, AdapterError> {
    if let Some(declared) = declared {
        policy
            .require(declared.effect, OPERATION)
            .map_err(|error| {
                error
                    .with_details(serde_json::json!({
                        "foreground_effect": true,
                        "kind": declared.kind,
                    }))
                    .unsent()
            })?;
    }
    press()
}

/// The declared effect of a read that runs only when `policy` forbids the
/// foreground.
fn declared_under(
    policy: InteractionPolicy,
    read: impl FnOnce() -> Option<ForegroundEffect>,
) -> Option<DeclaredEffect> {
    (!policy.allow_focus_steal)
        .then(read)
        .flatten()
        .map(ForegroundEffect::declare)
}

#[cfg(target_os = "windows")]
mod imp {
    use super::{
        Action, Climb, Deadline, DeclaredEffect, InteractionPolicy, PressTarget, WindowScope,
        WindowStep, chain_effect, chain_step, declared_under, window_step,
    };
    use crate::tree::automation::automation_client;
    use crate::tree::element::UIAElement;
    use crate::tree::properties::property_ids::TreeProperty;
    use crate::tree::properties::read_one;
    use crate::tree::walk::walker_source::parent_step;
    use agent_desktop_core::ActionRequest;
    use uiautomation::UITreeWalker;

    /// The effect `request` declares on `element`, reading nothing for a policy
    /// that permits the foreground or an action that presses nothing.
    pub(crate) fn declared(
        element: &UIAElement,
        request: &ActionRequest,
        deadline: Deadline,
    ) -> Option<DeclaredEffect> {
        declared_under(request.policy, || {
            chain_effect(
                &request.action,
                element.clone(),
                read_target,
                |_| Climb::Boundary,
                || deadline.is_expired(),
            )
        })
    }

    /// The effect a window-relative click declares, read from the element the
    /// hit test returned up to the window that owns it, so no ancestor between
    /// that element and the actionable one is skipped.
    pub(crate) fn window_click_effect(
        hit: &UIAElement,
        window: WindowScope,
        policy: InteractionPolicy,
        deadline: Deadline,
    ) -> Option<DeclaredEffect> {
        declared_under(policy, || {
            let walker = automation_client()
                .ok()
                .and_then(|client| client.get_raw_view_walker().ok());
            chain_effect(
                &Action::Click,
                hit.clone(),
                read_target,
                |element| climb(element, walker.as_ref(), window),
                || deadline.is_expired(),
            )
        })
    }

    /// Where `element` stands relative to the window, for a caller that must not
    /// walk above it.
    pub(crate) fn window_step_of(element: &UIAElement, window: WindowScope) -> WindowStep {
        window_step(identity_of(element), window)
    }

    fn read_target(element: &UIAElement) -> PressTarget {
        PressTarget {
            control_type: read_one(element, TreeProperty::ControlType),
            name: read_one(element, TreeProperty::Name),
            expands: read_one(element, TreeProperty::ExpandCollapseAvailable),
            dialog: read_one(element, TreeProperty::IsDialog),
        }
    }

    /// One step up the chain, ending only at the element that reports both the
    /// window's handle and its process; everything else unproven is `Unknown`.
    fn climb(
        element: &UIAElement,
        walker: Option<&UITreeWalker>,
        window: WindowScope,
    ) -> Climb<UIAElement> {
        let step = window_step_of(element, window);
        let parent = if step == WindowStep::Inside {
            walker.and_then(|walker| parent_step(walker, element).ok().flatten())
        } else {
            None
        };
        chain_step(step, parent)
    }

    /// The window handle and process an element reports, `None` if either failed.
    fn identity_of(element: &UIAElement) -> Option<(isize, u32)> {
        let pid = element.0.get_process_id().ok()?;
        Some((own_window_handle(element)?, pid))
    }

    fn own_window_handle(element: &UIAElement) -> Option<isize> {
        use windows::Win32::Foundation::HWND;

        let handle: HWND = element.0.get_native_window_handle().ok()?.into();
        Some(handle.0 as isize)
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use super::{Deadline, DeclaredEffect, InteractionPolicy, WindowScope, WindowStep};
    use crate::tree::element::UIAElement;
    use agent_desktop_core::ActionRequest;

    pub(crate) fn declared(
        _: &UIAElement,
        _: &ActionRequest,
        _: Deadline,
    ) -> Option<DeclaredEffect> {
        None
    }

    pub(crate) fn window_click_effect(
        _: &UIAElement,
        _: WindowScope,
        _: InteractionPolicy,
        _: Deadline,
    ) -> Option<DeclaredEffect> {
        None
    }

    pub(crate) fn window_step_of(_: &UIAElement, _: WindowScope) -> WindowStep {
        WindowStep::Unknown
    }
}

pub(crate) use imp::{declared, window_click_effect, window_step_of};

#[cfg(test)]
#[path = "foreground_effect_tests.rs"]
mod tests;
