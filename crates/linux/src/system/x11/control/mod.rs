pub(crate) mod activate;
pub(crate) mod control_send;
pub(crate) mod window_facts;
use super::X11Read;
use super::protocol::WindowKind;
use super::protocol::decode_title;
use super::protocol::{atoms, longs, open, property, route};
use super::stacking::decode::decode_kind;
use super::stacking::decode::names;
use super::stacking::managed_stack;
use crate::system::display::session_capabilities::SessionCapabilities;
use crate::system::x11::protocol::Toplevel;
use agent_desktop_core::Deadline;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, EventMask, GrabMode, GrabStatus};
use x11rb::rust_connection::RustConnection;

const MAX_NAME_LONGS: u32 = 1_024;

/// The managed top-level windows whose `_NET_WM_PID` is `pid`, dialogs
/// included.
pub(crate) fn toplevels_of(
    caps: &SessionCapabilities,
    pid: u32,
    deadline: Deadline,
) -> X11Read<Vec<Toplevel>> {
    route(caps, deadline, move |display| read_toplevels(&display, pid))
}

/// Whether the X11 display of the session is an Xwayland, which names the
/// extension only an Xwayland serves, or `None` when the probe did not answer.
pub(crate) fn xwayland_probe(caps: &SessionCapabilities, deadline: Deadline) -> Option<bool> {
    route(caps, deadline, |display| read_xwayland(&display)).ready()
}

fn read_xwayland(display: &str) -> X11Read<bool> {
    let Some((connection, _)) = open(display) else {
        return X11Read::Unavailable;
    };
    connection
        .query_extension(b"XWAYLAND")
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .map_or(X11Read::Unavailable, |reply| X11Read::Ready(reply.present))
}

const MAX_FOCUS_DEPTH: usize = 64;
const POINTER_ROOT: u32 = 1;

/// Whether X11 hands the keyboard to `window`: no other client holds a
/// keyboard grab, and the input focus lands inside the window.
pub(crate) fn keyboard_recipient_proven(
    caps: &SessionCapabilities,
    window: u32,
    deadline: Deadline,
) -> bool {
    route(caps, deadline, move |display| {
        read_keyboard_recipient(&display, window)
    })
    .ready()
    .unwrap_or(false)
}

fn read_keyboard_recipient(display: &str, window: u32) -> X11Read<bool> {
    let Some((connection, root)) = open(display) else {
        return X11Read::Unavailable;
    };
    let Ok(cookie) = connection.grab_keyboard(
        false,
        root,
        x11rb::CURRENT_TIME,
        GrabMode::ASYNC,
        GrabMode::ASYNC,
    ) else {
        return X11Read::Unavailable;
    };
    match cookie.reply() {
        Ok(reply) if reply.status == GrabStatus::SUCCESS => {
            let _ = connection.ungrab_keyboard(x11rb::CURRENT_TIME);
            let _ = connection.flush();
        }
        _ => return X11Read::Ready(false),
    }
    let Ok(cookie) = connection.get_input_focus() else {
        return X11Read::Unavailable;
    };
    match cookie.reply() {
        Ok(focus) => X11Read::Ready(focus_inside(&connection, focus.focus, window, root)),
        Err(_) => X11Read::Unavailable,
    }
}

fn focus_inside(connection: &RustConnection, focus: u32, window: u32, root: u32) -> bool {
    if focus == window {
        return true;
    }
    if focus == x11rb::NONE || focus == POINTER_ROOT || focus == root {
        return false;
    }
    let mut current = focus;
    for _ in 0..MAX_FOCUS_DEPTH {
        let Ok(cookie) = connection.query_tree(current) else {
            return false;
        };
        let Ok(tree) = cookie.reply() else {
            return false;
        };
        if tree.parent == window {
            return true;
        }
        if tree.parent == x11rb::NONE || tree.parent == root {
            return false;
        }
        current = tree.parent;
    }
    false
}

