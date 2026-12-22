use agent_desktop_core::{
    Action, ActionResult, ActionStep, AdapterError, Deadline, InteractionPolicy, KeyCombo,
    StepMechanism,
};

use crate::input::deliver::{Delivery, Gate};
use crate::input::deliver::{ensure_budget, ensure_keyboard_policy};
use crate::input::physical::frame_active::ActiveGate;
use crate::input::physical::target_world::LiveWorld;
use crate::system::display::session_route::{Intent, Route};
use crate::tree::AtspiElement;

pub(crate) fn target_steps(
    world: &LiveWorld<'_>,
    element: &AtspiElement,
    action: &Action,
    policy: InteractionPolicy,
    deadline: Deadline,
) -> Result<Vec<ActionStep>, AdapterError> {
    let operation = match key_operation(action)? {
        Some(operation) => operation,
        None => return Ok(Vec::new()),
    };
    ensure_keyboard_policy(policy)?;
    ensure_budget(deadline)?;
    let route = world.route(Intent::Keyboard, deadline)?;
    world.held_input_recordable(&route)?;
    let active = ActiveGate::new(world, element, &route, deadline);
    let prepared =
        crate::input::physical::keyboard_focus::prepare(world, element, policy, deadline)?;
    let mut gate = || {
        active.check()?;
        if world.target_focused(element, deadline)? {
            world.confirm_keyboard_recipient(deadline)
        } else {
            Err(crate::input::physical::keyboard_focus::refused())
        }
    };
    let delivery = (|| {
        active.settle()?;
        gate()?;
        send_action(world, &route, action, &mut gate, deadline)
    })()
    .map_err(|error| prepared.account(error))?;
    crate::input::held_sweep::keep_reported(&delivery);
    Ok(vec![physical_step(&route, operation)])
}

fn send_action(
    world: &LiveWorld<'_>,
    route: &Route,
    action: &Action,
    gate: Gate<'_>,
    deadline: Deadline,
) -> Result<Delivery, AdapterError> {
    match (action, key_sender(route)) {
        (Action::TypeText(text), KeySender::Plans) => {
            let map = world.keymap(deadline)?;
            let plans = crate::input::keyboard::text_plan::plan_text(&map, text)?;
            world.send_plans(plans, gate, deadline)
        }
        (Action::TypeText(text), KeySender::Keysyms) => {
            let chunks = crate::input::keyboard::text_plan::plan_text_keysyms(text);
            world.send_keysyms(&chunks, gate, deadline)
        }
        (Action::PressKey(combo), _) => {
            send_combo(world, route, &Chord::to_seat(combo), gate, deadline)
        }
        _ => Err(AdapterError::not_supported(action.name())),
    }
}

/// Presses a chord on the seat behind the consent gate, which answers once
/// before the session opens and again before every pressing batch.
pub(crate) fn press_key_global_steps(
    world: &LiveWorld<'_>,
    combo: &KeyCombo,
    deadline: Deadline,
) -> Result<Vec<ActionStep>, AdapterError> {
    ensure_budget(deadline)?;
    let mut gate = || world.confirm_keyboard_recipient(deadline);
    gate()?;
    let route = world.route(Intent::Keyboard, deadline)?;
    let delivery = send_combo(world, &route, &Chord::to_seat(combo), &mut gate, deadline)?;
    crate::input::held_sweep::keep_reported(&delivery);
    Ok(vec![physical_step(&route, "press_key")])
}

/// A chord and, for a window-scoped press, the X client that must hold the
/// input focus around every burst.
pub(crate) struct Chord<'a> {
    pub(crate) combo: &'a KeyCombo,
    pub(crate) receiver: Option<u32>,
}

impl<'a> Chord<'a> {
    fn to_seat(combo: &'a KeyCombo) -> Self {
        Self {
            combo,
            receiver: None,
        }
    }
}

/// Presses a chord for one process under the caller's focus gate. The gate
/// decides whether the keys may go; the focus-steal policy only words the
/// refusal, because an application that owns the active window is the target
/// whatever the policy says.
pub(crate) fn press_for_process(
    world: &LiveWorld<'_>,
    chord: &Chord<'_>,
    policy: InteractionPolicy,
    gate: Gate<'_>,
    deadline: Deadline,
) -> Result<ActionResult, AdapterError> {
    ensure_budget(deadline)?;
    let route = world.route(Intent::Keyboard, deadline)?;
    let mut worded_gate = || gate().map_err(|error| worded_for(error, policy, &route));
    worded_gate()?;
    let delivery = send_combo(world, &route, chord, &mut worded_gate, deadline)?;
    let result = ActionResult::from_execution(
        &Action::PressKey(chord.combo.clone()),
        vec![physical_step(&route, "press_key")],
    );
    Ok(if delivery.emergency_release_posted {
        result.with_details(serde_json::json!({
            "emergency_release_posted": true,
            "emergency_release_acknowledged": true,
        }))
    } else {
        result
    })
}

