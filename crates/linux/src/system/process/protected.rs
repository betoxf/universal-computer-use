use std::cell::OnceCell;
use std::collections::HashSet;
use std::path::PathBuf;

use agent_desktop_core::{AdapterError, Deadline, DeliverySemantics};

use crate::system::bus::bus_process::owner_process_id;
use crate::system::bus::session_bus::SessionBus;
use crate::system::display::display_error::display_cause_error;
use crate::system::display::endpoint_socket;
use crate::system::display::session_capabilities::{
    DesktopTransport, SessionCapabilities, unix_table,
};
use crate::system::display::wayland_registry;
use crate::system::process::ownership::Ownership;
use crate::system::process::process_facts;
use crate::system::process::process_instance::same_run;
use crate::system::process::process_lookup::Lookup;
use crate::system::process::session_origin::{self, unknown};
use crate::system::registry::Registry;
use crate::system::registry::listed_window::ListedWindow;
use crate::system::window::surface_read::read_frames_of;

fn socket_of(caps: &SessionCapabilities) -> Result<PathBuf, AdapterError> {
    match caps.desktop() {
        DesktopTransport::Wayland(socket) => Ok(socket.clone()),
        DesktopTransport::X11Native(display) => {
            let number = display.strip_prefix(':').ok_or_else(unknown)?;
            let number = number.split('.').next().ok_or_else(unknown)?;
            if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(unknown());
            }
            Ok(PathBuf::from(format!("/tmp/.X11-unix/X{number}")))
        }
        DesktopTransport::BusOnly(cause) => {
            Err(display_cause_error(cause).with_disposition(DeliverySemantics::not_delivered()))
        }
    }
}

/// Who serves the display socket. A Wayland socket is answered only by the
/// peer the kernel attests on a live connection: a listener the table still
/// names after it was unlinked proves nothing about who serves it now, so a
/// connection that names no peer is not an answer. An X11 socket is answered
/// by the listeners of its own namespace, because probing an X server with a
/// connection resets some of them.
enum SocketOwner {
    Peer(Option<u32>),
    Inodes(HashSet<String>),
}

fn endpoint_owner(
    caps: &SessionCapabilities,
    deadline: Deadline,
) -> Result<SocketOwner, AdapterError> {
    let socket = socket_of(caps)?;
    if matches!(caps.desktop(), DesktopTransport::Wayland(_)) {
        return Ok(SocketOwner::Peer(wayland_registry::socket_peer_pid(
            &socket, deadline,
        )));
    }
    let table = unix_table().map_err(|_| unknown())?;
    let inodes = endpoint_socket::listening_inodes(&table, &socket);
    if inodes.is_empty() {
        return Err(unknown());
    }
    Ok(SocketOwner::Inodes(inodes))
}

fn holds_any(pid: u32, inodes: &HashSet<String>) -> Result<bool, AdapterError> {
    crate::system::process::proc_scan::holds_inode(pid, inodes, unknown, || None)
}

#[cfg(test)]
fn owns_socket(pid: u32, socket: &std::path::Path) -> Result<bool, AdapterError> {
    let table = unix_table().map_err(|_| unknown())?;
    let inodes = endpoint_socket::listening_inodes(&table, socket);
    Ok(!inodes.is_empty() && holds_any(pid, &inodes)?)
}

#[cfg(test)]
fn owns_endpoint(pid: u32, socket: &std::path::Path) -> Result<bool, AdapterError> {
    let caps = SessionCapabilities::for_test(DesktopTransport::Wayland(socket.to_path_buf()), None);
    let deadline = Deadline::after(10_000).expect("a deadline");
    DisplayOwner::read(&caps, deadline).is_owner(pid)
}

/// What names the display server's owner, read once and then asked about any
/// number of processes: the peer that serves the display socket, or on X11 the
/// listeners of its socket and the owner of the window manager's supporting
/// window.
pub(in crate::system) struct DisplayOwner<'a> {
    caps: &'a SessionCapabilities,
    sockets: Result<SocketOwner, AdapterError>,
    x11: bool,
    manager: OnceCell<Result<Option<u32>, AdapterError>>,
    deadline: Deadline,
}

