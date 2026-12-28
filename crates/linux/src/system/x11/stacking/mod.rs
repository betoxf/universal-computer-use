pub(crate) mod decode;
pub(crate) mod stacking_scope;
pub(super) mod stacking_wire;
pub(crate) mod types;
use super::protocol::FrameWindow;
use super::protocol::WindowX11State;
use super::stacking::types::StackingSource;
use super::{ClientList, X11Read, start};
use crate::system::display::session_capabilities::{DesktopTransport, SessionCapabilities};
use crate::system::window::native_correlation::{NativeCorrelation, tied_agree};
use crate::system::window::surface_state::SurfaceState;
use crate::system::x11::protocol::{longs, native_display, open, property};
use crate::system::x11::stacking::decode::RootAtoms;
use crate::system::x11::stacking::types::StackingSnapshot;
use agent_desktop_core::Deadline;
use std::time::Duration;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, Window};
use x11rb::rust_connection::RustConnection;

/// How long one stacking read may take on the real display. A read is a
/// handful of pipelined round trips, 2 to 4 ms in `L27-3`.
pub(super) const READ_BUDGET: Duration = Duration::from_millis(1_500);

/// The budget of one read: the read budget, cut to what the caller has left.
pub(super) fn capped(caller: Deadline) -> Option<Deadline> {
    Deadline::from_duration(READ_BUDGET.min(caller.remaining())).ok()
}

/// Runs a display-server read on its own thread and gives up with `fallback`
/// when `deadline` passes first, shutting down any registered display socket
/// so a blocked round trip releases its worker.
pub(crate) fn bounded<T: Send + 'static>(
    deadline: Deadline,
    fallback: T,
    read: impl FnOnce() -> T + Send + 'static,
) -> T {
    start(read).finish(deadline).unwrap_or(fallback)
}

/// Chooses where a stacking read goes from what the shared detector says
/// about the session. Wayland and a missing display answer without a
/// connection being opened: a Wayland desktop's windows are not X11 evidence
/// even when Xwayland is up.
pub(super) fn route(
    caps: &SessionCapabilities,
    read: impl FnOnce(String) -> X11Read<StackingSnapshot>,
) -> X11Read<StackingSnapshot> {
    match caps.desktop() {
        DesktopTransport::X11Native(display) => read(display.clone()),
        DesktopTransport::Wayland(_) => X11Read::NotX11,
        DesktopTransport::BusOnly(_) => X11Read::Unavailable,
    }
}

/// The X11 client of a listed window and its state, for the client the
/// window's `state` names. A frame the displays leave several candidates for
/// is tied, and says what those clients agree on being hidden.
pub(crate) fn frame_window_state(
    source: &dyn StackingSource,
    deadline: Deadline,
    state: &SurfaceState,
) -> FrameWindow {
    let client_id = match &state.correlation {
        X11Read::Ready(NativeCorrelation::UniqueBijection(id)) => *id,
        X11Read::Ready(NativeCorrelation::Ambiguous(ids)) => {
            let X11Read::Ready(ClientList { clients, .. }) = source.clients_within(deadline) else {
                return FrameWindow::Unknown;
            };
            return FrameWindow::Tied {
                hidden: tied_agree(&clients, ids, |client| client.hidden),
            };
        }
        _ => return FrameWindow::Unknown,
    };
    if deadline.is_expired() {
        return FrameWindow::Unknown;
    }
    let X11Read::Ready(snapshot) = source.read_within(client_id, deadline) else {
        return FrameWindow::Unknown;
    };
    if deadline.is_expired() {
        return FrameWindow::Unknown;
    }
    let Some(window) = snapshot.stack.iter().find(|window| window.id == client_id) else {
        return FrameWindow::Unknown;
    };
    FrameWindow::Client(WindowX11State {
        client_id,
        hidden: window.flags.hidden,
        client_origin: (window.client.x, window.client.y),
        shadow: window.shadow,
    })
}

#[cfg(test)]
#[path = "stacking_tests.rs"]
mod mod_tests;

const MAX_CLIENTS: u32 = 4_096;
const MAX_PARENTS: usize = 8;

/// The root child that holds `window`, read up at most a few parents.
fn top_level_of(connection: &RustConnection, root: Window, window: Window) -> Option<Window> {
    let mut current = window;
    for _ in 0..MAX_PARENTS {
        let parent = connection.query_tree(current).ok()?.reply().ok()?.parent;
        if parent == root {
            return Some(current);
        }
        if parent == x11rb::NONE {
            return None;
        }
        current = parent;
    }
    None
}

/// Clients bottom to top by where the X server stacks the root child that
/// holds each one. `held` pairs a client with that root child and `siblings`
/// are the root's children bottom to top. A root child the root does not
/// list, or one two clients share, leaves the order unknown.
pub(in crate::system::x11) fn order_by_server(
    held: &[(u32, Window)],
    siblings: &[Window],
) -> Option<Vec<u32>> {
    let mut placed = Vec::with_capacity(held.len());
    for (client, top) in held {
        if held.iter().filter(|(_, other)| other == top).count() > 1 {
            return None;
        }
        placed.push((siblings.iter().position(|sibling| sibling == top)?, *client));
    }
    placed.sort_unstable();
    Some(placed.into_iter().map(|(_, client)| client).collect())
}

/// The managed clients from the bottom of the stacking order to the top: the
/// manager's `_NET_CLIENT_LIST_STACKING`, or, when it publishes only
/// `_NET_CLIENT_LIST`, that list in the order the X server stacks the clients.
/// `None` when a list is cut short or a client cannot be placed.
pub(in crate::system::x11) fn managed_stack(
    connection: &RustConnection,
    root: Window,
    lists: &RootAtoms,
) -> Option<Vec<u32>> {
    let stacking = property(
        connection,
        root,
        lists.stacking,
        AtomEnum::WINDOW,
        MAX_CLIENTS,
    )?;
    if stacking.format != 0 {
        return longs(stacking.format, &stacking.value, stacking.bytes_after);
    }
    let listed = property(
        connection,
        root,
        lists.clients,
        AtomEnum::WINDOW,
        MAX_CLIENTS,
    )?;
    let clients = longs(listed.format, &listed.value, listed.bytes_after)?;
    if clients.is_empty() {
        return Some(clients);
    }
    let siblings = connection.query_tree(root).ok()?.reply().ok()?.children;
    let held = clients
        .iter()
        .map(|client| Some((*client, top_level_of(connection, root, *client)?)))
        .collect::<Option<Vec<_>>>()?;
    order_by_server(&held, &siblings)
}

/// The managed windows of the session's X11 display from the bottom of the
/// stacking order to the top, or `None` when the order cannot be read.
pub(crate) fn read_client_stack(caps: &SessionCapabilities, caller: Deadline) -> Option<Vec<u32>> {
    let deadline = capped(caller)?;
    start_client_stack(caps)?.finish(deadline).flatten()
}

pub(crate) fn start_client_stack(
    caps: &SessionCapabilities,
) -> Option<super::PendingRead<Option<Vec<u32>>>> {
    let display = native_display(caps)?;
    Some(start(move || {
        let (connection, root) = open(&display)?;
        let lists = decode::names(&connection)?.root;
        managed_stack(&connection, root, &lists)
    }))
}

#[cfg(test)]
#[path = "stacking_order_tests.rs"]
mod order_tests;
