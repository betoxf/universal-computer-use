//! A click at a screen point of an application that stays behind the user's
//! windows. Unlike `window_click`, it does not refuse a covered point: the
//! user's own windows usually lie over such an application, and on a display
//! nobody looks at its windows lie over each other. The click is posted to the
//! application for one of its windows, so nothing above that window sees it.
//! A plain click first presses the accessibility element under the point.

use agent_desktop_core::{
    AdapterError, Deadline, DeliveryOutcome, ErrorCode, MouseEvent, OperationReport, Point,
    find_actionable, is_plain_click,
};

use super::ax_perform::{advertises_action, perform_observed_action};
use crate::input::mouse::window_click_pid::WindowClickRoute;
use crate::system::window::cg_window::{WindowRecord, WindowRecordScope, window_records_until};
use crate::system::window::cg_window_stack::capture_stack_once;
use crate::system::window::stack_window::StackWindow;
use crate::system::window::window_resolve::parse_window_number;
use crate::tree::{element_for_pid, hit_test::hit_at_position, surface_read};

const PRESS: &str = "AXPress";

pub(crate) fn click_app(
    pid: i32,
    window_id: Option<&str>,
    event: MouseEvent,
    deadline: Deadline,
) -> Result<OperationReport, AdapterError> {
    let wanted = window_id.map(window_number).transpose()?;
    let stack = capture_stack_once(deadline)?;
    let showing: Vec<_> = stack.iter().filter(|window| window.pid == pid).collect();
    if is_plain_click(&event)
        && is_topmost(&showing, &event.point, wanted)
        && press_element_at(pid, &event.point, deadline)?
    {
        return Ok(OperationReport::background_click(&event, true));
    }
    let records = window_records_until(deadline, WindowRecordScope::Pid(pid))?;
    let window = target_window(&records, &showing, &event.point, wanted)
        .ok_or_else(|| no_window_at_point(wanted.is_some()))?;
    let local = Point {
        x: event.point.x - window.bounds.x,
        y: event.point.y - window.bounds.y,
    };
    let route = WindowClickRoute::new(pid, window.window_number, &local, &event.point)?;
    super::window_click::deliver(&route, &event, deadline, &mut || Ok(()))?;
    Ok(OperationReport::background_click(&event, false))
}

/// Window ids are `w-` and the window's number, as `list-windows` gives them.
fn window_number(id: &str) -> Result<i64, AdapterError> {
    parse_window_number(id).ok_or_else(|| {
        AdapterError::new(ErrorCode::InvalidArgs, format!("'{id}' is not a window id"))
            .with_suggestion("Pass an id from list-windows, such as w-1234")
    })
}

/// Whether the accessibility element under the point belongs to the window the
/// click is for: it belongs to the application's frontmost one there. `showing`
/// is front to back.
fn is_topmost(showing: &[&StackWindow], point: &Point, wanted: Option<i64>) -> bool {
    wanted.is_none_or(|wanted| {
        showing
            .iter()
            .find(|window| window.covers(point))
            .is_some_and(|top| top.window_number == wanted)
    })
}

/// The window a click at the point is for: the one `wanted` names, wherever it
/// lies among the application's others, or else the frontmost there. `records`
/// comes in no stacking order, `showing` is front to back, and a window it
/// leaves out lies behind those it holds.
fn target_window<'a>(
    records: &'a [WindowRecord],
    showing: &[&StackWindow],
    point: &Point,
    wanted: Option<i64>,
) -> Option<&'a WindowRecord> {
    let depth = |number: i64| {
        showing
            .iter()
            .position(|window| window.window_number == number)
            .unwrap_or(usize::MAX)
    };
    records
        .iter()
        .filter(|record| record.bounds.contains(point))
        .filter(|record| wanted.is_none_or(|wanted| record.window_number == wanted))
        .min_by_key(|record| depth(record.window_number))
}

fn no_window_at_point(named: bool) -> AdapterError {
    let (message, suggestion) = if named {
        (
            "That window of this app is not at that point",
            "Run list-windows for the window's bounds",
        )
    } else {
        (
            "No window of this app is on screen at that point",
            "Run list-windows; a hidden or minimized app has no window to click",
        )
    };
    AdapterError::new(ErrorCode::ElementNotFound, message)
        .with_suggestion(suggestion)
        .unsent()
}

/// Presses the element under the point, or the nearest ancestor of it that
/// takes a press. `false` means nothing there does.
fn press_element_at(pid: i32, point: &Point, deadline: Deadline) -> Result<bool, AdapterError> {
    let Some(hit) = hit_at_position(&element_for_pid(pid), point, deadline) else {
        return Ok(false);
    };
    let pressable = find_actionable(
        hit,
        |element| Ok::<_, AdapterError>(advertises_action(element, PRESS, deadline) == Some(true)),
        |element| {
            Ok(surface_read::element(element, "AXParent", deadline)
                .ok()
                .flatten())
        },
    )?;
    let Some(element) = pressable else {
        return Ok(false);
    };
    let outcome = perform_observed_action(&element, PRESS, deadline)?;
    Ok(outcome != DeliveryOutcome::NotDelivered)
}

#[cfg(test)]
#[path = "background_click_tests.rs"]
mod tests;