impl<'a> DisplayOwner<'a> {
    pub(in crate::system) fn read(caps: &'a SessionCapabilities, deadline: Deadline) -> Self {
        let x11 = matches!(caps.desktop(), DesktopTransport::X11Native(_));
        Self {
            caps,
            sockets: endpoint_owner(caps, deadline),
            x11,
            manager: OnceCell::new(),
            deadline,
        }
    }

    pub(in crate::system) fn is_owner(&self, pid: u32) -> Result<bool, AdapterError> {
        let inodes = match self.sockets.as_ref().map_err(Clone::clone)? {
            SocketOwner::Peer(peer) => return peer.map(|peer| peer == pid).ok_or_else(unknown),
            SocketOwner::Inodes(inodes) => inodes,
        };
        if holds_any(pid, inodes)? {
            return Ok(true);
        }
        if !self.x11 {
            return Ok(false);
        }
        match self
            .manager
            .get_or_init(|| manager_owner(self.caps, self.deadline))
        {
            Ok(owner) => Ok(*owner == Some(pid)),
            Err(error) => Err(error.clone()),
        }
    }

    /// Whether the session names who serves the display, so an answer about a
    /// process is a proof and not a fact that could not be read.
    pub(in crate::system) fn names_owner(&self) -> bool {
        matches!(
            self.sockets.as_ref(),
            Ok(SocketOwner::Peer(Some(_)) | SocketOwner::Inodes(_))
        )
    }
}

fn manager_owner(
    caps: &SessionCapabilities,
    deadline: Deadline,
) -> Result<Option<u32>, AdapterError> {
    crate::system::x11::control::manager_pid(caps, deadline)
        .ready()
        .ok_or_else(|| {
            unknown().with_platform_detail("The X root supporting-WM resource owner is unavailable")
        })
}

pub(crate) fn is_display_owner(
    caps: &SessionCapabilities,
    pid: u32,
    deadline: Deadline,
) -> Result<bool, AdapterError> {
    DisplayOwner::read(caps, deadline).is_owner(pid)
}

async fn service_owner(pid: u32, connection: &zbus::Connection) -> Result<bool, AdapterError> {
    let reply = connection
        .call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "ListNames",
            &(),
        )
        .await
        .map_err(|_| unknown())?;
    let names = reply
        .body()
        .deserialize::<Vec<String>>()
        .map_err(|_| unknown())?;
    for name in names.iter().filter(|name| !name.starts_with(':')) {
        match owner_process_id(connection, name).await {
            Ok(owner) if owner == pid => return Ok(true),
            Ok(_) => {}
            Err(zbus::Error::MethodError(name, _, _))
                if name.as_str() == "org.freedesktop.DBus.Error.NameHasNoOwner" => {}
            Err(_) => return Err(unknown()),
        }
    }
    Ok(false)
}

fn has_managed_window(caps: &SessionCapabilities, pid: u32, deadline: Deadline) -> bool {
    crate::system::x11::control::toplevels_of(caps, pid, deadline)
        .ready()
        .is_some_and(|windows| !windows.is_empty())
}

/// Whether a process shows a window: the window manager manages one for it
/// or, where it manages none, its accessibility tree lists one that is shown
/// or iconified. A native Wayland window is in the tree only, and a husk that
/// a toolkit keeps after a window closed is not a window. A tree that cannot
/// be read shows none.
fn shows_a_window(
    managed: impl FnOnce() -> bool,
    listed: impl FnOnce() -> Result<Vec<ListedWindow>, AdapterError>,
) -> bool {
    managed() || listed().is_ok_and(|windows| windows.iter().any(|window| !window.unshown))
}

