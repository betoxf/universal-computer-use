use super::identity::ClientTitles;
use super::protocol::{
    decode_cardinals, decode_frame_extents, decode_narrow_title, decode_shadow, decode_wide_title,
};
use super::protocol::{open, property, x11_display};
use super::stacking::{bounded, capped, route};
use super::{ClientList, X11Client};
use crate::system::display::session_capabilities::SessionCapabilities;
use crate::system::x11::stacking::types::StackingSnapshot;
use crate::tree::Extents;
use agent_desktop_core::Deadline;
use x11rb::protocol::xproto::{Atom, AtomEnum, ConnectionExt, GetPropertyReply, Window};
use x11rb::rust_connection::RustConnection;

const MAX_CLIENTS: usize = 256;
const MAX_LIST_LONGS: u32 = 4_096;
const MAX_TITLE_LONGS: u32 = 1_024;
const STATE_LONGS: u32 = 64;

/// Reads window-manager properties from the display named by `DISPLAY`. It
/// connects on every read and keeps nothing: a connection kept between calls
/// would outlive a server that has stopped answering.
pub(crate) struct DisplayReader<'a> {
    pub(super) caps: &'a SessionCapabilities,
}

impl<'a> DisplayReader<'a> {
    pub(crate) fn new(caps: &'a SessionCapabilities) -> Self {
        Self { caps }
    }

    /// The client list of the session's X control endpoint: the X11 display, or
    /// the Xwayland display of a Wayland desktop. A Wayland desktop with no
    /// Xwayland reads `NotX11`.
    pub(crate) fn start_control_read(&self) -> super::PendingRead<X11Read<ClientList>> {
        let display = self.caps.x11_control().map(str::to_owned);
        let wayland = self.caps.wayland_desktop();
        super::start(move || match display {
            Some(display) => match read_display(&display) {
                X11Read::Unavailable if wayland => X11Read::NotX11,
                answered => answered,
            },
            None if wayland => X11Read::NotX11,
            None => X11Read::Unavailable,
        })
    }

    pub(crate) fn reachable(display: &str) -> Result<(), super::MonitorFault> {
        let (connection, _) =
            super::bounded::connect(display).map_err(|error| super::fault_of_connect(&error))?;
        connection
            .get_input_focus()
            .map_err(|_| super::MonitorFault::Unreadable)?
            .reply()
            .map_err(|_| super::MonitorFault::Unreadable)?;
        Ok(())
    }
}

impl super::stacking::types::StackingSource for DisplayReader<'_> {
    fn read_within(&self, target_client: u32, caller: Deadline) -> X11Read<StackingSnapshot> {
        if let Some(held) = super::stacking::stacking_scope::recall(target_client) {
            return X11Read::Ready(held);
        }
        let read = self.read_fresh(target_client, caller);
        if let X11Read::Ready(snapshot) = &read {
            super::stacking::stacking_scope::keep(target_client, snapshot);
        }
        read
    }

    fn clients_within(&self, caller: Deadline) -> X11Read<ClientList> {
        let Some(deadline) = capped(caller) else {
            return X11Read::Unavailable;
        };
        let Some(display) = x11_display(self.caps) else {
            return X11Read::Unavailable;
        };
        bounded(deadline, X11Read::Unavailable, move || {
            read_display(&display)
        })
    }
}

impl DisplayReader<'_> {
    fn read_fresh(&self, target_client: u32, caller: Deadline) -> X11Read<StackingSnapshot> {
        route(self.caps, |display| {
            let Some(deadline) = capped(caller) else {
                return X11Read::Unavailable;
            };
            bounded(deadline, X11Read::Unavailable, move || {
                super::stacking::stacking_wire::read_stacking(&display, target_client)
            })
        })
    }
}

struct Atoms {
    wm_check: Atom,
    active: Atom,
    client_list: Atom,
    pid: Atom,
    name: Atom,
    utf8: Atom,
    frame_extents: Atom,
    gtk_extents: Atom,
    state: Atom,
    hidden: Atom,
}

pub(in crate::system) fn atom(connection: &RustConnection, name: &[u8]) -> Option<Atom> {
    Some(connection.intern_atom(false, name).ok()?.reply().ok()?.atom)
}

fn atoms(connection: &RustConnection) -> Option<Atoms> {
    Some(Atoms {
        wm_check: atom(connection, b"_NET_SUPPORTING_WM_CHECK")?,
        active: atom(connection, b"_NET_ACTIVE_WINDOW")?,
        client_list: atom(connection, b"_NET_CLIENT_LIST")?,
        pid: atom(connection, b"_NET_WM_PID")?,
        name: atom(connection, b"_NET_WM_NAME")?,
        utf8: atom(connection, b"UTF8_STRING")?,
        frame_extents: atom(connection, b"_NET_FRAME_EXTENTS")?,
        gtk_extents: atom(connection, b"_GTK_FRAME_EXTENTS")?,
        state: atom(connection, b"_NET_WM_STATE")?,
        hidden: atom(connection, b"_NET_WM_STATE_HIDDEN")?,
    })
}

