use std::io::ErrorKind;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use agent_desktop_core::{AdapterError, Deadline, ErrorCode};
use zbus::Connection as AsyncConnection;
use zbus::blocking::Connection;

use crate::input::x11::key_settle::{self, AnnouncedClient};
use crate::system::bus::bus_deadline::within;
use crate::system::bus::bus_fault::Stage;
use crate::system::bus::bus_fault::{BusFault, is_timed_out};
use crate::system::bus::client_lifecycle::{ClientEvent, ClientState, connect, next};
use crate::system::context::cached_connection::{self, CachedConnection, Endpoints, SlotState};
use crate::system::context::service_owner::ServiceOwner;

pub(crate) const REGISTRY_SERVICE: &str = "org.a11y.atspi.Registry";
pub(crate) const REGISTRY_ROOT_PATH: &str = "/org/a11y/atspi/accessible/root";
const REGISTRY_PATH: &str = "/org/a11y/atspi/registry";
const REGISTRY_INTERFACE: &str = "org.a11y.atspi.Registry";
const LISTENED_EVENT: &str = "window:activate";
pub(crate) const PROPERTIES_INTERFACE: &str = "org.freedesktop.DBus.Properties";
pub(crate) const ACCESSIBLE_INTERFACE: &str = "org.a11y.atspi.Accessible";

pub(crate) fn classify(error: &zbus::Error) -> AdapterError {
    classify_at(Stage::AccessibilityBus, error)
}

pub(crate) fn classify_at(stage: Stage, error: &zbus::Error) -> AdapterError {
    if is_timed_out(error) {
        return AdapterError::timeout("The accessibility bus did not answer in time")
            .with_platform_detail(error.to_string());
    }
    match BusFault::of(stage, error) {
        Some(fault) => fault.into_error(error),
        None => AdapterError::new(
            ErrorCode::Internal,
            "The accessibility bus returned an unexpected error",
        )
        .with_suggestion("Retry the command; report the platform detail if it persists")
        .with_platform_detail(error.to_string()),
    }
}

/// The one mapping from an unavailable bus to the error a reconnect reports. A
/// caller that already had a connection lost it, which is not the same as a
/// session that never offered one, so both `get` and `probe` report it as
/// internal rather than as an unsupported platform.
fn lost_bus_error(reconnect: bool, error: AdapterError) -> AdapterError {
    if !reconnect || error.code != ErrorCode::PlatformNotSupported {
        return error;
    }
    AdapterError::internal("The established accessibility bus was lost")
        .with_suggestion("Retry after the application's accessibility connection recovers")
        .with_platform_detail(error.platform_detail.unwrap_or(error.message))
}

pub(super) fn announce_if(
    bus: &SharedBus,
    state: ClientState,
    event: ClientEvent,
    connection: &AsyncConnection,
    deadline: Deadline,
) -> Result<(), AdapterError> {
    if next(state, event).0.announces() {
        within(deadline, announce_listener(connection))?;
        bus.record_announcement();
    }
    Ok(())
}

/// Chromium and Electron track which window is active only once an assistive
/// client has told the registry it listens for events, and until then a
/// window the window manager has made active still reads as not active. A
/// client that never reads the tree through libatspi has to say so itself.
async fn announce_listener(connection: &AsyncConnection) -> Result<(), AdapterError> {
    connection
        .call_method(
            Some(REGISTRY_SERVICE),
            REGISTRY_PATH,
            Some(REGISTRY_INTERFACE),
            "RegisterEvent",
            &(LISTENED_EVENT, Vec::<String>::new(), ""),
        )
        .await
        .map(|_| ())
        .map_err(|error| classify(&error))
}

/// Reads `ChildCount` from the AT-SPI registry root, which answers even when
/// no application is registered. A connection-level failure drops `connection`
/// from `bus` so the next call reconnects.
pub(crate) fn probe_registry(
    bus: &SharedBus,
    connection: &Connection,
    deadline: Deadline,
) -> Result<(), AdapterError> {
    deadline.ensure_remaining()?;
    within(deadline, async {
        connection
            .inner()
            .call_method(
                Some(REGISTRY_SERVICE),
                REGISTRY_ROOT_PATH,
                Some(PROPERTIES_INTERFACE),
                "Get",
                &(ACCESSIBLE_INTERFACE, "ChildCount"),
            )
            .await
            .map(|_| ())
            .map_err(|error| {
                if is_connection_failure(&error) {
                    bus.forget(connection);
                }
                classify(&error)
            })
    })?;
    deadline.ensure_remaining()
}

