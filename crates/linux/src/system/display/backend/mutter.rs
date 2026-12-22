use std::collections::HashMap;
use std::time::Duration;

use agent_desktop_core::{AdapterError, Deadline, DisplayInfo, ErrorCode};
use zbus::Connection;
use zbus::zvariant::OwnedValue;

use crate::system::bus::bus_deadline::within;
use crate::system::bus::bus_slice::within_slice;
use crate::system::bus::session_bus::SessionBus;
use crate::system::display::wayland_displays;

const SERVICE: &str = "org.gnome.Mutter.DisplayConfig";
const PATH: &str = "/org/gnome/Mutter/DisplayConfig";
const INTERFACE: &str = "org.gnome.Mutter.DisplayConfig";
const LOGICAL_LAYOUT: u32 = 1;

/// The share of a session listing a Mutter probe may take: a compositor that
/// does not answer within it is absent, so the next source still runs.
const OPTIONAL_SLICE: Duration = Duration::from_millis(500);

/// One logical monitor as Mutter reports it. The reply carries position,
/// scale, transform, the primary flag and the connectors driving it, but no
/// size; the size is derived from the driving monitor's current mode, turned by
/// the transform and, in a logical layout, divided by the scale.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LogicalMonitor {
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) width: i32,
    pub(crate) height: i32,
    pub(crate) scale: f64,
    pub(crate) primary: bool,
    pub(crate) connectors: Vec<String>,
}

type Properties = HashMap<String, OwnedValue>;
type Spec = (String, String, String, String);
type Mode = (String, i32, i32, f64, f64, Vec<f64>, Properties);
type Physical = (Spec, Vec<Mode>, Properties);
type Logical = (i32, i32, f64, u32, bool, Vec<Spec>, Properties);
type Reply = (u32, Vec<Physical>, Vec<Logical>, Properties);

fn flag(properties: &Properties, key: &str) -> Option<bool> {
    properties
        .get(key)
        .and_then(|value| value.downcast_ref::<bool>().ok())
}

fn logical_layout(properties: &Properties) -> bool {
    properties
        .get("layout-mode")
        .and_then(|value| value.downcast_ref::<u32>().ok())
        == Some(LOGICAL_LAYOUT)
}

/// Whether a monitor's transform trades its two dimensions, as a quarter turn
/// does. `None` is a transform the reply does not describe, whose size would be
/// a guess.
fn trades_dimensions(transform: u32) -> Option<bool> {
    match transform {
        0 | 2 | 4 | 6 => Some(false),
        1 | 3 | 5 | 7 => Some(true),
        _ => None,
    }
}

fn current_size(modes: &[Mode]) -> Option<(i32, i32)> {
    modes
        .iter()
        .find(|mode| flag(&mode.6, "is-current") == Some(true))
        .map(|mode| (mode.1, mode.2))
}

fn monitor_size(monitors: &[Physical], specs: &[Spec]) -> Option<(i32, i32)> {
    specs.iter().find_map(|spec| {
        let monitor = monitors.iter().find(|monitor| monitor.0.0 == spec.0)?;
        current_size(&monitor.1)
    })
}

/// The monitor's size on the desktop: its current mode's size, turned by the
/// transform, then divided by the scale when the layout is logical. `None` is
/// a transform this tool cannot turn, because the reply describes only the
/// eight transforms of the Wayland protocol.
fn desktop_size(
    monitors: &[Physical],
    specs: &[Spec],
    scale: f64,
    logical: bool,
    transform: u32,
) -> Option<(i32, i32)> {
    let trades = trades_dimensions(transform)?;
    let (width, height) = monitor_size(monitors, specs).unwrap_or((0, 0));
    let (width, height) = match trades {
        true => (height, width),
        false => (width, height),
    };
    if !logical || scale <= 0.0 {
        return Some((width, height));
    }
    Some((
        (f64::from(width) / scale).round() as i32,
        (f64::from(height) / scale).round() as i32,
    ))
}

pub(crate) fn unknown_transform(transform: u32) -> AdapterError {
    AdapterError::new(
        ErrorCode::PlatformNotSupported,
        format!("The compositor reports monitor transform {transform}, which this tool cannot turn"),
    )
    .with_suggestion(
        "Set the monitor to one of the eight transforms Wayland defines, or read the layout with the compositor's own settings",
    )
    .with_details(serde_json::json!({ "reason": "monitor_transform", "transform": transform }))
}

fn assemble(reply: Reply) -> Result<Vec<LogicalMonitor>, AdapterError> {
    let (_, monitors, logical, properties) = reply;
    let layout_is_logical = logical_layout(&properties);
    logical
        .into_iter()
        .map(|(x, y, scale, transform, primary, specs, _)| {
            let (width, height) =
                desktop_size(&monitors, &specs, scale, layout_is_logical, transform)
                    .ok_or_else(|| unknown_transform(transform))?;
            Ok(LogicalMonitor {
                x,
                y,
                width,
                height,
                scale,
                primary,
                connectors: specs.into_iter().map(|spec| spec.0).collect(),
            })
        })
        .collect()
}

async fn get_current_state(
    session: Connection,
) -> Option<Result<Vec<LogicalMonitor>, AdapterError>> {
    let reply = session
        .call_method(Some(SERVICE), PATH, Some(INTERFACE), "GetCurrentState", &())
        .await
        .ok()?;
    let body = reply.body().deserialize::<Reply>().ok()?;
    Some(assemble(body))
}

fn open_session(
    open_within: Deadline,
    deadline: Deadline,
) -> Result<Option<Connection>, AdapterError> {
    match SessionBus::get(open_within) {
        Ok(session) => Ok(Some(session)),
        Err(_) if !deadline.is_expired() => Ok(None),
        Err(error) => Err(error),
    }
}

/// What one Mutter probe saw inside its slice: `Ok(None)` when the bus or the
/// call did not answer in time, the reply this tool could not turn as an
/// error, and the monitors when they arrived.
fn probe(
    deadline: Deadline,
) -> Result<Option<Result<Vec<LogicalMonitor>, AdapterError>>, AdapterError> {
    let Some(session) = open_session(deadline.capped(OPTIONAL_SLICE), deadline)? else {
        return Ok(None);
    };
    within(deadline, async {
        Ok(within_slice(OPTIONAL_SLICE, get_current_state(session)).await)
    })
    .map(Option::flatten)
}

/// The compositor's logical monitor list on a Wayland session. Only the
/// deadline itself and a monitor this tool cannot turn are errors; a Mutter
/// that spends its slice without answering is absent, so the `wl_output`
/// source still runs with the rest of the deadline.
fn logical_monitors(deadline: Deadline) -> Result<Option<Vec<LogicalMonitor>>, AdapterError> {
    probe(deadline)?.transpose()
}

/// Like `logical_monitors`, but a reply this tool cannot use is absent too: an
/// X11 listing reads its bounds from RandR and takes only the scales from here.
pub(super) fn logical_monitors_within(
    deadline: Deadline,
) -> Result<Option<Vec<LogicalMonitor>>, AdapterError> {
    Ok(probe(deadline)?.and_then(Result::ok))
}

/// The displays Mutter reports on a Wayland session.
pub(super) fn displays(deadline: Deadline) -> Result<Option<Vec<DisplayInfo>>, AdapterError> {
    let Some(logical) = logical_monitors(deadline)? else {
        return Ok(None);
    };
    Ok(Some(wayland_displays(logical)))
}

#[cfg(test)]
#[path = "mutter_tests.rs"]
mod tests;
