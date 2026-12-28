use agent_desktop_core::{AdapterError, Deadline, DeliverySemantics, ErrorCode};
use serde_json::json;
use zbus::Connection;
use zbus::zvariant::DynamicType;
use zbus::zvariant::OwnedObjectPath;

use super::sink::{Edge, Emitted, SinkNeed, WaylandSink};
use crate::input::held_scope::{HeldScope, unrecorded};
use crate::system::bus::session_bus::{SessionBus, is_transport_failure};
use crate::system::process::process_facts;
use crate::system::{owner_process_id, within};
use crate::tree::properties::absence::{UNKNOWN_INTERFACE, UNKNOWN_METHOD, UNKNOWN_OBJECT};

use super::compositor_owner::require_compositor;
use super::desktop_error::{classify_call, creation_failure, unsupported_backend};

const SERVICE: &str = "org.gnome.Mutter.RemoteDesktop";
const PATH: &str = "/org/gnome/Mutter/RemoteDesktop";
const SESSION_INTERFACE: &str = "org.gnome.Mutter.RemoteDesktop.Session";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const FAILED: &str = "org.freedesktop.DBus.Error.Failed";
const INVALID_KEY_EVENT: &str = "Invalid key event";
const STOP_BUDGET_MS: u64 = 1_000;
const BUS_DAEMON: &str = "org.freedesktop.DBus";
const TRANSPORT: &str = "mutter-remote-desktop";
const SEAT: &str = "session";

async fn call_session_method<B: zbus::export::serde::Serialize + DynamicType>(
    connection: &Connection,
    service: &str,
    path: &str,
    member: &str,
    body: &B,
) -> Result<(), zbus::Error> {
    connection
        .call_method(Some(service), path, Some(SESSION_INTERFACE), member, body)
        .await
        .map(|_| ())
}

/// A typed view of Mutter's RemoteDesktop service over the session bus
/// connection. It never holds the accessibility connection.
pub(crate) struct RemoteDesktop {
    connection: Connection,
    owner: Option<(String, u32)>,
    session: Option<OwnedObjectPath>,
    started: bool,
    stream: Option<(String, OwnedObjectPath)>,
}

impl RemoteDesktop {
    /// Reads who owns the service, then its version from that owner. A name
    /// with no live owner is refused without being started: activation runs
    /// whatever program a user service file names. The owner must be the
    /// session's compositor, and every later call goes to its unique name,
    /// which no other connection can take over.
    pub(crate) fn connect(deadline: Deadline) -> Result<Self, AdapterError> {
        let mut desktop = Self {
            connection: SessionBus::get(deadline)?,
            owner: None,
            session: None,
            started: false,
            stream: None,
        };
        let owner = within(deadline, async {
            let unsupported = |error: zbus::Error| {
                if is_transport_failure(&error) {
                    desktop.failed(&error)
                } else {
                    unsupported_backend(error)
                }
            };
            let owner = desktop
                .connection
                .call_method(
                    Some(BUS_DAEMON),
                    "/org/freedesktop/DBus",
                    Some(BUS_DAEMON),
                    "GetNameOwner",
                    &(SERVICE,),
                )
                .await
                .map_err(unsupported)?
                .body()
                .deserialize::<String>()
                .map_err(unsupported_backend)?;
            let pid = owner_process_id(&desktop.connection, &owner)
                .await
                .map_err(unsupported)?;
            let reply = desktop
                .connection
                .call_method(
                    Some(owner.as_str()),
                    PATH,
                    Some(PROPERTIES),
                    "Get",
                    &(SERVICE, "Version"),
                )
                .await
                .map_err(unsupported)?;
            let version = reply
                .body()
                .deserialize::<zbus::zvariant::OwnedValue>()
                .map_err(unsupported_backend)?;
            i32::try_from(version).map_err(unsupported_backend)?;
            Ok((owner, pid))
        })
        .map_err(|error| {
            desktop
                .forget_on_timeout(error)
                .with_details(json!({ "backend": SERVICE, "physical_delivery_started": false }))
                .with_disposition(DeliverySemantics::not_delivered())
        })?;
        require_compositor(SERVICE, owner.1, deadline)?;
        desktop.owner = Some(owner);
        Ok(desktop)
    }