pub(crate) fn is_connection_failure(error: &zbus::Error) -> bool {
    match error {
        zbus::Error::InputOutput(io) | zbus::Error::Connection(io, _) => {
            io.kind() != ErrorKind::TimedOut
        }
        zbus::Error::MethodError(..) => false,
        _ => false,
    }
}

/// The process-wide accessibility connection, opened on first use. A success
/// is kept; a failure is returned and the next call tries again. The
/// announcement is released before the connection closes, so the settle for
/// this process's last key is paid while it is still on the bus.
#[derive(Default)]
pub(crate) struct SharedBus {
    announced: Mutex<Option<AnnouncedClient>>,
    slot: Mutex<Option<CachedConnection>>,
    owner: Mutex<Option<ServiceOwner>>,
}

impl SharedBus {
    #[cfg(test)]
    fn cached(&self) -> Option<Connection> {
        self.slot
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .and_then(|cached| cached.connection.clone().map(Into::into))
    }

    fn identity(&self) -> usize {
        std::ptr::from_ref(self) as usize
    }

    /// Runs `body` as one observation on this thread: the first connection
    /// `get` returns inside it is the connection every later `get` returns
    /// until it closes. A closed pin fails `get` with the bus-lost error and
    /// the next command takes a fresh connection, so the token read, the walk,
    /// the placement and the toolkit reads of one snapshot cannot span two bus
    /// epochs.
    pub(crate) fn observing<T>(&self, body: impl FnOnce() -> T) -> T {
        let _scope = observation_pin::enter(self.identity());
        body()
    }

    pub(crate) fn get(&self, deadline: Deadline) -> Result<Connection, AdapterError> {
        if let Some(held) = observation_pin::held(self.identity()) {
            return if held.inner().is_closed() {
                Err(lost_bus_error(
                    true,
                    AdapterError::new(
                        ErrorCode::PlatformNotSupported,
                        "The observation's accessibility connection closed",
                    ),
                ))
            } else {
                Ok(held)
            };
        }
        let connection = self.take(deadline)?;
        observation_pin::hold(self.identity(), &connection);
        Ok(connection)
    }

    fn take(&self, deadline: Deadline) -> Result<Connection, AdapterError> {
        cached_connection::get(&self.slot, deadline, |endpoints, reconnect| {
            connect(self, endpoints, deadline, reconnect, ClientEvent::Read)
                .map(|connection| connection.inner().clone())
                .map_err(|error| lost_bus_error(reconnect, error))
        })
        .map(Into::into)
    }

    fn record_announcement(&self) {
        let mut held = self
            .announced
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if held.is_none() {
            *held = Some(key_settle::announce());
        }
    }

    /// Releases this connection's announcement, waiting out the settle for the
    /// last key when this was the last announced client of the process.
    pub(crate) fn release_announcement(&self) -> Duration {
        let held = self
            .announced
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        held.map_or(Duration::ZERO, |mut client| client.release_and_settle())
    }

    #[cfg(test)]
    fn holds_announcement(&self) -> bool {
        self.announced
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }

    /// A connection for a read that only checks the registry answers. A live
    /// announced connection is reused. A session that never opened one gets a
    /// transient silent connection. One whose connection was lost reconnects
    /// without activating a bus the session no longer runs, and reports the loss
    /// if the bus is still gone.
    pub(crate) fn probe(&self, deadline: Deadline) -> Result<Connection, AdapterError> {
        deadline.ensure_remaining()?;
        let endpoints = Endpoints::current();
        match cached_connection::state(&self.slot, &endpoints) {
            SlotState::Live(connection) => Ok(connection.into()),
            SlotState::NeverOpened => {
                connect(self, &endpoints, deadline, false, ClientEvent::Probe)
            }
            SlotState::Lost => connect(self, &endpoints, deadline, true, ClientEvent::Probe)
                .map_err(|error| lost_bus_error(true, error)),
        }
    }

    pub(crate) fn forget_cached(&self) {
        if let Some(cached) = self
            .slot
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_mut()
        {
            cached.connection = None;
        }
    }