/// Whether no client holds the pointer: a grab of the root succeeds and is
/// released at once, while a held one leaves the grab to its owner.
pub(crate) fn pointer_ungrabbed(caps: &SessionCapabilities, deadline: Deadline) -> bool {
    route(caps, deadline, |display| read_pointer_ungrabbed(&display))
        .ready()
        .unwrap_or(false)
}

fn read_pointer_ungrabbed(display: &str) -> X11Read<bool> {
    let Some((connection, root)) = open(display) else {
        return X11Read::Unavailable;
    };
    let Ok(cookie) = connection.grab_pointer(
        false,
        root,
        EventMask::NO_EVENT,
        GrabMode::ASYNC,
        GrabMode::ASYNC,
        x11rb::NONE,
        x11rb::NONE,
        x11rb::CURRENT_TIME,
    ) else {
        return X11Read::Unavailable;
    };
    match cookie.reply() {
        Ok(reply) if reply.status == GrabStatus::SUCCESS => {
            let _ = connection.ungrab_pointer(x11rb::CURRENT_TIME);
            let _ = connection.flush();
            X11Read::Ready(true)
        }
        _ => X11Read::Ready(false),
    }
}

/// The name the running window manager gives itself, read from the window
/// `_NET_SUPPORTING_WM_CHECK` names.
pub(crate) fn manager_name(caps: &SessionCapabilities, deadline: Deadline) -> Option<String> {
    route(caps, deadline, |display| {
        read_manager_name(&display).map_or(X11Read::Unavailable, X11Read::Ready)
    })
    .ready()
}

fn read_manager_name(display: &str) -> Option<String> {
    let (connection, root) = open(display)?;
    let named = atoms(
        &connection,
        &[b"_NET_SUPPORTING_WM_CHECK", b"_NET_WM_NAME", b"UTF8_STRING"],
    )?;
    let [check, name, utf8] = named.as_slice() else {
        return None;
    };
    let reply = property(&connection, root, *check, AtomEnum::WINDOW, 1)?;
    let manager = *longs(reply.format, &reply.value, reply.bytes_after)?.first()?;
    let title = property(&connection, manager, *name, *utf8, MAX_NAME_LONGS)?;
    let text = String::from_utf8_lossy(&title.value).into_owned();
    Some(text).filter(|text| !text.is_empty())
}

pub(crate) fn manager_pid(caps: &SessionCapabilities, deadline: Deadline) -> X11Read<Option<u32>> {
    route(caps, deadline, |display| {
        let read = || {
            let (connection, root) = open(&display)?;
            let names = atoms(&connection, &[b"_NET_SUPPORTING_WM_CHECK"])?;
            let check = |window| {
                let reply = property(&connection, window, names[0], AtomEnum::WINDOW, 1)?;
                longs(reply.format, &reply.value, reply.bytes_after)
            };
            let managers = check(root)?;
            let Some(&manager) = managers.first() else {
                return Some(None);
            };
            if check(manager)?.as_slice() != [manager] {
                return None;
            }
            super::protocol::pid(&connection, manager).map(Some)
        };
        read().map_or(X11Read::Unavailable, X11Read::Ready)
    })
}

fn title_of(connection: &RustConnection, window: u32, name: u32, utf8: u32) -> String {
    let wide = property(connection, window, name, utf8, MAX_NAME_LONGS);
    let narrow = property(
        connection,
        window,
        AtomEnum::WM_NAME.into(),
        AtomEnum::STRING,
        MAX_NAME_LONGS,
    );
    decode_title(
        wide.as_ref()
            .map(|reply| (reply.format, reply.value.as_slice())),
        narrow
            .as_ref()
            .map(|reply| (reply.format, reply.value.as_slice())),
    )
}

pub(super) fn pid_of(connection: &RustConnection, window: u32, pid_atom: u32) -> Option<u32> {
    property(connection, window, pid_atom, AtomEnum::CARDINAL, 1)
        .and_then(|reply| longs(reply.format, &reply.value, reply.bytes_after))
        .and_then(|values| values.first().copied())
}

