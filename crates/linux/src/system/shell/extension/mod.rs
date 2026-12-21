//! The agent-desktop GNOME Shell extension. It runs inside the compositor.
//! Its source is `crates/linux/assets/gnome-shell-extension/`.
//!
//! Property: the extension is `Connected` only when the unique bus name that
//! the process serving this Wayland desktop owns answered the protocol
//! version this build speaks. Anything else is `Degraded` or `Unavailable`.

use std::time::Duration;

use agent_desktop_core::Deadline;
use zbus::zvariant::OwnedValue;

use crate::system::bus::session_bus::SessionBus;
use crate::system::context::service_owner::PeerLocality;
use crate::system::display::session_capabilities::SessionCapabilities;
use crate::system::process::protected::is_display_owner;
use crate::system::{owner_process_id, within};

const BUS_NAME: &str = "dev.agentbrowser.AgentDesktop";
const OBJECT_PATH: &str = "/dev/agentbrowser/AgentDesktop";
const INTERFACE: &str = "dev.agentbrowser.AgentDesktop.Shell";
const BUS_DAEMON: &str = "org.freedesktop.DBus";
const PROTOCOL_VERSION: u32 = 1;
const MISMATCH: [&str; 2] = [
    "org.freedesktop.DBus.Error.UnknownProperty",
    "org.freedesktop.DBus.Error.InvalidArgs",
];
/// The share of a caller's budget one extension probe may take, so a shell
/// that stops answering leaves the extension unavailable for that call
/// instead of spending the command.
const READ_SLICE: Duration = Duration::from_millis(500);

/// What this desktop's agent-desktop GNOME Shell extension can answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExtensionState {
    /// The extension is absent, not on Wayland, or was not proven for this call.
    Unavailable,
    /// The process serving the desktop owns the name and speaks this build's
    /// protocol.
    Connected,
    /// The name is owned, but not by a proven desktop owner, or its owner
    /// answers another protocol. Callers read as if it were absent.
    Degraded,
}

impl ExtensionState {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Unavailable => "unavailable",
            Self::Connected => "connected",
            Self::Degraded => "degraded",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Owner {
    Desktop,
    Other,
    Unproven,
}

fn owner_of(locality: PeerLocality, inspect: impl FnOnce() -> Option<bool>) -> Owner {
    match locality {
        PeerLocality::Local(_) => match inspect() {
            Some(true) => Owner::Desktop,
            Some(false) => Owner::Other,
            None => Owner::Unproven,
        },
        PeerLocality::Namespaced => Owner::Other,
        PeerLocality::Unavailable => Owner::Unproven,
    }
}

fn version_state(reply: Result<OwnedValue, zbus::Error>) -> ExtensionState {
    match reply {
        Ok(value) => match value.downcast_ref::<u32>() {
            Ok(PROTOCOL_VERSION) => ExtensionState::Connected,
            _ => ExtensionState::Degraded,
        },
        Err(zbus::Error::MethodError(name, _, _)) if MISMATCH.contains(&name.as_str()) => {
            ExtensionState::Degraded
        }
        Err(_) => ExtensionState::Unavailable,
    }
}

async fn call<T>(
    connection: &zbus::Connection,
    to: &str,
    (path, interface, method): (&str, &str, &str),
    body: &(impl zbus::export::serde::Serialize + zbus::zvariant::DynamicType),
) -> Result<T, zbus::Error>
where
    T: for<'d> zbus::zvariant::DynamicDeserialize<'d>,
{
    connection
        .call_method(Some(to), path, Some(interface), method, body)
        .await?
        .body()
        .deserialize::<T>()
}

fn read_version(connection: &zbus::Connection, owner: &str, deadline: Deadline) -> ExtensionState {
    let get = (OBJECT_PATH, "org.freedesktop.DBus.Properties", "Get");
    match within(deadline, async {
        Ok(call::<OwnedValue>(connection, owner, get, &(INTERFACE, "Version")).await)
    }) {
        Ok(reply) => version_state(reply),
        Err(_) => ExtensionState::Unavailable,
    }
}

fn probe(caps: &SessionCapabilities, deadline: Deadline) -> ExtensionState {
    let Ok(connection) = SessionBus::get(deadline) else {
        return ExtensionState::Unavailable;
    };
    let daemon = ("/org/freedesktop/DBus", BUS_DAEMON, "GetNameOwner");
    let owner = match within(deadline, async {
        Ok(call::<String>(&connection, BUS_DAEMON, daemon, &(BUS_NAME,)).await)
    }) {
        Ok(Ok(owner)) => owner,
        _ => return ExtensionState::Unavailable,
    };
    let locality = match within(deadline, async { Ok(PeerLocality::of(&connection).await) }) {
        Ok(locality) => locality,
        Err(_) => return ExtensionState::Unavailable,
    };
    let relation = owner_of(locality, || {
        let pid = within(deadline, async {
            Ok(owner_process_id(&connection, &owner).await)
        })
        .ok()?
        .ok()?;
        is_display_owner(caps, pid, deadline).ok()
    });
    match relation {
        Owner::Desktop => read_version(&connection, &owner, deadline),
        Owner::Other => ExtensionState::Degraded,
        Owner::Unproven => ExtensionState::Unavailable,
    }
}

/// Probes the extension fresh for this use; off Wayland it is never asked.
pub(crate) fn state(caps: &SessionCapabilities, deadline: Deadline) -> ExtensionState {
    if !caps.wayland_desktop() {
        return ExtensionState::Unavailable;
    }
    probe(caps, deadline.capped(READ_SLICE))
}

#[cfg(test)]
#[path = "extension_tests.rs"]
mod tests;
