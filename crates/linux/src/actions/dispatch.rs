use std::sync::Arc;

use agent_desktop_core::actions::TypingMode;
use agent_desktop_core::{
    Action, ActionRequest, ActionResult, ActionStep, AdapterError, Deadline, DeliverySemantics,
    ErrorCode, InteractionLease, InteractionPolicy, NativeHandle, StepMechanism,
};
use serde_json::json;

use super::call::{Target, verify_process};
use super::click::activate;
use super::focus::focus;
use super::scroll::scroll_wrap::scroll_to;
use super::select::select;
use super::select::select_route::{LivePointer, Pointer};
use super::toggle_pointer::{headless_refusal, toggle_by_pointer};
use super::toggle_state::{set_expanded, toggle_reporting};
use super::write::value_write::{clear, set_value, type_text};
use crate::input::deliver::ensure_budget;
use crate::input::physical::target_pointer::ClickSpec;
use crate::input::physical::target_world::LiveWorld;
use crate::input::physical::{target_keyboard, target_pointer};
use crate::system::SharedBus;
use crate::system::display::session_capabilities::SessionCapabilities;
use crate::system::process::consent_surface::refuse_consent_surface;
use crate::tree::capabilities::action_names::toggle_verbs;
use crate::tree::{AtspiElement, atspi_element};

#[path = "dispatch_leg.rs"]
mod leg;
use leg::{Leg, leg_of, missing_element, unsupported_action};

fn handled_by_core(action: &Action) -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionNotSupported,
        format!("{} requires adapter-level handling", action.name()),
    )
    .with_disposition(DeliverySemantics::not_delivered())
}

fn target_element<'a>(
    handle: &'a NativeHandle,
    action: &Action,
) -> Result<Option<&'a AtspiElement>, AdapterError> {
    if matches!(action, Action::PressKey(_)) && handle.is_null() {
        return Ok(None);
    }
    atspi_element(handle).map(Some)
}

fn reaches_physical_without_verb(action: &Action) -> bool {
    matches!(
        action,
        Action::Click | Action::RightClick | Action::TypeText(_)
    )
}

pub(super) fn has_no_verb(error: &AdapterError) -> bool {
    error.code == ErrorCode::ActionNotSupported
        && error
            .details
            .as_ref()
            .and_then(|details| details.get("semantic_verb"))
            .is_some_and(|verb| verb == "absent")
}

fn name_stopped_target(
    mut error: AdapterError,
    pid: u32,
    is_stopped: impl Fn(u32) -> bool,
) -> AdapterError {
    let uncertain = error.disposition == DeliverySemantics::uncertain();
    if error.code == ErrorCode::Timeout && uncertain && is_stopped(pid) {
        let mut details = error.details.take().unwrap_or_else(|| json!({}));
        if let Some(map) = details.as_object_mut() {
            map.insert("target_stopped".to_owned(), json!(true));
        }
        error.details = Some(details);
    }
    error
}

pub(crate) fn grab_focus_if_allowed(
    policy: InteractionPolicy,
    grab: impl FnOnce() -> Result<ActionResult, AdapterError>,
) -> Result<ActionResult, AdapterError> {
    if !policy.allow_focus_steal {
        return Err(agent_desktop_core::foreground_denied(
            "Moving the focus to this element takes the focus from the user's window, which the interaction policy does not allow",
            "focus",
            "Component.GrabFocus",
            policy,
        ));
    }
    grab()
}

fn falls_back_to_semantic(error: &AdapterError) -> bool {
    let unaimable = error
        .details
        .as_ref()
        .and_then(|details| details.get("check"))
        .is_some_and(|check| check == "geometry");
    error.disposition == DeliverySemantics::not_delivered()
        && (error.code == ErrorCode::ActionNotSupported || unaimable)
}