    fn service(&self) -> &str {
        self.owner
            .as_ref()
            .map_or(SERVICE, |(owner, _)| owner.as_str())
    }

    fn session_path(&self) -> Result<&str, AdapterError> {
        self.session
            .as_ref()
            .map(|path| path.as_str())
            .ok_or_else(|| AdapterError::internal("The keyboard session was not created"))
    }

    fn failed(&self, error: &zbus::Error) -> AdapterError {
        if is_transport_failure(error) {
            SessionBus::forget(&self.connection);
        }
        classify_call(error)
    }

    fn forget_on_timeout(&self, error: AdapterError) -> AdapterError {
        if error.code == ErrorCode::Timeout {
            SessionBus::forget(&self.connection);
        }
        error
    }

    fn call_session(&self, member: &'static str, deadline: Deadline) -> Result<(), AdapterError> {
        let path = self.session_path()?;
        within(deadline, async {
            call_session_method(&self.connection, self.service(), path, member, &())
                .await
                .map_err(|error| self.session_failed(&error))
        })
        .map_err(|error| self.forget_on_timeout(error))
    }

    /// A session object the service no longer knows received nothing, so the
    /// caller may open a fresh session and send again.
    fn session_failed(&self, error: &zbus::Error) -> AdapterError {
        if !is_unknown_session(error) {
            return self.failed(error);
        }
        classify_call(error)
            .with_details(json!({ "physical_delivery_started": false }))
            .with_disposition(DeliverySemantics::not_delivered())
    }

    fn stop_now(&mut self) {
        if let Ok(recovery) = Deadline::detached_after(STOP_BUDGET_MS) {
            let _ = self.stop(recovery);
        }
    }
}

impl RemoteDesktop {
    fn create(&mut self, deadline: Deadline) -> Result<(), AdapterError> {
        let path = within(deadline, async {
            let reply = self
                .connection
                .call_method(
                    Some(self.service()),
                    PATH,
                    Some(SERVICE),
                    "CreateSession",
                    &(),
                )
                .await
                .map_err(|error| self.failed(&error))?;
            reply
                .body()
                .deserialize::<OwnedObjectPath>()
                .map_err(|error| classify_call(&error))
        })
        .map_err(|error| self.forget_on_timeout(error))
        .map_err(creation_failure)?;
        self.session = Some(path);
        Ok(())
    }

    fn start(&mut self, deadline: Deadline) -> Result<(), AdapterError> {
        self.call_session("Start", deadline)?;
        self.started = true;
        Ok(())
    }

    fn stop(&mut self, deadline: Deadline) -> Result<(), AdapterError> {
        let stopped = self.call_session("Stop", deadline);
        self.session = None;
        self.started = false;
        self.stream = None;
        if stopped.is_err() {
            SessionBus::forget(&self.connection);
        }
        stopped
    }

    /// The scope a held record names for the service owner `connect` read and
    /// verified, with no session needed.
    pub(crate) fn scope(&self) -> Result<HeldScope, AdapterError> {
        let (owner, pid) = self
            .owner
            .as_ref()
            .ok_or_else(|| AdapterError::internal("The input service owner was not read"))?;
        let peer = process_facts::peer_instance(*pid)
            .ok_or_else(|| unrecorded("the compositor process cannot be identified"))?;
        Ok(HeldScope {
            transport: TRANSPORT.to_owned(),
            endpoint: format!("{}:{owner}", self.connection.server_guid()),
            peer,
            seat: SEAT.to_owned(),
        })
    }

