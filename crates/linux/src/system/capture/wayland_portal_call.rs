use std::collections::HashMap;
use std::time::{Duration, Instant};

use agent_desktop_core::{AdapterError, Deadline, DeliverySemantics, ErrorCode};
use futures_util::StreamExt;
use futures_util::future::Either;
use zbus::zvariant::{OwnedValue, Value};
use zbus::{Connection, Proxy};

use crate::system::bus::bus_deadline::within;
use crate::system::bus::session_bus::SessionBus;

pub(crate) const PORTAL_SERVICE: &str = "org.freedesktop.portal.Desktop";
const DESKTOP_PATH: &str = "/org/freedesktop/portal/desktop";
const SCREENSHOT: &str = "org.freedesktop.portal.Screenshot";
const CLOSE_GRACE_MS: u64 = 1_000;
const REQUEST: &str = "org.freedesktop.portal.Request";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PortalAnswer {
    Granted { uri: Option<String> },
    Refused { code: u32 },
}

/// Whether a local stop of a request was confirmed. `Close` itself returns
/// only when the portal's dialog ends, so a reply or a `Response` inside the
/// bound is the proof; without one a late Allow can still write a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cancellation {
    Closed,
    Unconfirmed,
}

/// One screenshot request on the desktop session bus: the subscription to its
/// `Response` signal exists before the call that creates it, so a response
/// that comes first is kept.
struct PortalRequest {
    connection: Connection,
    path: String,
    stream: zbus::proxy::SignalStream<'static>,
}

pub(crate) fn request_path(unique_name: &str, token: &str) -> String {
    let sender = unique_name.trim_start_matches(':').replace('.', "_");
    format!("/org/freedesktop/portal/desktop/request/{sender}/{token}")
}

/// How long a request must have waited before the portal's response 2 is read
/// as the portal giving up on an unanswered dialog. The portal's own limit on a
/// dialog is the 25 s of a D-Bus call (measured: response 2 at 25.03 s); an
/// earlier response 2 means the portal refused the request at once.
pub(crate) const PORTAL_PATIENCE: Duration = Duration::from_secs(20);

fn refused(code: u32, waited: Duration) -> AdapterError {
    if code == 1 {
        return AdapterError::new(
            ErrorCode::PermDenied,
            "The desktop portal did not allow the screenshot (response 1)",
        )
        .with_suggestion(
            "A person chose Deny or closed the dialog. Allow screenshots in the dialog the desktop shows; if a Deny was remembered, reset it in the desktop's privacy settings first",
        );
    }
    if waited >= PORTAL_PATIENCE {
        return timed_out(AdapterError::timeout(
            "The desktop portal stopped waiting for an answer to its screenshot dialog",
        ));
    }
    AdapterError::new(
        ErrorCode::PermDenied,
        format!("The desktop portal ended the screenshot request without a result (response {code})"),
    )
    .with_suggestion(
        "The portal shows one screenshot dialog at a time, so a dialog left open by an earlier call is the usual cause: answer it or wait up to 25 seconds for the portal to close it, then retry. Other causes: a person chose Deny, or the portal backend failed (check that xdg-desktop-portal and its backend for this desktop run)",
    )
}

fn timed_out(error: AdapterError) -> AdapterError {
    error
        .with_suggestion(
            "A person must answer or dismiss the desktop's screenshot consent dialog. It may still be open; wait until it closes before requesting another screenshot. Do not retry automatically",
        )
        .with_details(serde_json::json!({
            "kind": "portal_consent_timeout",
            "retryable": false,
            "dialog_may_be_open": true,
        }))
        .with_disposition(DeliverySemantics::uncertain())
}

fn after_cancel(error: AdapterError, cancellation: Cancellation) -> AdapterError {
    if cancellation == Cancellation::Closed {
        return error;
    }
    let mut details = error
        .details
        .clone()
        .unwrap_or_else(|| serde_json::json!({}));
    details["dialog_may_be_open"] = serde_json::json!(true);
    details["cancellation"] = serde_json::json!("unconfirmed");
    details["retryable"] = serde_json::json!(false);
    error
        .with_details(details)
        .with_disposition(DeliverySemantics::uncertain())
}

fn no_uri() -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionFailed,
        "The desktop portal allowed the screenshot but named no file",
    )
}

fn other_handle(handle: &str) -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionFailed,
        "The desktop portal answered on a request this call did not subscribe to",
    )
    .with_platform_detail(handle)
}

fn portal_error(error: &zbus::Error) -> AdapterError {
    let missing = matches!(
        error,
        zbus::Error::MethodError(name, _, _)
            if name.as_str() == "org.freedesktop.DBus.Error.ServiceUnknown"
                || name.as_str() == "org.freedesktop.DBus.Error.NameHasNoOwner"
    );
    if missing {
        return AdapterError::new(
            ErrorCode::PlatformNotSupported,
            "The desktop portal service is not running in this session",
        )
        .with_suggestion("Install and start xdg-desktop-portal and its backend for this desktop");
    }
    AdapterError::new(ErrorCode::ActionFailed, "The desktop portal call failed")
        .with_platform_detail(error.to_string())
}

fn close_grace() -> Result<Deadline, AdapterError> {
    Deadline::detached_after(CLOSE_GRACE_MS)
}

