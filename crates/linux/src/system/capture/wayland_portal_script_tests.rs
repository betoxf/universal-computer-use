//! A scripted `org.freedesktop.portal.Desktop` on the private session bus of
//! an accessibility seam: the real portal's `Screenshot` call, its `Request`
//! object and its `Response` signal, with the answer the test chooses.

use std::collections::HashMap;
use std::time::Duration;

use zbus::connection::Builder;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};
use zbus::{Connection, fdo, message::Header};

use super::{PORTAL_SERVICE, request_path};

const DESKTOP_PATH: &str = "/org/freedesktop/portal/desktop";
const RESPONSE_DELAY: Duration = Duration::from_millis(30);

#[derive(Clone)]
pub(crate) enum Answer {
    Respond { code: u32, uri: Option<String> },
    Silent,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Handle {
    Own,
    Other,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Close {
    Replies,
    Never,
    NoRequest,
}

#[derive(Clone)]
pub(crate) struct Script {
    pub(crate) answer: Answer,
    pub(crate) handle: Handle,
    pub(crate) close: Close,
    pub(crate) fail_call: bool,
    pub(crate) early: bool,
}

impl Script {
    pub(crate) fn answering(code: u32, uri: Option<String>) -> Self {
        Self {
            answer: Answer::Respond { code, uri },
            handle: Handle::Own,
            close: Close::Replies,
            fail_call: false,
            early: false,
        }
    }

    pub(crate) fn silent(close: Close) -> Self {
        Self {
            answer: Answer::Silent,
            handle: Handle::Own,
            close,
            fail_call: false,
            early: false,
        }
    }
}

async fn emit(connection: &Connection, path: &str, code: u32, uri: Option<&str>) {
    let mut results: HashMap<&str, Value<'_>> = HashMap::new();
    if let Some(uri) = uri {
        results.insert("uri", Value::from(uri));
    }
    if let Ok(path) = ObjectPath::try_from(path)
        && let Ok(emitter) = SignalEmitter::new(connection, path)
    {
        let _ = emitter
            .emit(
                "org.freedesktop.portal.Request",
                "Response",
                &(code, results),
            )
            .await;
    }
}

struct Request {
    close: Close,
}

#[zbus::interface(name = "org.freedesktop.portal.Request")]
impl Request {
    async fn close(&self) {
        if self.close == Close::Never {
            std::future::pending::<()>().await;
        }
    }
}

struct Screenshot {
    script: Script,
}

#[zbus::interface(name = "org.freedesktop.portal.Screenshot")]
impl Screenshot {
    async fn screenshot(
        &self,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] connection: &Connection,
        _parent: String,
        options: HashMap<String, OwnedValue>,
    ) -> fdo::Result<OwnedObjectPath> {
        if self.script.fail_call {
            return Err(fdo::Error::Failed("scripted failure".into()));
        }
        let token = options
            .get("handle_token")
            .and_then(|value| String::try_from(value.clone()).ok())
            .unwrap_or_default();
        let sender = header
            .sender()
            .map(|name| name.to_string())
            .unwrap_or_default();
        let reply = match self.script.handle {
            Handle::Own => request_path(&sender, &token),
            Handle::Other => request_path(&sender, "another"),
        };
        if self.script.close != Close::NoRequest {
            connection
                .object_server()
                .at(
                    reply.as_str(),
                    Request {
                        close: self.script.close,
                    },
                )
                .await?;
        }
        if let Answer::Respond { code, uri } = self.script.answer.clone() {
            if self.script.early {
                emit(connection, &reply, code, uri.as_deref()).await;
            } else {
                let connection = connection.clone();
                let path = reply.clone();
                connection
                    .clone()
                    .executor()
                    .spawn(
                        async move {
                            async_io::Timer::after(RESPONSE_DELAY).await;
                            emit(&connection, &path, code, uri.as_deref()).await;
                        },
                        "scripted portal response",
                    )
                    .detach();
            }
        }
        OwnedObjectPath::try_from(reply).map_err(|error| fdo::Error::Failed(error.to_string()))
    }
}

/// Keeps the scripted portal alive for the life of the value.
pub(crate) struct ScriptedPortal {
    _connection: Connection,
}

impl ScriptedPortal {
    pub(crate) fn serve(session_address: &str, script: Script) -> Self {
        let connection = zbus::block_on(
            Builder::address(session_address)
                .expect("the session address parses")
                .name(PORTAL_SERVICE)
                .expect("the portal name is valid")
                .serve_at(DESKTOP_PATH, Screenshot { script })
                .expect("the screenshot interface registers")
                .build(),
        )
        .expect("the scripted portal serves the session bus");
        Self {
            _connection: connection,
        }
    }
}