    fn notify<B: zbus::export::serde::Serialize + DynamicType>(
        &self,
        member: &'static str,
        body: &B,
        clears_stale: bool,
        deadline: Deadline,
    ) -> Result<Emitted, AdapterError> {
        let path = self.session_path()?;
        within(deadline, async {
            match call_session_method(&self.connection, self.service(), path, member, body).await {
                Ok(()) => Ok(Emitted::Sent),
                Err(error) if clears_stale && is_invalid_key_event(&error) => {
                    Ok(Emitted::AlreadyClear)
                }
                Err(error) => Err(self.session_failed(&error)),
            }
        })
        .map_err(|error| self.forget_on_timeout(error))
    }

    fn emit_edge(&self, edge: &Edge, deadline: Deadline) -> Result<Emitted, AdapterError> {
        match edge {
            Edge::Key { keysym, down } => {
                self.notify("NotifyKeyboardKeysym", &(*keysym, *down), !*down, deadline)
            }
            Edge::Button { code, down } => {
                let code = i32::try_from(*code).map_err(|_| {
                    AdapterError::internal("The pointer button code is out of range")
                })?;
                self.notify("NotifyPointerButton", &(code, *down), false, deadline)
            }
            Edge::MotionAbsolute { output, x, y } => {
                let stream = self
                    .stream
                    .as_ref()
                    .filter(|(linked, _)| linked == output)
                    .map(|(_, path)| path.as_str())
                    .ok_or_else(|| AdapterError::internal("No screen-cast stream is linked"))?;
                self.notify(
                    "NotifyPointerMotionAbsolute",
                    &(stream, *x, *y),
                    false,
                    deadline,
                )
            }
            Edge::MotionRelative { dx, dy } => {
                self.notify("NotifyPointerMotionRelative", &(*dx, *dy), false, deadline)
            }
            Edge::Axis { .. } => Err(AdapterError::not_supported("pointer_axis")),
            Edge::Frame | Edge::Sync => Ok(Emitted::Sent),
        }
    }
}

impl WaylandSink for RemoteDesktop {
    fn open(&mut self, need: &SinkNeed, deadline: Deadline) -> Result<HeldScope, AdapterError> {
        if !self.started {
            self.create(deadline)?;
            let linked = match &need.pointer_output {
                Some(output) => self.attach_stream(output, deadline),
                None => Ok(()),
            };
            if let Err(error) = linked.and_then(|()| self.start(deadline)) {
                self.stop_now();
                return Err(error);
            }
        }
        let scope = self.scope();
        if scope.is_err() {
            self.stop_now();
        }
        scope
    }

    fn emit(&mut self, batch: &[Edge], deadline: Deadline) -> Result<Emitted, AdapterError> {
        let mut sent = false;
        let mut cleared = false;
        for edge in batch {
            match self.emit_edge(edge, deadline)? {
                Emitted::Sent => sent = true,
                Emitted::AlreadyClear => cleared = true,
            }
        }
        Ok(if cleared && !sent {
            Emitted::AlreadyClear
        } else {
            Emitted::Sent
        })
    }

    fn finish(&mut self, keep: bool, deadline: Deadline) -> Result<(), AdapterError> {
        if keep && self.started {
            return Ok(());
        }
        self.stop(deadline)
    }
}

#[path = "remote_desktop_stream.rs"]
mod screen_cast;

fn is_unknown_session(error: &zbus::Error) -> bool {
    matches!(
        error,
        zbus::Error::MethodError(name, _, _)
            if matches!(name.as_str(), UNKNOWN_OBJECT | UNKNOWN_METHOD | UNKNOWN_INTERFACE)
    )
}

fn is_invalid_key_event(error: &zbus::Error) -> bool {
    matches!(
        error,
        zbus::Error::MethodError(name, Some(description), _)
            if name.as_str() == FAILED && description.contains(INVALID_KEY_EVENT)
    )
}