fn answering_app_ownership(
    caps: &SessionCapabilities,
    bus: &crate::system::SharedBus,
    registry: &Registry,
    pid: u32,
    deadline: Deadline,
) -> Result<Ownership, AdapterError> {
    session_origin::classify(
        || session_origin::launched_by_agent(pid),
        || {
            shows_a_window(
                || has_managed_window(caps, pid, deadline),
                || {
                    read_frames_of(
                        bus,
                        &SessionCapabilities::current(),
                        registry,
                        |app| app.root.pid() == pid,
                        deadline,
                    )
                    .map(|read| read.windows)
                },
            )
        },
        || session_origin::runs_as_service(pid),
        || {
            session_origin::child_of_display_owner(pid, |parent| {
                is_display_owner(caps, parent, deadline)
            })
        },
        || owns_session_bus_name(pid, deadline),
    )
}

/// The ownership of a process that does not answer on the accessibility bus.
/// A launch of this tool or a managed window proves it the caller's. Owning a
/// session bus name makes it a session service. Anything else is unproven, so
/// a nameless helper is never taken for the caller's. A fact that cannot be
/// read refuses.
fn silent_app_ownership(
    launched: impl FnOnce() -> Result<bool, AdapterError>,
    windowed: impl FnOnce() -> bool,
    named: impl FnOnce() -> Result<bool, AdapterError>,
) -> Result<Ownership, AdapterError> {
    session_origin::classify(launched, windowed, || Ok(false), || Ok(false), named)
}

/// Whether a process whose window frames the listing cannot classify is a
/// helper surface of the session itself, the compositor or a decoration frame
/// it hosts. The caller has proven the process has no managed window. One
/// that a launch of this tool started never is, and one the session did not
/// start is not proven to be. A fact that cannot be read proves nothing.
pub(in crate::system) fn is_helper_surface(
    pid: u32,
    owner: &DisplayOwner,
) -> Result<bool, AdapterError> {
    session_origin::is_session_service(
        || session_origin::launched_by_agent(pid),
        || false,
        || session_origin::runs_as_service(pid),
        || session_origin::on_display_owner_side(pid, |candidate| owner.is_owner(candidate)),
        || Ok(false),
    )
}

fn owns_session_bus_name(pid: u32, deadline: Deadline) -> Result<bool, AdapterError> {
    let connection = SessionBus::get(deadline)
        .map_err(|error| unknown().with_platform_detail(error.to_string()))?;
    crate::system::within(deadline, async { service_owner(pid, &connection).await })
        .map_err(|error| error.with_disposition(DeliverySemantics::not_delivered()))
}

pub(crate) fn ownership(
    caps: &SessionCapabilities,
    bus: &crate::system::SharedBus,
    pid: u32,
    instance: &str,
    deadline: Deadline,
) -> Result<Ownership, AdapterError> {
    let instance_matches = || matches!(process_facts::lookup(pid), Lookup::Found(facts) if same_run(&facts.instance, instance));
    if !instance_matches() {
        return Err(unknown());
    }
    let owner = DisplayOwner::read(caps, deadline);
    if !owner.names_owner() {
        return Err(unknown());
    }
    let display_owner = owner.is_owner(pid)?;
    if !instance_matches() {
        return Err(unknown());
    }
    if display_owner {
        return Ok(Ownership::Protected);
    }
    let registry = crate::system::registry::read_registry_for(bus, Some(pid), deadline)
        .map_err(|error| unknown().with_platform_detail(error.to_string()))?;
    if !instance_matches() {
        return Err(unknown());
    }
    let answered = registry
        .apps
        .iter()
        .any(|app| app.root.pid() == pid && app.answered);
    let found = if answered {
        answering_app_ownership(caps, bus, &registry, pid, deadline)?
    } else {
        silent_app_ownership(
            || session_origin::launched_by_agent(pid),
            || has_managed_window(caps, pid, deadline),
            || owns_session_bus_name(pid, deadline),
        )?
    };
    if !instance_matches() {
        return Err(unknown());
    }
    Ok(found)
}

#[cfg(test)]
#[path = "protected_tests.rs"]
mod tests;
