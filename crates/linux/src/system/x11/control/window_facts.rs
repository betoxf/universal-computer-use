use crate::system::display::session_capabilities::SessionCapabilities;
use agent_desktop_core::{Deadline, ProcessIdentity};
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt};

use crate::system::x11::X11Read;
use crate::system::x11::control::AllowedActions;
use crate::system::x11::protocol::{atoms, longs, open, property, route};
use crate::tree::Extents;

const STATE_LONGS: u32 = 64;

/// The window state window operations judge by readback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WindowFacts {
    pub(crate) client: Extents,
    pub(crate) hidden: bool,
    pub(crate) maximized_vertical: bool,
    pub(crate) maximized_horizontal: bool,
    pub(crate) allowed: AllowedActions,
}

/// Whether `_NET_WM_STATE` carries the hidden, vertically maximized and
/// horizontally maximized atoms, in that order. An absent property carries
/// none; one of another width or cut short is unknown and never all false.
pub(in crate::system::x11) fn decode_state(
    format: u8,
    value: &[u8],
    bytes_after: u32,
    wanted: [u32; 3],
) -> Option<[bool; 3]> {
    let listed = longs(format, value, bytes_after)?;
    Some(wanted.map(|atom| listed.contains(&atom)))
}

/// The client rectangle in root coordinates and the window manager state of
/// `window`, read on a bounded thread.
pub(crate) fn read_facts(
    caps: &SessionCapabilities,
    window: u32,
    owner: &ProcessIdentity,
    deadline: Deadline,
) -> X11Read<WindowFacts> {
    let owner = owner.clone();
    route(caps, deadline, move |display| {
        read_display(&display, window, &owner, deadline)
    })
}

fn read_display(
    display: &str,
    window: u32,
    owner: &ProcessIdentity,
    deadline: Deadline,
) -> X11Read<WindowFacts> {
    let Some((connection, root)) = open(display) else {
        return X11Read::Unavailable;
    };
    let Some(names) = atoms(
        &connection,
        &[
            b"_NET_SUPPORTING_WM_CHECK",
            b"_NET_WM_PID",
            b"_NET_WM_STATE",
            b"_NET_WM_STATE_HIDDEN",
            b"_NET_WM_STATE_MAXIMIZED_VERT",
            b"_NET_WM_STATE_MAXIMIZED_HORZ",
            b"_NET_WM_ALLOWED_ACTIONS",
            b"_NET_WM_ACTION_MAXIMIZE_HORZ",
            b"_NET_WM_ACTION_MAXIMIZE_VERT",
            b"_NET_WM_ACTION_RESIZE",
        ],
    ) else {
        return X11Read::Unavailable;
    };
    let [
        check,
        pid_atom,
        state,
        hidden,
        vertical,
        horizontal,
        allowed,
        action_horizontal,
        action_vertical,
        action_resize,
    ] = names.as_slice()
    else {
        return X11Read::Unavailable;
    };
    let Some(manager) = property(&connection, root, *check, AtomEnum::WINDOW, 1) else {
        return X11Read::Unavailable;
    };
    if manager.value.is_empty() {
        return X11Read::NoManager;
    }
    super::activate::OwnedWindow {
        connection: &connection,
        window,
        pid_atom: *pid_atom,
        owner,
    }
    .run(deadline, || {
        Ok(read_current(
            &connection,
            root,
            window,
            [*state, *hidden, *vertical, *horizontal],
            (
                *allowed,
                [*action_horizontal, *action_vertical, *action_resize],
            ),
        ))
    })
    .unwrap_or(X11Read::Unavailable)
}

fn read_current(
    connection: &x11rb::rust_connection::RustConnection,
    root: u32,
    window: u32,
    names: [u32; 4],
    (allowed_list, allowed_atoms): (u32, [u32; 3]),
) -> X11Read<WindowFacts> {
    let [state, hidden, vertical, horizontal] = names;
    let pending = (
        connection.get_property(false, window, state, AtomEnum::ATOM, 0, STATE_LONGS),
        connection.translate_coordinates(window, root, 0, 0),
        connection.get_geometry(window),
        connection.get_property(false, window, allowed_list, AtomEnum::ATOM, 0, STATE_LONGS),
    );
    let (Ok(state_cookie), Ok(origin_cookie), Ok(size_cookie), Ok(allowed_cookie)) = pending else {
        return X11Read::Unavailable;
    };
    let (Ok(state_reply), Ok(origin), Ok(size), Ok(allowed_reply)) = (
        state_cookie.reply(),
        origin_cookie.reply(),
        size_cookie.reply(),
        allowed_cookie.reply(),
    ) else {
        return X11Read::Unavailable;
    };
    let Some([is_hidden, is_vertical, is_horizontal]) = decode_state(
        state_reply.format,
        &state_reply.value,
        state_reply.bytes_after,
        [hidden, vertical, horizontal],
    ) else {
        return X11Read::Unavailable;
    };
    X11Read::Ready(WindowFacts {
        client: Extents {
            x: i32::from(origin.dst_x),
            y: i32::from(origin.dst_y),
            width: i32::from(size.width),
            height: i32::from(size.height),
        },
        hidden: is_hidden,
        maximized_vertical: is_vertical,
        maximized_horizontal: is_horizontal,
        allowed: AllowedActions::decode(
            allowed_reply.format,
            &allowed_reply.value,
            allowed_reply.bytes_after,
            allowed_atoms,
        ),
    })
}

#[cfg(test)]
#[path = "window_facts_tests.rs"]
mod tests;
