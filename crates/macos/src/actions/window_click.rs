//! A click at a window-relative point, delivered without raising the window,
//! moving the pointer or taking focus. The ladder: resolve the live window,
//! refuse a point outside it, press the accessibility element under the point,
//! and only when nothing there can be pressed (or the click is not a plain left
//! click) refuse a covered point and post a PID-targeted click stamped with the
//! window. A click that would show a menu or open a dialog is refused unsent
//! with `POLICY_DENIED` before either mechanism runs, unless the policy allows
//! taking the foreground.

use agent_desktop_core::{
    ActionResult, ActionStep, AdapterError, Deadline, DeliveryObservation, DeliveryOutcome,
    DeliverySemantics, ErrorCode, InteractionPolicy, MouseEvent, MouseEventKind, OperationReport,
    OperationTarget, Point, Rect, StepMechanism, covered, find_actionable, is_plain_click, soft,
    to_screen,
};
use core_graphics::event::{CGEventType, EventField};
use std::time::Duration;

use super::DeliveryTracker;
use super::ax_perform::{advertises_action, perform_observed_action};
use super::window_click_policy::{ClickForeground, deliver_pid_click, refuse_press};
use crate::input::mouse::window_click_pid::WindowClickRoute;
use crate::input::mouse::{
    create_event_with_source, down_type, ensure_budget, event_flags, event_source, sleep_bounded,
    to_cg_button, up_type,
};
use crate::system::window::cg_window::WindowRecord;
use crate::system::window::cg_window_stack::capture_stack_once;
use crate::system::window::stack_window::StackWindow;
use crate::system::window::window_address::{WindowUse, elements_for_known_number};
use crate::system::window::window_resolve::{exact_record, parse_window_number, window_not_found};
use crate::tree::hit_test::hit_at_position;
use crate::tree::{AXElement, element_for_pid, properties::ax_ipc, surface_read};

