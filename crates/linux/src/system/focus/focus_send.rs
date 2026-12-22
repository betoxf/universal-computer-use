use agent_desktop_core::Deadline;
use x11rb::protocol::xproto::{
    AtomEnum, ClientMessageEvent, ConnectionExt, EventMask, MapState, Window,
};
use x11rb::rust_connection::RustConnection;

use crate::system::display::session_capabilities::SessionCapabilities;
use crate::system::x11::control::ActivateError;
use crate::system::x11::control::activate::first_window;
use crate::system::x11::protocol::{connect, x11_display};
use crate::system::x11::reader::atom;
use crate::system::x11::stacking::bounded;

const NO_TIMESTAMP: u32 = 0;
const FOCUS_DEPTH: usize = 8;
const MAX_CLIENTS: u32 = 1024;

pub(super) fn switch_desktop(
    caps: &SessionCapabilities,
    desktop: u32,
    deadline: Deadline,
) -> Result<(), ActivateError> {
    let display = x11_display(caps);
    let data = [desktop, NO_TIMESTAMP, 0, 0, 0];
    bounded(deadline, Err(ActivateError::SendFailed), move || {
        let (connection, root) = connect(display.as_deref())?;
        let kind = atom(&connection, b"_NET_CURRENT_DESKTOP").ok_or(ActivateError::SendFailed)?;
        let event = ClientMessageEvent::new(32, root, kind, data);
        if deadline.is_expired() {
            return Err(ActivateError::SendFailed);
        }
        let mask = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
        connection
            .send_event(false, root, mask, event)
            .map_err(|_| ActivateError::SendFailed)?;
        connection
            .get_input_focus()
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .map(|_| ())
            .ok_or(ActivateError::SendFailed)
    })
}

fn title_of(connection: &RustConnection, window: Window) -> String {
    for (name, kind) in [
        (&b"_NET_WM_NAME"[..], None),
        (&b"WM_NAME"[..], Some(AtomEnum::STRING)),
    ] {
        let Some(property) = atom(connection, name) else {
            continue;
        };
        let type_ = kind.map_or_else(|| atom(connection, b"UTF8_STRING"), |k| Some(k.into()));
        let Some(type_) = type_ else { continue };
        if let Some(reply) = connection
            .get_property(false, window, property, type_, 0, 256)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            && !reply.value.is_empty()
        {
            return String::from_utf8_lossy(&reply.value).into_owned();
        }
    }
    String::new()
}

/// The title of the active window when it is a dialog transient for `client`,
/// which is what a modal dialog of the application is.
pub(super) fn dialog_over(
    caps: &SessionCapabilities,
    client: u32,
    deadline: Deadline,
) -> Option<String> {
    let display = x11_display(caps);
    bounded(deadline, None, move || {
        let (connection, root) = connect(display.as_deref()).ok()?;
        let active = first_window(&connection, root, atom(&connection, b"_NET_ACTIVE_WINDOW")?)?;
        if active == client {
            return None;
        }
        let owner = first_window(&connection, active, AtomEnum::WM_TRANSIENT_FOR.into())?;
        (owner == client).then(|| title_of(&connection, active))
    })
}

fn client_windows(connection: &RustConnection, root: Window) -> Vec<Window> {
    let Some(property) = atom(connection, b"_NET_CLIENT_LIST") else {
        return Vec::new();
    };
    connection
        .get_property(false, root, property, AtomEnum::WINDOW, 0, MAX_CLIENTS)
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .and_then(|reply| reply.value32().map(Iterator::collect))
        .unwrap_or_default()
}

/// The mapped windows that are transient for `client` with their titles, the
/// dialogs of the application that can hold a modal grab over it.
pub(super) fn transient_dialogs(
    caps: &SessionCapabilities,
    client: u32,
    deadline: Deadline,
) -> Vec<(u32, String)> {
    let display = x11_display(caps);
    bounded(deadline, Vec::new(), move || {
        let Ok((connection, root)) = connect(display.as_deref()) else {
            return Vec::new();
        };
        client_windows(&connection, root)
            .into_iter()
            .filter(|window| *window != client)
            .filter(|window| {
                first_window(&connection, *window, AtomEnum::WM_TRANSIENT_FOR.into())
                    == Some(client)
            })
            .filter(|window| {
                connection
                    .get_window_attributes(*window)
                    .ok()
                    .and_then(|cookie| cookie.reply().ok())
                    .is_some_and(|reply| reply.map_state == MapState::VIEWABLE)
            })
            .map(|window| (window, title_of(&connection, window)))
            .collect()
    })
}

/// Whether the input focus lies in `client`: the focus window is the client or
/// one of its descendants.
pub(crate) fn input_focus_in(caps: &SessionCapabilities, client: u32, deadline: Deadline) -> bool {
    let display = x11_display(caps);
    bounded(deadline, None, move || {
        let (connection, root) = connect(display.as_deref()).ok()?;
        let mut window = connection.get_input_focus().ok()?.reply().ok()?.focus;
        for _ in 0..FOCUS_DEPTH {
            if window == client {
                return Some(true);
            }
            if window == root {
                return Some(false);
            }
            let parent = connection.query_tree(window).ok()?.reply().ok()?.parent;
            window = parent;
        }
        Some(false)
    })
    .unwrap_or(false)
}

#[cfg(test)]
#[path = "focus_send_seam_tests.rs"]
mod seam_tests;