pub(crate) fn worded_for(
    mut error: AdapterError,
    policy: InteractionPolicy,
    route: &Route,
) -> AdapterError {
    let focus = error
        .details
        .as_ref()
        .and_then(|details| details.get("check"))
        .and_then(serde_json::Value::as_str)
        == Some("window_active");
    if !focus {
        return error;
    }
    let (message, suggestion) = if !matches!(route, Route::X11(_)) {
        (
            "The target application's active window could not be confirmed, so no key was sent",
            "On Wayland, bring the target window to the front yourself, then use global press without --app, --window-id or --headed; global keys go to the focused window and automatic activation is unavailable".to_owned(),
        )
    } else if policy.allow_focus_steal {
        (
            "Focus on the target application could not be confirmed, so no key was sent",
            "Retry once the target application owns the active window; a menu or dialog of another application can hold the keyboard".to_owned(),
        )
    } else {
        (
            "The target application's active window could not be confirmed and focus changes are not allowed, so no key was sent",
            agent_desktop_core::headed_mode_suggestion(
                "activates the target window before sending synthetic keys",
            ),
        )
    };
    error.message = message.to_owned();
    error.suggestion = Some(suggestion);
    error
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeySender {
    Plans,
    Keysyms,
}

pub(crate) fn key_sender(route: &Route) -> KeySender {
    match route {
        Route::X11(_) => KeySender::Plans,
        Route::MutterRemoteDesktop
        | Route::VirtualDevices
        | Route::PortalEis
        | Route::PortalScreenshot
        | Route::WlScreenCopy
        | Route::WlClipboardTool
        | Route::WlDataControl
        | Route::Unknown
        | Route::Unavailable(_) => KeySender::Keysyms,
    }
}

pub(crate) fn key_operation(action: &Action) -> Result<Option<&'static str>, AdapterError> {
    match action {
        Action::TypeText(text) if text.is_empty() => Ok(None),
        Action::TypeText(_) => Ok(Some("type_text")),
        Action::PressKey(_) => Ok(Some("press_key")),
        _ => Err(AdapterError::not_supported(action.name())),
    }
}

fn send_combo(
    world: &LiveWorld<'_>,
    route: &Route,
    chord: &Chord<'_>,
    gate: Gate<'_>,
    deadline: Deadline,
) -> Result<Delivery, AdapterError> {
    match key_sender(route) {
        KeySender::Plans => {
            let map = world.keymap(deadline)?;
            let mut plan = crate::input::keyboard::key_plan::plan_combo(&map, chord.combo)?;
            plan.receiver = chord.receiver;
            world.send_plans(vec![plan], gate, deadline)
        }
        KeySender::Keysyms => {
            let keys = crate::input::keyboard::key_plan::plan_keysyms(chord.combo)?;
            world.send_keysyms(&[keys], gate, deadline)
        }
    }
}

pub(crate) fn physical_step(route: &Route, operation: &'static str) -> ActionStep {
    let typing = operation == "type_text";
    let label = match (route, typing) {
        (Route::X11(_), true) => "XTEST.type_text",
        (Route::X11(_), false) => "XTEST.press_key",
        (Route::VirtualDevices, true) => "VirtualKeyboard.type_text",
        (Route::VirtualDevices, false) => "VirtualKeyboard.press_key",
        (Route::PortalEis, true) => "EisInput.type_text",
        (Route::PortalEis, false) => "EisInput.press_key",
        (
            Route::MutterRemoteDesktop
            | Route::PortalScreenshot
            | Route::WlScreenCopy
            | Route::WlClipboardTool
            | Route::WlDataControl
            | Route::Unknown
            | Route::Unavailable(_),
            true,
        ) => "RemoteDesktop.type_text",
        (
            Route::MutterRemoteDesktop
            | Route::PortalScreenshot
            | Route::WlScreenCopy
            | Route::WlClipboardTool
            | Route::WlDataControl
            | Route::Unknown
            | Route::Unavailable(_),
            false,
        ) => "RemoteDesktop.press_key",
    };
    ActionStep::succeeded(label)
        .with_mechanism(StepMechanism::PhysicalSynthetic)
        .with_verified(false)
}

#[cfg(test)]
#[path = "target_keyboard_tests.rs"]
mod tests;
