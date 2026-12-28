//! The X11 cursor overlay: windows drawn by the renderer process of the
//! display.
use x11rb::connection::Connection;
use x11rb::cookie::{Cookie, VoidCookie};
use x11rb::errors::ConnectionError;
use x11rb::protocol::shape::{ConnectionExt as _, SK};
use x11rb::protocol::xproto::*;
use x11rb::rust_connection::RustConnection;
use x11rb::x11_utils::TryParse;

use agent_desktop_core::{AdapterError, CursorOverlayControl, Deadline, FileLock};

use crate::system::display::display_error::display_cause_error;
use crate::system::display::session_capabilities::SessionCapabilities;
use crate::system::display::session_route::{Intent, Refusal, Route, route_for};
use crate::system::display::session_services::Facts;

#[path = "cursor_overlay_capture.rs"]
mod capture;
#[path = "cursor_overlay_draw.rs"]
mod draw;
#[path = "cursor_overlay_visual.rs"]
mod visual;

pub(crate) use capture::with_hidden;
pub(super) use draw::{Overlay, Shape};

pub(super) fn error(detail: impl std::fmt::Display) -> AdapterError {
    AdapterError::internal("The X11 cursor overlay could not be updated")
        .with_platform_detail(detail.to_string())
}

pub(super) fn checked(
    request: Result<VoidCookie<'_, RustConnection>, ConnectionError>,
) -> Result<(), AdapterError> {
    request.map_err(error)?.check().map_err(error)
}

pub(super) fn replied<R: TryParse>(
    request: Result<Cookie<'_, RustConnection, R>, ConnectionError>,
) -> Result<R, AdapterError> {
    request.map_err(error)?.reply().map_err(error)
}

pub(super) fn connect(display: &str) -> Result<(RustConnection, usize), AdapterError> {
    let (connection, root) = crate::system::x11::protocol::open(display)
        .ok_or_else(|| error("The display did not answer the cursor connection"))?;
    let index = connection
        .setup()
        .roots
        .iter()
        .position(|screen| screen.root == root)
        .ok_or_else(|| error("The cursor display has no root screen"))?;
    Ok((connection, index))
}

pub(crate) fn update(control: &CursorOverlayControl) -> Result<(), AdapterError> {
    control.validate()?;
    let deadline = Deadline::after(4_000)?;
    let caps = SessionCapabilities::current();
    match route_for(&caps, &Facts::UNREAD, Intent::CursorOverlay) {
        Route::X11(_) => {
            let display = caps.require_x11(deadline)?;
            crate::system::overlay::renderer::client::update(display, control, deadline)
        }
        Route::Unavailable(Refusal::NoDisplay(cause)) => Err(display_cause_error(&cause)),
        _ => Err(AdapterError::not_supported("cursor overlay on Wayland")
            .with_details(serde_json::json!({"rendered": false, "cause": "wayland_session"}))),
    }
}

/// The lock that keeps a capture and an overlay update from overlapping.
pub(super) fn exclusive(deadline: Deadline, purpose: &str) -> Result<FileLock, AdapterError> {
    let root = agent_desktop_core::session::agent_desktop_dir().map_err(error)?;
    FileLock::acquire(&root.join(".x11-cursor.lock"), deadline, purpose)
}

/// Ends the windows an older version left on the display with
/// `RETAIN_PERMANENT` for `session`. They have no renderer to ask.
pub(super) fn remove_retained(display: &str, session: &str) -> Result<(), AdapterError> {
    let (connection, index) = connect(display)?;
    let root = connection.setup().roots[index].root;
    let atom = replied(connection.intern_atom(false, OWNER))?.atom;
    for window in replied(connection.query_tree(root))?.children {
        let Ok(property) = connection
            .get_property(false, window, atom, AtomEnum::STRING, 0, 1024)
            .map_err(error)?
            .reply()
        else {
            continue;
        };
        let Ok((owner, _)) = serde_json::from_slice::<(String, Option<String>)>(&property.value)
        else {
            continue;
        };
        if owner != session {
            continue;
        }
        let attributes = replied(connection.get_window_attributes(window))?;
        let geometry = replied(connection.get_geometry(window))?;
        if attributes.override_redirect && geometry.depth == 32 {
            checked(connection.kill_client(window))?;
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "cursor_overlay_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "cursor_overlay_cli_tests.rs"]
mod cli_tests;

const OWNER: &[u8] = b"_AGENT_DESKTOP_CURSOR_OWNER";

pub(in crate::system) fn is_overlay(
    connection: &x11rb::rust_connection::RustConnection,
    window: Window,
    attributes: &GetWindowAttributesReply,
    geometry: &GetGeometryReply,
) -> Result<bool, AdapterError> {
    if !attributes.override_redirect || geometry.depth != 32 {
        return Ok(false);
    }
    let atom = replied(connection.intern_atom(false, OWNER))?.atom;
    let owner = replied(connection.get_property(false, window, atom, AtomEnum::STRING, 0, 1024))?;
    if owner.format != 8
        || owner.bytes_after != 0
        || !serde_json::from_slice::<(String, Option<String>)>(&owner.value)
            .is_ok_and(|(session, _)| !session.is_empty())
    {
        return Ok(false);
    }
    Ok(replied(connection.shape_get_rectangles(window, SK::INPUT))?
        .rectangles
        .is_empty())
}
