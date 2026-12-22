use super::service_owner::ServiceOwner;
use crate::system::SharedBus;
use agent_desktop_core::{AdapterError, Deadline};
use std::ffi::OsString;
use std::sync::{Mutex, PoisonError};
use zbus::Connection;
use zbus::blocking::Connection as BlockingConnection;

pub(crate) struct CachedConnection {
    endpoints: Endpoints,
    pub(crate) connection: Option<Connection>,
}

/// The bus addresses one open connects to, read from the environment once and
/// passed into the open. Two values are equal when they name the same buses,
/// whatever other session variables changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Endpoints {
    session: String,
    accessibility: Option<OsString>,
}

impl Endpoints {
    pub(crate) fn current() -> Self {
        Self::read(&|name| std::env::var_os(name))
    }

    fn read(variable: &dyn Fn(&str) -> Option<OsString>) -> Self {
        let set = |name: &str| variable(name).filter(|value| !value.is_empty());
        let text = |name: &str| set(name).and_then(|value| value.into_string().ok());
        let session = text("DBUS_SESSION_BUS_ADDRESS").unwrap_or_else(|| {
            let runtime = text("XDG_RUNTIME_DIR")
                .unwrap_or_else(|| format!("/run/user/{}", rustix::process::geteuid().as_raw()));
            format!("unix:path={runtime}/bus")
        });
        Self {
            session,
            accessibility: set("AT_SPI_BUS_ADDRESS"),
        }
    }

    #[cfg(test)]
    pub(crate) fn for_session(address: &str) -> Self {
        Self::read(&|name| (name == "DBUS_SESSION_BUS_ADDRESS").then(|| address.into()))
    }

    pub(crate) fn session_address(&self) -> &str {
        &self.session
    }

    pub(crate) fn accessibility_address(&self) -> Option<&str> {
        self.accessibility
            .as_deref()
            .and_then(|value| value.to_str())
    }
}

pub(crate) fn get(
    slot: &Mutex<Option<CachedConnection>>,
    deadline: Deadline,
    open: impl FnOnce(&Endpoints, bool) -> Result<Connection, AdapterError>,
) -> Result<Connection, AdapterError> {
    get_sampling(slot, deadline, &Endpoints::current, open)
}

fn get_sampling(
    slot: &Mutex<Option<CachedConnection>>,
    deadline: Deadline,
    sample: &dyn Fn() -> Endpoints,
    open: impl FnOnce(&Endpoints, bool) -> Result<Connection, AdapterError>,
) -> Result<Connection, AdapterError> {
    deadline.ensure_remaining()?;
    let endpoints = sample();
    let mut held = slot.lock().unwrap_or_else(PoisonError::into_inner);
    if held
        .as_ref()
        .is_some_and(|cached| cached.endpoints != endpoints)
    {
        *held = None;
    }
    if let Some(connection) = held.as_ref().and_then(|cached| cached.connection.as_ref())
        && !connection.is_closed()
    {
        return Ok(connection.clone());
    }
    let reconnect = held.is_some();
    if let Some(cached) = held.as_mut() {
        cached.connection = None;
    }
    drop(held);
    let connection = open(&endpoints, reconnect)?;
    deadline.ensure_remaining()?;
    let mut held = slot.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(cached) = held.as_ref()
        && cached.endpoints == endpoints
        && let Some(connection) = cached.connection.as_ref()
        && !connection.is_closed()
    {
        return Ok(connection.clone());
    }
    if sample() != endpoints {
        return Ok(connection);
    }
    *held = Some(CachedConnection {
        endpoints,
        connection: Some(connection.clone()),
    });
    Ok(connection)
}

/// What the slot holds for the current environment. `Lost` is a connection this
/// process established and no longer has; unlike `NeverOpened` it means the bus
/// must not be activated again.
pub(crate) enum SlotState {
    NeverOpened,
    Live(Connection),
    Lost,
}

/// The slot's state for `endpoints`, read without opening a connection. A
/// change of bus endpoint makes the slot `NeverOpened`, exactly as `get`
/// discards it; a change of any other session variable does not.
pub(crate) fn state(slot: &Mutex<Option<CachedConnection>>, endpoints: &Endpoints) -> SlotState {
    let held = slot.lock().unwrap_or_else(PoisonError::into_inner);
    match held.as_ref() {
        Some(cached) if cached.endpoints == *endpoints => match cached.connection.as_ref() {
            Some(connection) if !connection.is_closed() => SlotState::Live(connection.clone()),
            _ => SlotState::Lost,
        },
        _ => SlotState::NeverOpened,
    }
}

pub(crate) fn forget(slot: &Mutex<Option<CachedConnection>>, connection: &Connection) {
    let mut held = slot.lock().unwrap_or_else(PoisonError::into_inner);
    if held
        .as_ref()
        .and_then(|cached| cached.connection.as_ref())
        .is_some_and(|cached| {
            cached.server_guid() == connection.server_guid()
                && cached.unique_name() == connection.unique_name()
        })
        && let Some(cached) = held.as_mut()
    {
        cached.connection = None;
    }
}

pub(crate) struct ReadView {
    pub(crate) connection: BlockingConnection,
    owner: ServiceOwner,
}

impl ReadView {
    pub(crate) fn begin(bus: &SharedBus, deadline: Deadline) -> Result<Self, AdapterError> {
        let connection = bus.get(deadline)?;
        let owner = bus.registry_owner(&connection, deadline)?;
        bus.register_owner(&connection, &owner, deadline)?;
        Ok(Self { connection, owner })
    }

    pub(crate) fn finish(&self, deadline: Deadline) -> Result<(), AdapterError> {
        if ServiceOwner::read(self.connection.inner(), Some(&self.owner), deadline)? != self.owner {
            return Err(AdapterError::internal(
                "The registry service changed during the inventory read",
            )
            .with_suggestion("Retry with a fresh inventory before acting"));
        }
        deadline.ensure_remaining()
    }
}

#[cfg(test)]
#[path = "cached_connection_tests.rs"]
mod tests;
