//! The detached process that holds the portal consent request while a person
//! answers the dialog. `permissions --request` starts it and returns at once;
//! it stores the restore token on success and always leaves a result.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use agent_desktop_core::{AdapterError, Deadline, ErrorCode};

use super::consent_record::{
    ConsentResult, clear_pending, clear_result, now_ms, pending_alive, write_pending, write_result,
};
use super::grant_token::{read_in, token_dir, write_in};
use crate::input::clipboard::owner::owner_entry::{BUILD_IDENTITY_ENV, build_identity};
use crate::input::clipboard::owner::owner_locate::locate_helper;
use crate::input::clipboard::owner::owner_spawn::reap_when_done;
use crate::input::wayland::eis_session::{EisConnection, EisSession};
use crate::input::wayland::eis_transport::EisWire;
use crate::input::wayland::eis_wire::BusPortal;
use crate::system::display::session_services::{Facts, ServiceFact};

pub(crate) const MARKER_ENV: &str = "AGENT_DESKTOP_PORTAL_CONSENT";
const BOUND: Duration = Duration::from_secs(120);
const RESERVE: Duration = Duration::from_secs(2);
const STARTED_WITHIN: Duration = Duration::from_millis(1_500);
const INHERITED: [&str; 4] = [
    "XDG_RUNTIME_DIR",
    "DBUS_SESSION_BUS_ADDRESS",
    "HOME",
    "AGENT_DESKTOP_HOME",
];

/// How a consent request ended.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Granted,
    Ended(ConsentResult),
    Failed(ErrorCode),
}

pub(crate) fn outcome_of(error: &AdapterError) -> Outcome {
    let kind = error
        .details
        .as_ref()
        .and_then(|details| details["kind"].as_str());
    match (kind, error.code.clone()) {
        (Some("remote_desktop_refused"), _) => Outcome::Ended(ConsentResult::Refused),
        (Some("portal_consent_unanswered"), _) | (_, ErrorCode::Timeout) => {
            Outcome::Ended(ConsentResult::Unanswered)
        }
        (_, code) => Outcome::Failed(code),
    }
}

/// Runs one consent request on `wire` and records how it ended in `dir`.
pub(crate) fn consent<W: EisConnection>(
    wire: W,
    dir: &Path,
    consent: Deadline,
    deadline: Deadline,
) -> Outcome {
    clear_result(dir);
    let until = now_ms() + u64::try_from(BOUND.as_millis()).unwrap_or(u64::MAX);
    let _ = write_pending(dir, std::process::id(), until);
    let outcome = match EisSession::request(wire, consent, deadline) {
        Ok((_session, token)) if save_issued(Some(dir), token.as_deref()) => Outcome::Granted,
        Ok(_) => Outcome::Ended(ConsentResult::NotPersisted),
        Err(error) => outcome_of(&error),
    };
    if let Outcome::Ended(result) = &outcome {
        let _ = write_result(dir, *result);
    }
    clear_pending(dir, std::process::id());
    outcome
}

fn build_marker_ok() -> bool {
    std::env::var(BUILD_IDENTITY_ENV).is_ok_and(|build| build == build_identity())
}

/// The helper's own `main`, reached through the helper binary.
pub fn run_from_env() -> i32 {
    let (Some(dir), true) = (token_dir(), build_marker_ok()) else {
        return 2;
    };
    let _ = rustix::process::setsid();
    let Ok(deadline) = Deadline::detached_after(u64::try_from(BOUND.as_millis()).unwrap_or(0))
    else {
        return 1;
    };
    let Ok(portal) = BusPortal::connect(deadline) else {
        let _ = write_result(&dir, ConsentResult::Unanswered);
        return 1;
    };
    let outcome = consent(
        EisWire::new(portal),
        &dir,
        deadline.reserving(RESERVE),
        deadline,
    );
    i32::from(outcome != Outcome::Granted)
}

/// The result of a request while the dialog waits, in the shape the macOS
/// Automation prompt gives.
pub(crate) fn pending_error() -> AdapterError {
    AdapterError::new(
        ErrorCode::PermDenied,
        "The desktop portal consent dialog is waiting for an answer",
    )
    .with_suggestion("Answer the consent dialog, then run `agent-desktop permissions`")
    .with_details(serde_json::json!({
        "kind": "automation_permission_pending",
        "reason": "AUTOMATION_PERMISSION_PENDING",
        "target": "desktop portal RemoteDesktop",
        "prompt_budget_ms": u64::try_from(BOUND.as_millis()).unwrap_or(u64::MAX),
        "prompted": true,
    }))
}

/// `permissions --request`: nothing to do where a compositor service carries
/// the input or the grant exists; otherwise one helper holds the dialog and
/// every request until the answer returns the pending result.
pub(crate) fn request_with(
    facts: &Facts,
    dir: Option<&Path>,
    start: impl FnOnce(&Path) -> Result<(), AdapterError>,
) -> Result<(), AdapterError> {
    if crate::system::display::session_route::portal_requirement(facts) != ServiceFact::Present
        || facts.portal_grant == ServiceFact::Present
    {
        return Ok(());
    }
    let dir = dir.ok_or_else(|| refusal("The portal grant has no private directory to live in"))?;
    if !pending_alive(dir, now_ms()) {
        start(dir)?;
    }
    Err(pending_error())
}

fn refusal(message: &str) -> AdapterError {
    AdapterError::new(ErrorCode::ActionFailed, message.to_owned())
}

/// Starts the helper and waits briefly for its pending record, so a command
/// that returns has a request that is really waiting.
pub(crate) fn start(dir: &Path) -> Result<(), AdapterError> {
    let helper = locate_helper()?;
    let mut command = Command::new(helper);
    command.env_clear();
    for name in INHERITED {
        if let Ok(value) = std::env::var(name) {
            command.env(name, value);
        }
    }
    crate::system::display::session_capabilities::SessionCapabilities::inherit_wayland(
        &mut command,
    );
    command
        .env(MARKER_ENV, "1")
        .env(BUILD_IDENTITY_ENV, build_identity())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let child = command
        .spawn()
        .map_err(|error| refusal(&format!("The consent helper could not start: {error}")))?;
    reap_when_done(child)
        .map_err(|error| refusal(&format!("The consent helper could not be watched: {error}")))?;
    let started = std::time::Instant::now();
    while started.elapsed() < STARTED_WITHIN {
        if pending_alive(dir, now_ms()) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    Err(refusal(
        "The consent helper did not report that it is waiting for an answer",
    ))
}

/// Whether the issued token is now stored in `dir`.
pub(crate) fn save_issued(dir: Option<&Path>, token: Option<&str>) -> bool {
    match (dir, token) {
        (Some(dir), Some(token)) => {
            read_in(dir).as_deref() == Some(token) || write_in(dir, token).is_ok()
        }
        _ => false,
    }
}

#[cfg(test)]
#[path = "consent_helper_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "grant_request_tests.rs"]
mod request_tests;