pub(crate) fn physical_first(
    physical: impl FnOnce() -> Result<ActionResult, AdapterError>,
    semantic: impl FnOnce() -> Result<ActionResult, AdapterError>,
) -> Result<ActionResult, AdapterError> {
    match physical() {
        Err(error) if falls_back_to_semantic(&error) => semantic().map(|mut result| {
            result.steps.insert(
                0,
                ActionStep::skipped("physical_input")
                    .with_mechanism(StepMechanism::PhysicalSynthetic),
            );
            result.details.get_or_insert_with(|| json!({}))["physical_fallback"] = json!({
                "code": error.code,
                "message": error.message,
                "details": error.details,
            });
            result
        }),
        other => other,
    }
}

fn right_click_dispatch(
    policy: InteractionPolicy,
    physical: impl FnOnce() -> Result<ActionResult, AdapterError>,
    semantic: impl FnOnce() -> Result<ActionResult, AdapterError>,
) -> Result<ActionResult, AdapterError> {
    if policy.is_headed() && policy.allow_cursor_move {
        physical_first(physical, semantic)
    } else {
        semantic()
    }
}

pub(crate) fn refuse_before_scroll(
    bus: &SharedBus,
    caps: &Arc<SessionCapabilities>,
    handle: &NativeHandle,
    request: &ActionRequest,
    lease: &InteractionLease,
) -> Result<(), AdapterError> {
    crate::tree::menu::menu_resolve::require_mapped_popup(bus, caps, handle, lease.deadline())?;
    let Action::Select(display_value) = &request.action else {
        return Ok(());
    };
    let target = Target {
        bus,
        caps,
        handle,
        element: atspi_element(handle)?,
        deadline: lease.deadline(),
    };
    super::select::select_route::refuse_unroutable(&target, display_value)
}

pub(crate) fn execute_action(
    bus: &SharedBus,
    caps: &Arc<SessionCapabilities>,
    handle: &NativeHandle,
    request: ActionRequest,
    lease: &InteractionLease,
) -> Result<ActionResult, AdapterError> {
    let deadline = lease.deadline();
    super::foreground::observed(
        request.policy,
        || crate::system::focus::focus_front::read_front(deadline),
        crate::system::focus::focus_front::give_back_count,
        || run_action(bus, caps, handle, request, lease),
    )
}

fn run_action(
    bus: &SharedBus,
    caps: &Arc<SessionCapabilities>,
    handle: &NativeHandle,
    request: ActionRequest,
    lease: &InteractionLease,
) -> Result<ActionResult, AdapterError> {
    let deadline = lease.deadline();
    let element = target_element(handle, &request.action)?;
    deadline.ensure_remaining()?;
    let Some(element) = element else {
        return deliver(bus, &request.action, None, &request, lease);
    };
    verify_process(bus, element, request.expected_process(), deadline)?;
    refuse_consent_surface(element.pid(), deadline)?;
    let target = Target {
        bus,
        caps,
        handle,
        element,
        deadline,
    };
    let semantic = match &request.action {
        Action::Click if request.policy.is_headed() && request.policy.allow_cursor_move => {
            physical_first(
                || deliver(bus, &request.action, Some(element), &request, lease),
                || activate(&target, &Action::Click),
            )
        }
        Action::Click => activate(&target, &Action::Click),
        Action::RightClick => right_click_dispatch(
            request.policy,
            || deliver(bus, &request.action, Some(element), &request, lease),
            || activate(&target, &Action::RightClick),
        ),
        Action::Toggle => toggled(&target, None, &request, bus, lease),
        Action::Check => toggled(&target, Some(true), &request, bus, lease),
        Action::Uncheck => toggled(&target, Some(false), &request, bus, lease),
        Action::Expand => set_expanded(&target, true),
        Action::Collapse => set_expanded(&target, false),
        Action::Select(display_value) => {
            let pointer = request.policy.is_headed().then_some(LivePointer {
                bus,
                lease,
                policy: request.policy,
            });
            select(
                &target,
                display_value,
                pointer.as_ref().map(|pointer| pointer as &dyn Pointer),
                request.policy.allow_focus_steal,
            )
        }
        Action::SetFocus => {
            let pointer = LivePointer {
                bus,
                lease,
                policy: request.policy,
            };
            grab_focus_if_allowed(request.policy, || focus(&target, Some(&pointer)))
        }
        Action::SetValue(text) => set_value(&target, text, request.policy),
        Action::Clear => clear(&target, request.policy),
        Action::TypeText(text)
            if request.typing_mode == TypingMode::FixedIntervalUnit || text.is_empty() =>
        {
            if request.policy.is_headed() {
                physical_first(
                    || deliver(bus, &request.action, Some(element), &request, lease),
                    || type_text(&target, text, request.policy),
                )
            } else {
                type_text(&target, text, request.policy)
            }
        }
        Action::TypeText(text) => {
            crate::actions::typing::type_text(bus, &target, text, &request, lease)
        }
        Action::ScrollTo => scroll_to(bus, caps, handle, lease),
        Action::DoubleClick | Action::TripleClick | Action::Scroll(_, _) | Action::PressKey(_) => {
            deliver(bus, &request.action, Some(element), &request, lease)
        }
        Action::Hover | Action::Drag(_) | Action::KeyDown(_) | Action::KeyUp(_) => {
            Err(handled_by_core(&request.action))
        }
    };
    match semantic {
        Err(error) if reaches_physical_without_verb(&request.action) && has_no_verb(&error) => {
            match &request.action {
                Action::TypeText(text)
                    if request.typing_mode == TypingMode::EchoPaced && !text.is_empty() =>
                {
                    crate::actions::typing::type_physical(bus, &target, text, &request, lease)
                }
                _ => deliver(bus, &request.action, Some(element), &request, lease),
            }
        }
        other => other.map_err(|error| {
            name_stopped_target(
                error,
                element.pid(),
                crate::system::process::proc_stat::is_stopped,
            )
        }),
    }
}