fn pid_matches(connection: &RustConnection, window: u32, pid_atom: u32, pid: u32) -> bool {
    pid_of(connection, window, pid_atom) == Some(pid)
}

fn read_toplevels(display: &str, pid: u32) -> X11Read<Vec<Toplevel>> {
    let Some((connection, root)) = open(display) else {
        return X11Read::Unavailable;
    };
    let Some(known) = names(&connection) else {
        return X11Read::Unavailable;
    };
    let Some([pid_atom, name_atom, utf8_atom]) = atoms(
        &connection,
        &[b"_NET_WM_PID", b"_NET_WM_NAME", b"UTF8_STRING"],
    )
    .and_then(|got| <[u32; 3]>::try_from(got).ok()) else {
        return X11Read::Unavailable;
    };
    let Some(manager) = property(&connection, root, known.root.wm_check, AtomEnum::WINDOW, 1)
    else {
        return X11Read::Unavailable;
    };
    if manager.value.is_empty() {
        return X11Read::NoManager;
    }
    let Some(listed) = managed_stack(&connection, root, &known.root) else {
        return X11Read::Unavailable;
    };
    let mut found = Vec::new();
    for window in listed
        .into_iter()
        .filter(|window| pid_matches(&connection, *window, pid_atom, pid))
    {
        let Some(reply) = property(&connection, window, known.window.kind, AtomEnum::ATOM, 8)
        else {
            return X11Read::Unavailable;
        };
        if longs(reply.format, &reply.value, reply.bytes_after).is_none() {
            return X11Read::Unavailable;
        }
        let kind = decode_kind(reply.format, &reply.value, known.window.types);
        let transient = connection
            .get_property(
                false,
                window,
                AtomEnum::WM_TRANSIENT_FOR,
                AtomEnum::WINDOW,
                0,
                1,
            )
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .is_some_and(|reply| !reply.value.is_empty());
        let title = if transient || kind == WindowKind::Dialog {
            title_of(&connection, window, name_atom, utf8_atom)
        } else {
            String::new()
        };
        found.push(Toplevel {
            id: window,
            title,
            kind,
            transient,
        });
    }
    X11Read::Ready(found)
}

#[cfg(test)]
#[path = "control_tests.rs"]
mod mod_tests;

/// Why an activation request could not be sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ActivateError {
    /// No display server accepted the connection.
    NoDisplay,
    /// The connection broke while the request was being written.
    SendFailed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ControlError {
    NoDisplay,
    SendFailed,
    BadWindow,
    StaleWindow,
    TimedOut,
}

/// What the window manager lets the user do with a window, read from
/// `_NET_WM_ALLOWED_ACTIONS`. A field is `None` when the manager set no list,
/// which is no evidence either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct AllowedActions {
    pub(crate) maximize: Option<bool>,
    pub(crate) resize: Option<bool>,
}

impl AllowedActions {
    /// The permissions a property carries, given the atoms of maximize
    /// horizontally, maximize vertically and resize. An absent property, one
    /// of another width or one cut short is unknown. A listed property names
    /// exactly what is allowed.
    pub(in crate::system::x11) fn decode(
        format: u8,
        value: &[u8],
        bytes_after: u32,
        wanted: [u32; 3],
    ) -> Self {
        if format == 0 && value.is_empty() {
            return Self::default();
        }
        let Some(listed) = crate::system::x11::protocol::longs(format, value, bytes_after) else {
            return Self::default();
        };
        let [horizontal, vertical, resize] = wanted.map(|atom| listed.contains(&atom));
        Self {
            maximize: Some(horizontal && vertical),
            resize: Some(resize),
        }
    }
}

#[cfg(test)]
#[path = "allowed_actions_tests.rs"]
mod allowed_actions_tests;
#[cfg(test)]
#[path = "control_seam_tests.rs"]
mod control_seam_tests;
