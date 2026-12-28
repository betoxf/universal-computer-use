//! Chooses the compositor source that lists a session's displays.
//!
//! Property: the sources a session reaches are a pure function of its kind.
//! Wayland tries Mutter and then the output layout: a source that answers `Some`
//! wins, no later source runs, and an error stops the walk. X11 reads RandR
//! and takes only Mutter's scales beside it, and an unavailable session
//! reaches no source at all. No module outside `backend` names a source.
use std::path::Path;

use agent_desktop_core::{AdapterError, Deadline, DisplayInfo};

use super::{mutter, wayland_output, x11};
use crate::system::display::session_capabilities::DesktopTransport;

/// The first source that answers, in order; an error stops the walk.
pub(super) fn first_answer<T>(
    sources: &[&dyn Fn() -> Result<Option<T>, AdapterError>],
) -> Result<Option<T>, AdapterError> {
    for source in sources {
        if let Some(found) = source()? {
            return Ok(Some(found));
        }
    }
    Ok(None)
}

/// The sources `session` reaches, as one direct dispatch over closures so the
/// session's order is provable without a live compositor.
fn dispatch<T>(
    session: &DesktopTransport,
    wayland: &dyn Fn(&Path) -> Result<Option<T>, AdapterError>,
    x11: &dyn Fn(&str) -> Result<Option<T>, AdapterError>,
) -> Result<Option<T>, AdapterError> {
    match session {
        DesktopTransport::Wayland(socket) => wayland(socket),
        DesktopTransport::X11Native(display) => x11(display),
        DesktopTransport::BusOnly(_) => Ok(None),
    }
}

/// The displays Mutter or `wl_output` report on the Wayland socket `socket`.
pub(crate) fn wayland_displays(
    socket: &Path,
    deadline: Deadline,
) -> Result<Option<Vec<DisplayInfo>>, AdapterError> {
    let mutter = || mutter::displays(deadline);
    let wl_output = || wayland_output::displays(socket, deadline);
    first_answer(&[&mutter, &wl_output])
}

/// The displays the session's first answering source reports, or `None` where
/// no source answers.
pub(crate) fn displays(
    session: &DesktopTransport,
    deadline: Deadline,
) -> Result<Option<Vec<DisplayInfo>>, AdapterError> {
    dispatch(
        session,
        &|socket| wayland_displays(socket, deadline),
        &|display| x11::displays(display, deadline),
    )
}

#[cfg(test)]
#[path = "select_tests.rs"]
mod tests;