const PRESS: &str = "AXPress";
const PRESS_HOLD: Duration = Duration::from_millis(10);
const REPEAT_GAP: Duration = Duration::from_millis(30);

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Refusal {
    UnknownWindow,
    NotOnScreen,
    FrameChanged,
    CoveredByOtherProcess { pid: i32, window_number: i64 },
    LowerSibling { window_number: i64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Landed {
    Pressed(DeliveryObservation),
    PidEvent,
}

pub(crate) fn click_window(
    window_id: &str,
    event: MouseEvent,
    policy: InteractionPolicy,
    deadline: Deadline,
) -> Result<OperationReport, AdapterError> {
    click_resolved(window_id, event, policy, deadline)
        .map_err(|error| DeliveryTracker::default().annotate(error))
}

fn click_resolved(
    window_id: &str,
    event: MouseEvent,
    policy: InteractionPolicy,
    deadline: Deadline,
) -> Result<OperationReport, AdapterError> {
    let record = live_record(window_id, deadline)?;
    let (pid, number, frame) = (record.pid, record.window_number, record.bounds);
    let window = record.into_window_info(false, None, false)?;
    let screen = to_screen(&frame, &event.point)?;
    let target = OperationTarget::for_window(&window)?;
    let probe = probe_at(pid, number, &screen, deadline)?;
    let landed = run(
        is_plain_click(&event),
        || press_rung(probe.as_ref(), policy, deadline),
        || {
            let hit = probe.as_ref().map(|probe| &probe.hit);
            let effects = ClickForeground::read(&event, hit, policy, deadline)?;
            deliver_pid_click(effects, policy, || {
                let route = WindowClickRoute::new(pid, number, &event.point, &screen)?;
                deliver(&route, &event, deadline, &mut || {
                    let stack = capture_stack_once(deadline)?;
                    admit(&stack, number, &frame, &screen)
                        .map_err(|refusal| refusal.into_error(window_id))
                })
            })
        },
    )?;
    Ok(OperationReport::new(report(landed), target))
}

fn live_record(window_id: &str, deadline: Deadline) -> Result<WindowRecord, AdapterError> {
    parse_window_number(window_id)
        .filter(|number| u32::try_from(*number).is_ok())
        .ok_or_else(|| Refusal::UnknownWindow.into_error(window_id))?;
    exact_record(window_id, deadline)
}

/// The press rung runs for a plain left click only, because a press cannot
/// carry a button, a count or modifiers. The PID event runs only when the press
/// rung found nothing pressable; a press failure ends the ladder.
pub(super) fn run(
    plain_click: bool,
    press: impl FnOnce() -> Result<Option<DeliveryObservation>, AdapterError>,
    pid_event: impl FnOnce() -> Result<(), AdapterError>,
) -> Result<Landed, AdapterError> {
    if plain_click {
        if let Some(observation) = press()? {
            return Ok(Landed::Pressed(observation));
        }
    }
    pid_event()?;
    Ok(Landed::PidEvent)
}

/// Admits the click when no visible window above the target holds the screen
/// point. A window of another process above it would take the click; a window
/// of the same application above it means the click could reorder the app's
/// windows.
pub(super) fn admit(
    stack: &[StackWindow],
    target: i64,
    frame: &Rect,
    screen: &Point,
) -> Result<(), Refusal> {
    let record = stack
        .iter()
        .find(|record| record.window_number == target)
        .filter(|record| record.visible)
        .ok_or(Refusal::NotOnScreen)?;
    if &record.bounds != frame {
        return Err(Refusal::FrameChanged);
    }
    let covering = stack
        .iter()
        .take_while(|above| above.window_number != target)
        .find(|above| above.covers(screen));
    match covering {
        None => Ok(()),
        Some(above) if above.pid == record.pid => Err(Refusal::LowerSibling {
            window_number: above.window_number,
        }),
        Some(above) => Err(Refusal::CoveredByOtherProcess {
            pid: above.pid,
            window_number: above.window_number,
        }),
    }
}

impl Refusal {
    pub(super) fn into_error(self, window_id: &str) -> AdapterError {
        let error = match self {
            Self::UnknownWindow => window_not_found(window_id),
            Self::NotOnScreen => AdapterError::new(
                ErrorCode::ActionNotSupported,
                "Window-relative clicks require an on-screen window",
            ),
            Self::FrameChanged => {
                AdapterError::new(ErrorCode::StaleRef, "Window frame changed before the click")
                    .with_suggestion("Run 'list-windows' again before retrying")
            }
            Self::CoveredByOtherProcess { pid, window_number } => {
                covered("Another application's window covers that point of the window")
                    .with_details(serde_json::json!({
                        "covering_pid": pid,
                        "covering_window": format!("w-{window_number}"),
                    }))
            }
            Self::LowerSibling { window_number } => AdapterError::new(
                ErrorCode::ActionNotSupported,
                "Clicking a window behind another window of its app can change window order",
            )
            .with_details(serde_json::json!({
                "covering_window": format!("w-{window_number}"),
            }))
            .with_suggestion("Use a ref action or choose the frontmost window of that app"),
        };
        error.with_disposition(DeliverySemantics::not_delivered())
    }
}

fn report(landed: Landed) -> ActionResult {
    let result = ActionResult::delivered_unverified("mouse-click");
    let step = match landed {
        Landed::Pressed(DeliveryObservation::Verified) => {
            return result
                .with_steps(vec![press_step().with_verified(true)])
                .with_verified_delivery();
        }
        Landed::Pressed(_) => press_step().with_verified(false),
        Landed::PidEvent => ActionStep::succeeded("CGEventPostToPid")
            .with_mechanism(StepMechanism::PhysicalSynthetic)
            .with_verified(false),
    };
    result.with_steps(vec![step])
}

fn press_step() -> ActionStep {
    ActionStep::succeeded(PRESS).with_mechanism(StepMechanism::SemanticApi)
}

/// The element under a screen point of the window, and the nearest ancestor of
/// it that advertises `AXPress`. The hit element must belong to the target
/// window and process, so a popup or a window of another application at the
/// same point is never pressed or read for its foreground effect.
struct HitProbe {
    hit: AXElement,
    pressable: Option<AXElement>,
}

fn probe_at(
    pid: i32,
    number: i64,
    screen: &Point,
    deadline: Deadline,
) -> Result<Option<HitProbe>, AdapterError> {
    let listed = soft(elements_for_known_number(
        pid,
        number,
        WindowUse::Observation,
        deadline,
    ))?;
    let Some(window) = listed.and_then(|windows| windows.into_iter().next()) else {
        return Ok(None);
    };
    let Some(hit) = hit_at_position(&element_for_pid(pid), screen, deadline) else {
        return Ok(None);
    };
    if !belongs_to(&hit, pid, &window, deadline)? {
        return Ok(None);
    }
    let pressable = find_actionable(
        hit.clone(),
        |element| Ok::<_, AdapterError>(advertises_action(element, PRESS, deadline) == Some(true)),
        |element| {
            Ok(surface_read::element(element, "AXParent", deadline)
                .ok()
                .flatten())
        },
    )?;
    Ok(Some(HitProbe { hit, pressable }))
}

/// Presses the element under the point, unless the policy refuses what that
/// press would show the user. Both the element under the point and the element
/// whose press is sent are read, so a label on one and `AXPress` on the other
/// are each caught. `None` means nothing there can be pressed.
fn press_rung(
    probe: Option<&HitProbe>,
    policy: InteractionPolicy,
    deadline: Deadline,
) -> Result<Option<DeliveryObservation>, AdapterError> {
    let Some(probe) = probe else {
        return Ok(None);
    };
    let Some(element) = probe.pressable.as_ref() else {
        return Ok(None);
    };
    refuse_press(&probe.hit, policy, deadline)?;
    if !crate::tree::properties::capabilities::same_element(&probe.hit, element) {
        refuse_press(element, policy, deadline)?;
    }
    Ok(match perform_observed_action(element, PRESS, deadline)? {
        DeliveryOutcome::Delivered(observation) => Some(observation),
        _ => None,
    })
}

fn belongs_to(
    hit: &AXElement,
    pid: i32,
    window: &AXElement,
    deadline: Deadline,
) -> Result<bool, AdapterError> {
    if ax_ipc::pid(hit, deadline) != Ok(pid) {
        return Ok(false);
    }
    let role = soft(surface_read::string(hit, "AXRole", deadline))?.flatten();
    let owner = if role.as_deref() == Some("AXWindow") {
        Some(hit.clone())
    } else {
        soft(surface_read::element(hit, "AXWindow", deadline))?.flatten()
    };
    Ok(owner
        .is_some_and(|owner| crate::tree::properties::capabilities::same_element(&owner, window)))
}

pub(super) fn deliver(
    route: &WindowClickRoute,
    event: &MouseEvent,
    deadline: Deadline,
    verify: &mut dyn FnMut() -> Result<(), AdapterError>,
) -> Result<(), AdapterError> {
    let MouseEventKind::Click { count } = event.kind else {
        return Err(AdapterError::new(
            ErrorCode::InvalidArgs,
            "Window input requires a mouse click",
        )
        .unsent());
    };
    let source = event_source()?;
    let cg_button = to_cg_button(&event.button);
    let (down_type, up_type) = (down_type(&event.button), up_type(&event.button));
    let flags = event_flags(&event.modifiers);
    let make = |event_type| {
        create_event_with_source(&source, event_type, route.screen(), cg_button, flags)
    };
    let mut delivery = DeliveryTracker::default();
    let moved = make(CGEventType::MouseMoved)?;
    verify()?;
    route.stamp(&moved);
    moved.post_to_pid(route.pid());
    delivery.mark_delivered();
    sleep_bounded(deadline, REPEAT_GAP, delivery)?;
    for state in 1..=count {
        ensure_budget(deadline, delivery)?;
        let down = make(down_type).map_err(|error| delivery.annotate(error))?;
        let up = make(up_type).map_err(|error| delivery.annotate(error))?;
        down.set_integer_value_field(EventField::MOUSE_EVENT_CLICK_STATE, i64::from(state));
        up.set_integer_value_field(EventField::MOUSE_EVENT_CLICK_STATE, i64::from(state));
        verify().map_err(|error| delivery.annotate(error))?;
        route.stamp(&down);
        down.post_to_pid(route.pid());
        delivery.mark_delivered();
        let held = sleep_bounded(deadline, PRESS_HOLD, delivery);
        route.stamp(&up);
        up.post_to_pid(route.pid());
        held?;
        if state < count {
            sleep_bounded(deadline, REPEAT_GAP, delivery)?;
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "window_click_tests.rs"]
mod tests;
