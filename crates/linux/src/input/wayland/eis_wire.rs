use std::collections::HashMap;
use std::os::fd::OwnedFd;
use std::time::SystemTime;

use agent_desktop_core::{AdapterError, Deadline, DeliverySemantics, ErrorCode};
use futures_util::StreamExt;
use zbus::zvariant::{DynamicType, ObjectPath, OwnedObjectPath, OwnedValue, Value};
use zbus::{Connection, Proxy};

use super::eis::{Selection, StartAnswer, no_grant};
use super::eis_session::EisSession;
use super::eis_transport::EisWire;
use crate::system::bus::session_bus::SessionBus;
use crate::system::capture::wayland_portal_call::{PORTAL_SERVICE, request_path};
use crate::system::display::session_services::ServiceFact;
use crate::system::permissions::grant_token::{read_in, token_dir, write_in};
use crate::system::within;

const DESKTOP_PATH: &str = "/org/freedesktop/portal/desktop";
const BUS_DAEMON: &str = "org.freedesktop.DBus";
const BUS_PATH: &str = "/org/freedesktop/DBus";
const REMOTE_DESKTOP: &str = "org.freedesktop.portal.RemoteDesktop";
const REQUEST: &str = "org.freedesktop.portal.Request";
const SESSION: &str = "org.freedesktop.portal.Session";
const STORE_SERVICE: &str = "org.freedesktop.impl.portal.PermissionStore";
const STORE_PATH: &str = "/org/freedesktop/impl/portal/PermissionStore";
const STORE_TABLE: &str = "remote-desktop";
#[path = "eis_store.rs"]
mod store;

const NOT_FOUND: &str = "org.freedesktop.portal.Error.NotFound";
const PERSIST_UNTIL_REVOKED: u32 = 2;
const CLOSE_GRACE_MS: u64 = 1_000;

type Options<'a> = HashMap<&'a str, Value<'a>>;

pub(crate) struct BusPortal {
    connection: Connection,
    session: Option<String>,
    owner: Option<String>,
    counter: u32,
}

struct Response {
    code: u32,
    results: HashMap<String, OwnedValue>,
}

fn bus_error(what: &str, error: &zbus::Error) -> AdapterError {
    let missing = matches!(
        error,
        zbus::Error::MethodError(name, _, _)
            if name.as_str() == "org.freedesktop.DBus.Error.ServiceUnknown"
                || name.as_str() == "org.freedesktop.DBus.Error.NameHasNoOwner"
    );
    let code = if missing {
        ErrorCode::PlatformNotSupported
    } else {
        ErrorCode::ActionFailed
    };
    AdapterError::new(code, format!("The desktop portal call failed: {what}"))
        .with_platform_detail(error.to_string())
        .with_disposition(DeliverySemantics::not_delivered())
}

impl BusPortal {
    pub(crate) fn connect(deadline: Deadline) -> Result<Self, AdapterError> {
        Ok(Self::over(SessionBus::get(deadline)?))
    }

    pub(crate) fn over(connection: Connection) -> Self {
        Self {
            connection,
            session: None,
            owner: None,
            counter: 0,
        }
    }

    /// Pins the unique bus name of the portal's owner for the whole session.
    fn pin_owner(&mut self, deadline: Deadline) -> Result<String, AdapterError> {
        if let Some(owner) = &self.owner {
            return Ok(owner.clone());
        }
        let owner = within(deadline, async {
            store::resolve_service_owner(&self.connection, PORTAL_SERVICE, "GetNameOwner").await
        })?;
        Ok(self.owner.insert(owner).clone())
    }

    /// The pinned owner, or a refusal that no portal call may precede.
    fn require_owner(&self, what: &str) -> Result<&str, AdapterError> {
        let refused = || {
            let reason = format!("The portal {what} call has no pinned session owner");
            AdapterError::new(ErrorCode::ActionFailed, reason)
                .with_disposition(DeliverySemantics::not_delivered())
        };
        self.owner.as_deref().ok_or_else(refused)
    }

