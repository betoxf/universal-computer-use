use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use agent_desktop_core::{AdapterError, Deadline, ProcessIdentity};
use zbus::Connection;

use super::cached_connection::Endpoints;
use crate::system::process::{foreign, proc_stat, process_facts};
use crate::system::{REGISTRY_SERVICE, owner_process_id, within};

static LOCALITY: Mutex<Option<HashMap<String, PeerLocality>>> = Mutex::new(None);

/// Where the peer of a bus socket lives, decided once from the pid the kernel
/// attests for it (`SO_PEERCRED`). The kernel reports 0 for a peer outside
/// this PID namespace, which the credential read surfaces as an error with
/// OS code 0; any other failed read leaves the peer `Unavailable`. A peer that is visible and in this namespace is local,
/// whichever process opened the socket, so a socket-activated `systemd --user`
/// bus is local. Every pid the daemon reports is local only on a local peer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PeerLocality {
    Local(u32),
    Namespaced,
    Unavailable,
}

impl PeerLocality {
    pub(crate) fn decide(peer: Option<u32>, in_our_namespace: impl Fn(u32) -> bool) -> Self {
        match peer {
            None => Self::Unavailable,
            Some(pid) if pid != 0 && in_our_namespace(pid) => Self::Local(pid),
            Some(_) => Self::Namespaced,
        }
    }

    /// Whether the kernel's table of unix sockets names every listener this
    /// session can reach. A bus socket whose peer lives in another PID
    /// namespace is shared across it, and a display listener shared the same
    /// way has no row in the table. The peer is read from the socket itself,
    /// so this needs no bus connection.
    pub(crate) fn table_is_complete() -> bool {
        let endpoints = Endpoints::current();
        let addresses = [
            Some(endpoints.session_address()),
            endpoints.accessibility_address(),
        ];
        !addresses
            .into_iter()
            .flatten()
            .filter_map(socket_path)
            .any(|path| Self::of_socket(&path) == Self::Namespaced)
    }

    fn of_socket(path: &str) -> Self {
        if let Some(held) = Self::held(path) {
            return held;
        }
        let locality = Self::decide(peer_of_socket(path), shares_namespace);
        Self::keep(path, locality);
        locality
    }

    fn held(key: &str) -> Option<Self> {
        LOCALITY
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .and_then(|known| known.get(key).copied())
    }

    fn keep(key: &str, locality: Self) {
        if locality != Self::Unavailable {
            LOCALITY
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get_or_insert_with(HashMap::new)
                .insert(key.to_owned(), locality);
        }
    }

    pub(crate) async fn of(connection: &Connection) -> Self {
        let guid = connection.server_guid().to_string();
        if let Some(locality) = Self::held(&guid) {
            return locality;
        }
        let peer = match connection.peer_creds().await {
            Ok(credentials) => credentials.process_id(),
            Err(error) if error.raw_os_error() == Some(0) => Some(0),
            Err(_) => None,
        };
        let locality = Self::decide(peer, shares_namespace);
        Self::keep(&guid, locality);
        locality
    }

    /// Records `pid`, as the bus named it for `bus_name`, as foreign unless the
    /// peer is local, so no later read of that number goes to `/proc`.
    pub(crate) async fn note_owner(connection: &Connection, bus_name: &str, pid: u32) {
        if matches!(Self::of(connection).await, Self::Local(_)) {
            return;
        }
        let guid = connection.server_guid().to_string();
        foreign::record(pid, foreign::instance_of(&guid, bus_name));
    }
}

/// The filesystem path of a `unix:path=` bus address.
fn socket_path(address: &str) -> Option<String> {
    let rest = address.strip_prefix("unix:")?;
    rest.split(',')
        .find_map(|part| part.strip_prefix("path="))
        .map(str::to_owned)
}