    pub(crate) fn registry_owner(
        &self,
        connection: &Connection,
        deadline: Deadline,
    ) -> Result<ServiceOwner, AdapterError> {
        let known = self
            .owner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        ServiceOwner::read(connection.inner(), known.as_ref(), deadline)
    }

    pub(crate) fn register_owner(
        &self,
        connection: &Connection,
        owner: &ServiceOwner,
        deadline: Deadline,
    ) -> Result<(), AdapterError> {
        let registered = self
            .owner
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if registered.as_ref() != Some(owner) {
            announce_if(
                self,
                ClientState::Listening,
                ClientEvent::RegistryReplaced,
                connection.inner(),
                deadline,
            )?;
            *self.owner.lock().unwrap_or_else(PoisonError::into_inner) = Some(owner.clone());
        }
        Ok(())
    }

    pub(crate) fn forget(&self, connection: &Connection) {
        cached_connection::forget(&self.slot, connection.inner());
    }
}

#[cfg(test)]
#[path = "bus_tests.rs"]
pub(crate) mod tests;

#[cfg(test)]
#[path = "recovery_fixture_tests.rs"]
pub(crate) mod recovery_fixture;

#[cfg(test)]
mod recovery_tests;

#[cfg(test)]
#[path = "registry_pid_tests.rs"]
mod registry_pid_tests;

pub(super) mod bus_deadline {
    use std::future::Future;
    use std::time::Duration;

    use agent_desktop_core::{AdapterError, Deadline};
    use async_io::Timer;
    use futures_lite::future::or;

    /// Drives `future` to completion, giving up with the deadline's timeout error
    /// once the caller's remaining budget is spent.
    pub(crate) fn within<T>(
        deadline: Deadline,
        future: impl Future<Output = Result<T, AdapterError>>,
    ) -> Result<T, AdapterError> {
        let slice = deadline.remaining_slice(Duration::MAX)?;
        zbus::block_on(or(future, async move {
            Timer::after(slice).await;
            Err(deadline.timeout_error())
        }))
    }
}
pub(super) mod bus_fault;
pub(crate) mod client_lifecycle;
pub(super) mod observation_pin;
pub(super) mod bus_process {
    use agent_desktop_core::AdapterError;
    use zbus::Connection;

    use crate::system::classify;
    use crate::system::context::service_owner::PeerLocality;

    const BUS_DAEMON: &str = "org.freedesktop.DBus";
    const BUS_DAEMON_PATH: &str = "/org/freedesktop/DBus";

    /// The process id behind a unique bus name as the bus daemon reports it, with
    /// the daemon's own error. A name nobody owns is `NameHasNoOwner`, which means
    /// the application left, so a caller that must tell that from an unreachable
    /// bus reads the error itself.
    pub(crate) async fn owner_process_id(
        connection: &Connection,
        bus_name: &str,
    ) -> Result<u32, zbus::Error> {
        let pid = connection
            .call_method(
                Some(BUS_DAEMON),
                BUS_DAEMON_PATH,
                Some(BUS_DAEMON),
                "GetConnectionUnixProcessID",
                &(bus_name,),
            )
            .await
            .and_then(|reply| reply.body().deserialize::<u32>())?;
        PeerLocality::note_owner(connection, bus_name, pid).await;
        Ok(pid)
    }

    /// The process id behind a unique bus name, asked of the bus daemon, which
    /// answers even for a process that has stopped answering its own calls.
    pub(crate) async fn process_id(
        connection: &Connection,
        bus_name: String,
    ) -> (String, Result<u32, AdapterError>) {
        let pid = owner_process_id(connection, &bus_name)
            .await
            .map_err(|error| classify(&error));
        (bus_name, pid)
    }
}
pub(crate) mod bus_slice {
    use std::future::Future;
    use std::time::Duration;

    use async_io::Timer;
    use futures_lite::future::or;

    /// Awaits `future` for at most `slice`; `None` means it did not answer in
    /// time, which is how a stopped application looks from the bus.
    pub(crate) async fn within_slice<T>(
        slice: Duration,
        future: impl Future<Output = T>,
    ) -> Option<T> {
        or(async { Some(future.await) }, async {
            Timer::after(slice).await;
            None
        })
        .await
    }
}
pub(crate) mod session_bus;
pub(crate) mod window_id;