    fn token(&mut self, kind: &str) -> String {
        self.counter += 1;
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_nanos());
        format!("ad{kind}{}x{nanos}x{}", std::process::id(), self.counter)
    }

    fn session_path(&self) -> Result<ObjectPath<'_>, AdapterError> {
        let path = self
            .session
            .as_deref()
            .ok_or_else(|| AdapterError::internal("The RemoteDesktop session was not created"))?;
        ObjectPath::try_from(path)
            .map_err(|_| AdapterError::internal("The portal returned a bad session path"))
    }

    fn close_request(&self, owner: &str, path: &str) {
        let Ok(grace) = Deadline::detached_after(CLOSE_GRACE_MS) else {
            return;
        };
        let _ = within(grace, async {
            let proxy = Proxy::new(&self.connection, owner, path.to_owned(), REQUEST)
                .await
                .map_err(|error| bus_error("request", &error))?;
            let _ = proxy.call_method("Close", &()).await;
            Ok(())
        });
    }

    /// Subscribes to the request's `Response`, makes the call, then waits for
    /// the answer until `wait`. A wait that runs out closes the request and
    /// returns `None`, so the portal drops its dialog.
    fn exchange<B: zbus::export::serde::Serialize + DynamicType>(
        &self,
        member: &'static str,
        token: &str,
        body: &B,
        deadline: Deadline,
        wait: Deadline,
    ) -> Result<Option<Response>, AdapterError> {
        let owner = self.require_owner(member)?;
        let unique = self
            .connection
            .unique_name()
            .map(ToString::to_string)
            .unwrap_or_default();
        let path = request_path(&unique, token);
        let mut stream = within(deadline, async {
            let proxy = Proxy::new(&self.connection, owner, path.clone(), REQUEST)
                .await
                .map_err(|error| bus_error(member, &error))?;
            proxy
                .receive_signal("Response")
                .await
                .map_err(|error| bus_error(member, &error))
        })?;
        let handle = within(deadline, async {
            let proxy = Proxy::new(&self.connection, owner, DESKTOP_PATH, REMOTE_DESKTOP)
                .await
                .map_err(|error| bus_error(member, &error))?;
            let reply = proxy
                .call_method(member, body)
                .await
                .map_err(|error| bus_error(member, &error))?;
            let handle: OwnedObjectPath = reply
                .body()
                .deserialize()
                .map_err(|error| bus_error(member, &error))?;
            Ok(handle.to_string())
        })?;
        if handle != path {
            self.close_request(owner, &handle);
            return Err(AdapterError::new(
                ErrorCode::ActionFailed,
                "The desktop portal answered on a request this call did not subscribe to",
            ));
        }
        let answered = within(wait, async {
            let message = stream.next().await.ok_or_else(|| {
                AdapterError::new(ErrorCode::ActionFailed, "The portal request ended")
            })?;
            let (code, results): (u32, HashMap<String, OwnedValue>) = message
                .body()
                .deserialize()
                .map_err(|error| bus_error(member, &error))?;
            Ok(Response { code, results })
        });
        match answered {
            Ok(response) => Ok(Some(response)),
            Err(error) if error.code == ErrorCode::Timeout => {
                self.close_request(owner, &path);
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    fn answered<B: zbus::export::serde::Serialize + DynamicType>(
        &self,
        member: &'static str,
        token: &str,
        body: &B,
        deadline: Deadline,
    ) -> Result<Response, AdapterError> {
        match self.exchange(member, token, body, deadline, deadline)? {
            Some(response) if response.code == 0 => Ok(response),
            Some(response) => Err(AdapterError::new(
                ErrorCode::PermDenied,
                format!(
                    "The desktop portal refused {member} (response {})",
                    response.code
                ),
            )
            .with_disposition(DeliverySemantics::not_delivered())),
            None => Err(deadline.timeout_error()),
        }
    }
}

impl BusPortal {
    pub(crate) fn create_session(&mut self, deadline: Deadline) -> Result<(), AdapterError> {
        self.pin_owner(deadline)?;
        let (handle, session) = (self.token("r"), self.token("s"));
        let mut options = Options::new();
        options.insert("handle_token", handle.as_str().into());
        options.insert("session_handle_token", session.as_str().into());
        let response = self.answered("CreateSession", &handle, &(options,), deadline)?;
        let path = response
            .results
            .get("session_handle")
            .and_then(|value| String::try_from(value.clone()).ok())
            .ok_or_else(|| AdapterError::internal("The portal named no session"))?;
        self.session = Some(path);
        Ok(())
    }

    pub(crate) fn select_devices(
        &mut self,
        selection: &Selection,
        deadline: Deadline,
    ) -> Result<(), AdapterError> {
        self.require_owner("SelectDevices")?;
        let handle = self.token("r");
        let mut options = Options::new();
        options.insert("handle_token", handle.as_str().into());
        options.insert("types", selection.types.into());
        options.insert("persist_mode", PERSIST_UNTIL_REVOKED.into());
        if let Some(token) = &selection.restore_token {
            options.insert("restore_token", token.as_str().into());
        }
        let session = self.session_path()?.to_owned();
        self.answered("SelectDevices", &handle, &(session, options), deadline)
            .map(|_| ())
    }

    pub(crate) fn start(&mut self, deadline: Deadline) -> Result<StartAnswer, AdapterError> {
        self.require_owner("Start")?;
        let handle = self.token("r");
        let mut options = Options::new();
        options.insert("handle_token", handle.as_str().into());
        let session = self.session_path()?.to_owned();
        let body = (session, "", options);
        let Some(response) = self.exchange("Start", &handle, &body, deadline, deadline)? else {
            return Ok(StartAnswer::Unanswered);
        };
        if response.code != 0 {
            return Ok(StartAnswer::Refused {
                code: response.code,
            });
        }
        let devices = response
            .results
            .get("devices")
            .and_then(|value| u32::try_from(value.clone()).ok())
            .unwrap_or(0);
        let restore_token = response
            .results
            .get("restore_token")
            .and_then(|value| String::try_from(value.clone()).ok());
        Ok(StartAnswer::Granted {
            devices,
            restore_token,
        })
    }

    pub(crate) fn connect_to_eis(&mut self, deadline: Deadline) -> Result<OwnedFd, AdapterError> {
        let owner = self.require_owner("ConnectToEIS")?.to_owned();
        let session = self.session_path()?.to_owned();
        within(deadline, async {
            let proxy = Proxy::new(
                &self.connection,
                owner.as_str(),
                DESKTOP_PATH,
                REMOTE_DESKTOP,
            )
            .await
            .map_err(|error| bus_error("ConnectToEIS", &error))?;
            let reply = proxy
                .call_method("ConnectToEIS", &(session, Options::new()))
                .await
                .map_err(|error| bus_error("ConnectToEIS", &error))?;
            let fd: zbus::zvariant::OwnedFd = reply
                .body()
                .deserialize()
                .map_err(|error| bus_error("ConnectToEIS", &error))?;
            Ok(OwnedFd::from(fd))
        })
    }

    /// Closes the portal session and says whether the portal answered: only an
    /// answered Close proves that the keys and buttons it held were released.
    pub(crate) fn close_session(&mut self) -> Result<(), AdapterError> {
        let (Some(path), Some(owner)) = (self.session.take(), self.owner.take()) else {
            return Ok(());
        };
        let grace = Deadline::detached_after(CLOSE_GRACE_MS)?;
        within(grace, async {
            let proxy = Proxy::new(&self.connection, owner.as_str(), path, SESSION)
                .await
                .map_err(|error| bus_error("Close", &error))?;
            proxy
                .call_method("Close", &())
                .await
                .map(|_| ())
                .map_err(|error| bus_error("Close", &error))
        })
    }

    pub(crate) fn store_holds(
        &self,
        token: &str,
        deadline: Deadline,
    ) -> Result<bool, AdapterError> {
        store::holds(&self.connection, token, deadline)
    }
}

/// The stored restore token, or a refusal that no portal call precedes: a
/// session with no runtime directory has no place to keep one.
pub(crate) fn stored_token(dir: Option<&std::path::Path>) -> Result<String, AdapterError> {
    dir.and_then(read_in)
        .ok_or_else(|| no_grant("no stored restore token"))
}

/// Whether the portal permission store holds the grant of the stored token.
/// This is the only evidence that a restore starts without a dialog, and it
/// names no backend: a backend with no entry in the store is `Absent`.
pub(crate) fn grant_fact(deadline: Deadline) -> ServiceFact {
    let Ok(stored) = stored_token(token_dir().as_deref()) else {
        return ServiceFact::Absent;
    };
    let Ok(portal) = BusPortal::connect(deadline) else {
        return ServiceFact::Unread;
    };
    match portal.store_holds(&stored, deadline) {
        Ok(true) => ServiceFact::Present,
        Ok(false) => ServiceFact::Absent,
        Err(_) => ServiceFact::Unread,
    }
}

/// Starts a session from the restore token the last approved request stored.
/// It refuses before the portal sees any request unless that token is proven.
pub(crate) fn restore_stored(deadline: Deadline) -> Result<EisSession, AdapterError> {
    let dir = token_dir();
    let stored = stored_token(dir.as_deref())?;
    let portal = BusPortal::connect(deadline)?;
    let (session, issued) =
        EisSession::restore(EisWire::new(portal), Some(stored.as_str()), deadline)?;
    if let (Some(dir), Some(issued)) = (dir.as_deref(), issued)
        && stored != issued
    {
        let _ = write_in(dir, &issued);
    }
    Ok(session)
}
