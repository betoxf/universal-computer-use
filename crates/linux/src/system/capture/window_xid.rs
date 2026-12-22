use std::sync::Arc;

use agent_desktop_core::{AdapterError, Deadline, ErrorCode, ProcessIdentity, WindowInfo};

use crate::system::bus::window_id;
use crate::system::display::session_capabilities::SessionCapabilities;
use crate::system::process::liveness::{Liveness, liveness};
use crate::system::registry::listed_window::ListedWindow;
use crate::system::window::native_correlation::NativeCorrelation;
use crate::system::window::surface_read::read_surface;
use crate::system::window::surface_state::{Owner, SurfaceState};
use crate::system::x11::X11Read;
use crate::system::{SharedBus, shell};
use crate::tree::AtspiElement;

fn not_found(detail: &str) -> AdapterError {
    AdapterError::new(ErrorCode::WindowNotFound, detail)
        .with_suggestion("Run 'list-windows' to see the windows that exist now")
}

fn refusal(code: ErrorCode, message: &str, suggestion: &str) -> AdapterError {
    AdapterError::new(code, message).with_suggestion(suggestion)
}

/// The window as the listing reports it now and what the displays say about
/// it, or the error of a window that is no longer the one that was named.
pub(crate) fn settle(
    found: Option<(ListedWindow, SurfaceState)>,
) -> Result<(WindowInfo, SurfaceState), AdapterError> {
    let Some((window, state)) = found else {
        return Err(not_found("The window is no longer open"));
    };
    match state.owner {
        Owner::Same(_) => Ok((window.info, state)),
        Owner::Replaced => Err(not_found(
            "The window id now belongs to a different process",
        )),
        Owner::Gone | Owner::Unknown => Err(not_found("The window is no longer open")),
    }
}

/// Reads the window and its state once: the strict resolution and the X11
/// client of a capture come from the same reading.
pub(crate) fn read_window(
    bus: &SharedBus,
    caps: &Arc<SessionCapabilities>,
    window: &WindowInfo,
    deadline: Deadline,
) -> Result<(WindowInfo, SurfaceState), AdapterError> {
    let (bus_name, path) = window_id::decode(&window.id)?;
    if shell::is_shell_window(window) {
        shell::hit::verify(bus, &window.id, deadline)?;
        return Ok((window.clone(), SurfaceState::unread(X11Read::Unavailable)));
    }
    let Some(instance) = window
        .process_instance
        .as_deref()
        .filter(|instance| !instance.is_empty())
    else {
        return Err(AdapterError::new(
            ErrorCode::StaleRef,
            "The stored window has no process-instance token to verify",
        ));
    };
    let pid = window.pid.get();
    if liveness(pid, instance) == Liveness::Stopped {
        return Err(AdapterError::app_unresponsive(&window.app));
    }
    let frame = AtspiElement::new(bus_name, path, pid);
    let stored = ProcessIdentity::new(window.pid, instance);
    settle(read_surface(bus, caps, &frame, Some(&stored), deadline)?)
}

/// The id a capture may use, or the named error for every other outcome.
pub(crate) fn xid_or_error(correlation: X11Read<NativeCorrelation>) -> Result<u32, AdapterError> {
    match correlation {
        X11Read::Ready(NativeCorrelation::UniqueBijection(id)) => Ok(id),
        X11Read::Ready(NativeCorrelation::Ambiguous(ids)) => Err(refusal(
            ErrorCode::AmbiguousTarget,
            "More than one X11 window matches this window",
            "Close the duplicate windows or give them distinct titles, then retry",
        )
        .with_details(serde_json::json!({ "candidates": ids.len() }))),
        X11Read::Ready(NativeCorrelation::Incomplete) => Err(refusal(
            ErrorCode::ActionFailed,
            "No X11 window of the window manager matches this window",
            "Run 'list-windows' to refresh the window, then retry",
        )),
        X11Read::NoManager => Err(refusal(
            ErrorCode::PlatformNotSupported,
            "A window cannot be captured without a running window manager",
            "Start a window manager in this X11 session, or capture the screen instead",
        )),
        X11Read::Unavailable | X11Read::NotX11 => Err(refusal(
            ErrorCode::PlatformNotSupported,
            "The X11 display could not be read to find the window",
            "Run inside an X11 session whose display answers",
        )),
    }
}

#[cfg(test)]
#[path = "window_xid_tests.rs"]
mod tests;