impl PortalRequest {
    fn subscribe(
        connection: Connection,
        path: String,
        deadline: Deadline,
    ) -> Result<Self, AdapterError> {
        let stream = within(deadline, async {
            let proxy = Proxy::new(&connection, PORTAL_SERVICE, path.clone(), REQUEST)
                .await
                .map_err(|error| portal_error(&error))?;
            proxy
                .receive_signal("Response")
                .await
                .map_err(|error| portal_error(&error))
        })?;
        Ok(Self {
            connection,
            path,
            stream,
        })
    }

    fn call_screenshot(&self, token: &str, deadline: Deadline) -> Result<String, AdapterError> {
        within(deadline, async {
            let proxy = Proxy::new(&self.connection, PORTAL_SERVICE, DESKTOP_PATH, SCREENSHOT)
                .await
                .map_err(|error| portal_error(&error))?;
            let mut options: HashMap<&str, Value<'_>> = HashMap::new();
            options.insert("handle_token", Value::from(token));
            options.insert("interactive", Value::from(false));
            let reply = proxy
                .call_method("Screenshot", &("", options))
                .await
                .map_err(|error| portal_error(&error))?;
            let handle: zbus::zvariant::OwnedObjectPath = reply
                .body()
                .deserialize()
                .map_err(|error| portal_error(&error))?;
            Ok(handle.to_string())
        })
    }

    fn close(&mut self) -> Cancellation {
        let Ok(grace) = close_grace() else {
            return Cancellation::Unconfirmed;
        };
        let connection = self.connection.clone();
        let path = self.path.clone();
        let stream = &mut self.stream;
        within(grace, async {
            let proxy = Proxy::new(&connection, PORTAL_SERVICE, path, REQUEST)
                .await
                .map_err(|error| portal_error(&error))?;
            let close = proxy.call_method("Close", &());
            let response = stream.next();
            futures_util::pin_mut!(close, response);
            Ok(match futures_util::future::select(close, response).await {
                Either::Left((Ok(_) | Err(zbus::Error::MethodError(..)), _))
                | Either::Right((Some(_), _)) => Cancellation::Closed,
                _ => Cancellation::Unconfirmed,
            })
        })
        .unwrap_or(Cancellation::Unconfirmed)
    }

    /// Closes the request the portal named instead of the one this call
    /// subscribed to. No `Response` of it is watched, so only a reply to
    /// `Close` confirms the dialog ended.
    fn close_handle(&self, handle: &str) -> Cancellation {
        let Ok(grace) = close_grace() else {
            return Cancellation::Unconfirmed;
        };
        let replied = within(grace, async {
            let proxy = Proxy::new(&self.connection, PORTAL_SERVICE, handle, REQUEST)
                .await
                .map_err(|error| portal_error(&error))?;
            proxy
                .call_method("Close", &())
                .await
                .map_err(|error| portal_error(&error))
        });
        if replied.is_ok() {
            Cancellation::Closed
        } else {
            Cancellation::Unconfirmed
        }
    }

    fn wait(&mut self, deadline: Deadline) -> Result<PortalAnswer, AdapterError> {
        within(deadline, async {
            let message = self.stream.next().await.ok_or_else(|| {
                AdapterError::new(
                    ErrorCode::ActionFailed,
                    "The portal request ended with no answer",
                )
            })?;
            let (code, results): (u32, HashMap<String, OwnedValue>) = message
                .body()
                .deserialize()
                .map_err(|error| portal_error(&error))?;
            let uri = results
                .get("uri")
                .and_then(|value| String::try_from(value.clone()).ok());
            Ok(if code == 0 {
                PortalAnswer::Granted { uri }
            } else {
                PortalAnswer::Refused { code }
            })
        })
    }
}

/// Subscribes to the request's response, then calls `Screenshot`, then waits.
/// The order is the point: the signal can arrive before the call returns.
pub(crate) fn screenshot_uri(token: &str, deadline: Deadline) -> Result<String, AdapterError> {
    let started = Instant::now();
    let connection = SessionBus::get(deadline)?;
    let unique = connection
        .unique_name()
        .map(|name| name.to_string())
        .unwrap_or_default();
    let path = request_path(&unique, token);
    let mut request = PortalRequest::subscribe(connection, path.clone(), deadline)?;
    let handle = match request.call_screenshot(token, deadline) {
        Ok(handle) => handle,
        Err(error) => {
            let cancellation = request.close();
            return Err(after_cancel(
                if error.code == ErrorCode::Timeout {
                    timed_out(error)
                } else {
                    error
                },
                cancellation,
            ));
        }
    };
    if handle != path {
        return Err(after_cancel(
            other_handle(&handle),
            request.close_handle(&handle),
        ));
    }
    match request.wait(deadline) {
        Ok(PortalAnswer::Granted { uri: Some(uri) }) => Ok(uri),
        Ok(PortalAnswer::Granted { uri: None }) => Err(no_uri()),
        Ok(PortalAnswer::Refused { code }) => Err(refused(code, started.elapsed())),
        Err(error) if error.code == ErrorCode::Timeout => {
            Err(after_cancel(timed_out(error), request.close()))
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
#[path = "wayland_portal_call_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "wayland_portal_script_tests.rs"]
pub(crate) mod script;
