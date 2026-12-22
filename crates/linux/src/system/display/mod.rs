use agent_desktop_core::{AdapterError, Deadline, DisplayInfo, ErrorCode, Rect};

use self::display_error::{DisplayCause, display_cause_error};
use self::session_capabilities::{DISPLAY_VARIABLE, DesktopTransport, SessionCapabilities};
use super::x11::{MonitorFault, X11Monitor};
use crate::system::display::backend::LogicalMonitor;

fn wayland_missing() -> AdapterError {
    AdapterError::new(
        ErrorCode::PlatformNotSupported,
        "Displays cannot be listed on this Wayland session",
    )
    .with_suggestion(
        "Run under a compositor that answers the Mutter DisplayConfig interface, \
         or the wl_output and xdg_output protocols",
    )
}

fn unreadable() -> AdapterError {
    AdapterError::internal("The display server's monitor list could not be read")
        .with_suggestion("Retry once the X session answers")
}

pub(crate) fn finished<T>(
    display: &str,
    outcome: Option<Result<T, MonitorFault>>,
) -> Result<T, AdapterError> {
    match outcome {
        Some(Ok(value)) => Ok(value),
        Some(Err(fault)) => Err(fault_error(display, Some(fault))),
        None => Err(fault_error(display, None)),
    }
}

/// The answer for a monitor read that failed or never finished: a refusal and
/// an address nobody answers at are permanent and say so, a read that ran out
/// of time is a timeout, and only a reply that could not be used is the
/// generic read failure.
pub(crate) fn fault_error(display: &str, fault: Option<MonitorFault>) -> AdapterError {
    match fault {
        Some(MonitorFault::Denied(reason)) => {
            display_cause_error(&DisplayCause::AuthRefused { reason })
        }
        Some(MonitorFault::Unreachable(detail)) => {
            let detail = format!("{DISPLAY_VARIABLE}={display}: {detail}");
            let cause = if detail.to_ascii_lowercase().contains("connection refused") {
                DisplayCause::Refused { detail }
            } else {
                DisplayCause::Missing { address: detail }
            };
            display_cause_error(&cause)
        }
        Some(MonitorFault::Unreadable) => unreadable(),
        None => display_cause_error(&DisplayCause::Silent),
    }
}

fn scale_of(monitor: &X11Monitor, logical: &[LogicalMonitor]) -> f64 {
    logical
        .iter()
        .find(|candidate| {
            candidate.connectors.iter().any(|connector| {
                connector == &monitor.name || monitor.connectors.contains(connector)
            })
        })
        .map(|candidate| candidate.scale)
        .unwrap_or(1.0)
}

fn primaries_first(displays: &mut [DisplayInfo]) {
    displays.sort_by(|left, right| {
        right
            .is_primary
            .cmp(&left.is_primary)
            .then_with(|| left.id.cmp(&right.id))
    });
}

fn assemble(monitors: Vec<X11Monitor>, logical: &[LogicalMonitor]) -> Vec<DisplayInfo> {
    let mut displays: Vec<DisplayInfo> = monitors
        .into_iter()
        .map(|monitor| {
            let scale = scale_of(&monitor, logical);
            DisplayInfo {
                id: monitor.name,
                bounds: Rect::from(monitor.bounds),
                is_primary: monitor.primary,
                scale,
            }
        })
        .collect();
    if !displays.iter().any(|display| display.is_primary)
        && let Some(first) = displays.first_mut()
    {
        first.is_primary = true;
    }
    primaries_first(&mut displays);
    displays
}

pub(crate) fn wayland_displays(logical: Vec<LogicalMonitor>) -> Vec<DisplayInfo> {
    let mut displays: Vec<DisplayInfo> = logical
        .into_iter()
        .map(|monitor| DisplayInfo {
            id: monitor.connectors.join("+"),
            bounds: Rect {
                x: f64::from(monitor.x),
                y: f64::from(monitor.y),
                width: f64::from(monitor.width),
                height: f64::from(monitor.height),
            },
            is_primary: monitor.primary,
            scale: monitor.scale,
        })
        .collect();
    primaries_first(&mut displays);
    displays
}

fn unavailable(desktop: &DesktopTransport) -> Result<Vec<DisplayInfo>, AdapterError> {
    match desktop {
        DesktopTransport::Wayland(_) => Err(wayland_missing()),
        DesktopTransport::X11Native(_) => Err(unreadable()),
        DesktopTransport::BusOnly(cause) => Err(display_cause_error(cause)),
    }
}

/// The X11 answer. Mutter only supplies scales there, so a Mutter that
/// failed or ran out of time leaves every scale at one, and the RandR
/// monitors are still reported.
pub(crate) fn decide_x11(
    monitors: Result<Vec<X11Monitor>, AdapterError>,
    mutter: Result<Option<Vec<LogicalMonitor>>, AdapterError>,
) -> Result<Vec<DisplayInfo>, AdapterError> {
    let scales = mutter.unwrap_or(None);
    Ok(assemble(monitors?, scales.as_deref().unwrap_or_default()))
}

/// The displays of a Wayland session from its first answering backend.
pub(crate) fn list_wayland_displays(deadline: Deadline) -> Result<Vec<DisplayInfo>, AdapterError> {
    let caps = SessionCapabilities::current();
    let DesktopTransport::Wayland(socket) = caps.desktop() else {
        return unavailable(caps.desktop());
    };
    backend::wayland_displays(socket, deadline)?.map_or_else(|| Err(wayland_missing()), Ok)
}

/// Lists the session's displays. On X11 the monitor list comes from RandR
/// and Mutter's `DisplayConfig` supplies each monitor's scale where it
/// answers; on Wayland Mutter is the only measured source and a session
/// without it is `PLATFORM_NOT_SUPPORTED`.
pub(crate) fn list_displays(deadline: Deadline) -> Result<Vec<DisplayInfo>, AdapterError> {
    list_displays_in(&SessionCapabilities::current(), deadline)
}

/// `list_displays` for the session `caps` describes.
pub(crate) fn list_displays_in(
    caps: &SessionCapabilities,
    deadline: Deadline,
) -> Result<Vec<DisplayInfo>, AdapterError> {
    match backend::displays(caps.desktop(), deadline)? {
        Some(displays) => Ok(displays),
        None => unavailable(caps.desktop()),
    }
}

#[cfg(test)]
#[path = "display_tests.rs"]
mod tests;

pub(crate) mod backend;
pub(crate) mod display_error;
pub(crate) mod endpoint_socket;
pub(crate) mod session_capabilities;
mod session_generation;
pub(crate) mod session_route;
pub(crate) mod session_services;
pub(crate) mod session_status;
pub(crate) mod wayland_outputs;
pub(crate) mod wayland_registry;