/// The values of a property of the root window. An absent property is an
/// empty list, not an unreadable one: a window manager publishes no active
/// window and no client list until its first window maps.
pub(super) fn root_cardinals(reply: Option<GetPropertyReply>) -> Option<Vec<u32>> {
    let reply = reply?;
    if reply.type_ == 0 && reply.value.is_empty() {
        return Some(Vec::new());
    }
    decode_cardinals(reply.format, &reply.value)
}

/// What the root window says: the active window, none when absent or zero,
/// and the listed windows. A window manager that publishes no check window is
/// `NoManager`; a property that could not be read is `Unavailable`.
pub(super) fn root_state(
    manager: Option<Vec<u32>>,
    active: Option<Vec<u32>>,
    listed: Option<Vec<u32>>,
) -> Result<(Option<u32>, Vec<u32>), X11Read<ClientList>> {
    if manager.is_none_or(|values| values.is_empty()) {
        return Err(X11Read::NoManager);
    }
    let (Some(active), Some(listed)) = (active, listed) else {
        return Err(X11Read::Unavailable);
    };
    Ok((
        active.first().copied().filter(|window| *window != 0),
        listed,
    ))
}

pub(super) fn cardinals(reply: Option<GetPropertyReply>) -> Option<Vec<u32>> {
    let reply = reply?;
    decode_cardinals(reply.format, &reply.value)
}

pub(super) fn bounds(connection: &RustConnection, root: Window, window: Window) -> Option<Extents> {
    let origin = connection
        .translate_coordinates(window, root, 0, 0)
        .ok()?
        .reply()
        .ok()?;
    let size = connection.get_geometry(window).ok()?.reply().ok()?;
    Some(Extents {
        x: i32::from(origin.dst_x),
        y: i32::from(origin.dst_y),
        width: i32::from(size.width),
        height: i32::from(size.height),
    })
}

fn client(connection: &RustConnection, atoms: &Atoms, root: Window, window: Window) -> X11Client {
    let pid = cardinals(property(
        connection,
        window,
        atoms.pid,
        AtomEnum::CARDINAL,
        1,
    ))
    .and_then(|values| values.first().copied());
    let wide = property(connection, window, atoms.name, atoms.utf8, MAX_TITLE_LONGS);
    let narrow = property(
        connection,
        window,
        AtomEnum::WM_NAME.into(),
        AtomEnum::STRING,
        MAX_TITLE_LONGS,
    );
    let extents = property(
        connection,
        window,
        atoms.frame_extents,
        AtomEnum::CARDINAL,
        4,
    )
    .and_then(|reply| decode_frame_extents(reply.format, &reply.value));
    let shadow = property(connection, window, atoms.gtk_extents, AtomEnum::CARDINAL, 4)
        .map_or((0, 0, 0, 0), |reply| {
            decode_shadow(reply.format, &reply.value)
        });
    let hidden = cardinals(property(
        connection,
        window,
        atoms.state,
        AtomEnum::ATOM,
        STATE_LONGS,
    ))
    .is_some_and(|states| states.contains(&atoms.hidden));
    X11Client {
        id: window,
        pid,
        title: ClientTitles::new(
            decode_wide_title(
                wide.as_ref()
                    .map(|reply| (reply.format, reply.value.as_slice())),
            ),
            decode_narrow_title(
                narrow
                    .as_ref()
                    .map(|reply| (reply.format, reply.value.as_slice())),
            ),
        ),
        extents,
        bounds: bounds(connection, root, window),
        hidden,
        shadow,
    }
}

fn read_display(display: &str) -> X11Read<ClientList> {
    let Some((connection, root)) = open(display) else {
        return X11Read::Unavailable;
    };
    let Some(atoms) = atoms(&connection) else {
        return X11Read::Unavailable;
    };
    let reading = |name: Atom, kind: AtomEnum, longs: u32| {
        root_cardinals(property(&connection, root, name, kind, longs))
    };
    let (active, listed) = match root_state(
        reading(atoms.wm_check, AtomEnum::WINDOW, 1),
        reading(atoms.active, AtomEnum::WINDOW, 1),
        reading(atoms.client_list, AtomEnum::WINDOW, MAX_LIST_LONGS),
    ) {
        Ok(read) => read,
        Err(state) => return state,
    };
    let clients = listed
        .into_iter()
        .take(MAX_CLIENTS)
        .map(|window| client(&connection, &atoms, root, window))
        .collect();
    X11Read::Ready(ClientList { active, clients })
}

/// What a bounded read of the display server could say. Anything but `Ready`
/// is the absence of evidence, never evidence of absence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum X11Read<T> {
    Ready(T),
    NotX11,
    NoManager,
    Unavailable,
}

impl<T> X11Read<T> {
    pub(crate) fn ready(self) -> Option<T> {
        match self {
            Self::Ready(value) => Some(value),
            Self::NotX11 | Self::NoManager | Self::Unavailable => None,
        }
    }
}

#[cfg(test)]
#[path = "reader_tests.rs"]
mod reader_tests;
