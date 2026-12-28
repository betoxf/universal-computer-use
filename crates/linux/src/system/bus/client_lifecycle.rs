//! The lifecycle of this process's accessibility bus client.
//!
//! A client is `Listening` once it has announced itself to the registry, which
//! Chromium-family applications need before they report the active window.
//! A probe only asks whether the registry answers, so it never announces and
//! never becomes the cached client. Safety property: a process whose events
//! are only probes and losses never sends `RegisterEvent`.
use crate::system::bus::bus_deadline::within;
use crate::system::bus::bus_fault::Stage;
use crate::system::bus::{SharedBus, announce_if, classify, classify_at};
use crate::system::context::cached_connection::Endpoints;
use agent_desktop_core::{AdapterError, DEFAULT_OPERATION_TIMEOUT_MS, Deadline};
use std::time::Duration;
use zbus::Connection as AsyncConnection;
use zbus::blocking::Connection;
use zbus::connection::Builder;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClientState {
    Closed,
    Listening,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClientEvent {
    Read,
    Probe,
    RegistryReplaced,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClientAction {
    None,
    OpenAnnounced,
    OpenSilent,
    Announce,
}

impl ClientAction {
    pub(crate) fn announces(self) -> bool {
        matches!(self, Self::OpenAnnounced | Self::Announce)
    }
}

/// The one transition function: what to do for `event` in `state`, and the
/// state that follows.
pub(crate) fn next(state: ClientState, event: ClientEvent) -> (ClientAction, ClientState) {
    use ClientAction::{Announce, None as Nothing, OpenAnnounced, OpenSilent};
    use ClientEvent::{Probe, Read, RegistryReplaced};
    use ClientState::{Closed, Listening};
    match (state, event) {
        (Closed, Read) => (OpenAnnounced, Listening),
        (Closed, Probe) => (OpenSilent, Closed),
        (Closed, RegistryReplaced) => (Nothing, Closed),
        (Listening, Read | Probe) => (Nothing, Listening),
        (Listening, RegistryReplaced) => (Announce, Listening),
    }
}

pub(super) const BUS_SERVICE: &str = "org.a11y.Bus";
pub(super) const BUS_PATH: &str = "/org/a11y/bus";

fn discover_address(
    endpoints: &Endpoints,
    deadline: Deadline,
    reconnect: bool,
) -> Result<String, AdapterError> {
    let at_session = |error: zbus::Error| classify_at(Stage::SessionBus, &error);
    within(deadline, async {
        let session = Builder::address(endpoints.session_address())
            .map_err(at_session)?
            .build()
            .await
            .map_err(at_session)?;
        let proxy = zbus::Proxy::new(&session, BUS_SERVICE, BUS_PATH, BUS_SERVICE)
            .await
            .map_err(at_session)?;
        let flags = if reconnect {
            zbus::proxy::MethodFlags::NoAutoStart.into()
        } else {
            Default::default()
        };
        proxy
            .call_with_flags("GetAddress", flags, &())
            .await
            .map_err(at_session)?
            .ok_or_else(|| AdapterError::internal("The accessibility bus returned no address"))
    })
}

/// Opens the accessibility bus and announces it for `event`. A `Probe`
/// connection never announces this process as an event listener, for callers
/// that only need to know the registry answers: Chromium-family applications
/// deliver accessibility events to announced listeners and can crash when one
/// leaves mid-event. A probe of a connection this process already lost must not
/// activate a replacement bus, so it asks for the address the way a reconnect
/// does.
pub(super) fn connect(
    bus: &SharedBus,
    endpoints: &Endpoints,
    deadline: Deadline,
    reconnect: bool,
    event: ClientEvent,
) -> Result<Connection, AdapterError> {
    let connection = open(endpoints, deadline, reconnect)?;
    announce_if(bus, ClientState::Closed, event, &connection, deadline)?;
    Ok(connection.into())
}

fn open(
    endpoints: &Endpoints,
    deadline: Deadline,
    reconnect: bool,
) -> Result<AsyncConnection, AdapterError> {
    deadline.ensure_remaining()?;
    let address = discover_address(endpoints, deadline, reconnect)?;
    deadline.ensure_remaining()?;
    within(deadline, async {
        Builder::address(address.as_str())
            .map_err(|error| classify(&error))?
            .method_timeout(Duration::from_millis(DEFAULT_OPERATION_TIMEOUT_MS))
            .build()
            .await
            .map_err(|error| classify(&error))
    })
}

#[cfg(test)]
#[path = "client_lifecycle_tests.rs"]
mod tests;