fn toggled(
    target: &Target<'_>,
    desired: Option<bool>,
    request: &ActionRequest,
    bus: &SharedBus,
    lease: &InteractionLease,
) -> Result<ActionResult, AdapterError> {
    match toggle_reporting(target, desired, false, toggle_verbs(desired)) {
        Err(error) if request.policy.is_headed() && has_no_verb(&error) => {
            let pointer = LivePointer {
                bus,
                lease,
                policy: request.policy,
            };
            toggle_by_pointer(target, desired, &pointer)
        }
        Err(error) if !request.policy.is_headed() => Err(headless_refusal(error, target.caps)),
        other => other,
    }
}

pub(crate) fn deliver(
    bus: &SharedBus,
    action: &Action,
    element: Option<&AtspiElement>,
    request: &ActionRequest,
    lease: &InteractionLease,
) -> Result<ActionResult, AdapterError> {
    deliver_in(
        &LiveWorld::new(bus, lease),
        action,
        element,
        request,
        lease.deadline(),
    )
}

pub(crate) fn deliver_in(
    world: &LiveWorld<'_>,
    action: &Action,
    element: Option<&AtspiElement>,
    request: &ActionRequest,
    deadline: Deadline,
) -> Result<ActionResult, AdapterError> {
    ensure_budget(deadline)?;
    let verified = request.verified_point().cloned();
    let steps = match (leg_of(action, element.is_some())?, element) {
        (Leg::GlobalPress, _) => {
            let Action::PressKey(combo) = action else {
                return Err(unsupported_action(action.name()));
            };
            target_keyboard::press_key_global_steps(world, combo, deadline)?
        }
        (Leg::Keys, Some(target)) => {
            target_keyboard::target_steps(world, target, action, request.policy, deadline)?
        }
        (Leg::Click(button, count), Some(target)) => {
            let spec = ClickSpec {
                button,
                count,
                verified,
            };
            target_pointer::click_steps(world, target, spec, request.policy, deadline)?
        }
        (Leg::Scroll(direction, amount), Some(target)) => target_pointer::scroll_steps(
            world,
            target,
            target_pointer::wheel_deltas(&direction, amount),
            request.policy,
            deadline,
        )?,
        (_, None) => return Err(missing_element(action.name())),
    };
    Ok(crate::input::held_sweep::with_release_details(
        ActionResult::from_execution(action, steps),
    ))
}

#[cfg(test)]
#[path = "physical_target_tests.rs"]
pub(crate) mod tests;

#[cfg(test)]
#[path = "dispatch_tests.rs"]
mod dispatch_tests;