/// The pid the kernel attests for the listener of the socket at `path`, read
/// with `getsockopt` so a pid of 0, which means the listener is outside this
/// PID namespace, stays a plain 0. `None` when the socket cannot be reached.
fn peer_of_socket(path: &str) -> Option<u32> {
    let socket = rustix::net::socket_with(
        rustix::net::AddressFamily::UNIX,
        rustix::net::SocketType::STREAM,
        rustix::net::SocketFlags::CLOEXEC | rustix::net::SocketFlags::NONBLOCK,
        None,
    )
    .ok()?;
    let address = rustix::net::SocketAddrUnix::new(path).ok()?;
    rustix::net::connect(&socket, &address).ok()?;
    let mut credentials = libc::ucred {
        pid: -1,
        uid: 0,
        gid: 0,
    };
    let mut length = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let status = unsafe {
        libc::getsockopt(
            std::os::fd::AsRawFd::as_raw_fd(&socket),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            std::ptr::from_mut(&mut credentials).cast(),
            &mut length,
        )
    };
    (status == 0)
        .then(|| u32::try_from(credentials.pid).ok())
        .flatten()
}

fn shares_namespace(pid: u32) -> bool {
    let ours = std::fs::read_link("/proc/self/ns/pid").ok();
    let theirs = std::fs::read_link(format!("/proc/{pid}/ns/pid")).ok();
    match (ours, theirs) {
        (Some(ours), Some(theirs)) => ours == theirs,
        _ => std::path::Path::new(&format!("/proc/{pid}/stat")).exists(),
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct ServiceOwner {
    connection: String,
    name: String,
    process: ProcessIdentity,
}

impl ServiceOwner {
    pub(crate) fn read(
        connection: &Connection,
        known: Option<&Self>,
        deadline: Deadline,
    ) -> Result<Self, AdapterError> {
        within(deadline, async {
            let reply = connection
                .call_method(
                    Some("org.freedesktop.DBus"),
                    "/org/freedesktop/DBus",
                    Some("org.freedesktop.DBus"),
                    "GetNameOwner",
                    &(REGISTRY_SERVICE,),
                )
                .await
                .map_err(|error| crate::system::classify(&error))?;
            let name = reply
                .body()
                .deserialize::<String>()
                .map_err(|error| crate::system::classify(&error))?;
            let connection_id = format!(
                "{}:{}",
                connection.server_guid(),
                connection.unique_name().map_or("", |name| name.as_str())
            );
            let locality = PeerLocality::of(connection).await;
            if let Some(known) =
                known.filter(|known| known.connection == connection_id && known.name == name)
            {
                let current = if matches!(locality, PeerLocality::Local(_)) {
                    instance(known.process.pid.get())?
                } else {
                    foreign::instance_of(&connection.server_guid().to_string(), &name)
                };
                if current != known.process.instance {
                    return Err(AdapterError::internal(
                        "The registry service process changed during the read",
                    ));
                }
                return Ok(known.clone());
            }
            if locality == PeerLocality::Unavailable {
                return Err(AdapterError::internal(
                    "The bus peer credentials could not be read, so the registry service is not proven local",
                ));
            }
            let pid = owner_process_id(connection, &name)
                .await
                .map_err(|error| crate::system::classify(&error))?;
            let process_instance = if matches!(locality, PeerLocality::Local(_)) {
                instance(pid)?
            } else {
                foreign::instance_of(&connection.server_guid().to_string(), &name)
            };
            Ok(Self {
                connection: connection_id,
                name,
                process: ProcessIdentity::new(pid, process_instance),
            })
        })
    }
}

fn instance(pid: u32) -> Result<String, AdapterError> {
    if let Some(token) = foreign::token(pid) {
        return Ok(token);
    }
    proc_stat::read_stat(pid)
        .ok()
        .flatten()
        .map(|stat| process_facts::instance_token(stat.start_time))
        .ok_or_else(|| {
            AdapterError::internal("The registry service process identity could not be read")
        })
}

#[cfg(test)]
#[path = "service_owner_tests.rs"]
mod tests;
