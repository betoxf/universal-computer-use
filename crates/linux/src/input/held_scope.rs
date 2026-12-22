use std::ffi::OsString;
use std::path::{Path, PathBuf};

use agent_desktop_core::{AdapterError, DeliverySemantics, ErrorCode};
use serde_json::{Value, json};

use crate::system::app::app_names::runtime_subdir_in;

const JOURNAL_DIR: &str = "agent-desktop-input";

/// The keys and buttons an input call holds down right now.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct HeldInput {
    pub(crate) keys: Vec<u8>,
    pub(crate) buttons: Vec<u8>,
}

/// What a held record is about: the transport, the endpoint on it, the peer
/// that owned the endpoint when the record was written (a pid cannot prove a
/// restart across processes, so this is the owner's process instance), and
/// the seat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HeldScope {
    pub(crate) transport: String,
    pub(crate) endpoint: String,
    pub(crate) peer: String,
    pub(crate) seat: String,
}

impl HeldScope {
    pub(crate) fn x11(display: &str, peer: &str) -> Self {
        Self {
            transport: "x11".to_owned(),
            endpoint: display.to_owned(),
            peer: peer.to_owned(),
            seat: "core".to_owned(),
        }
    }

    pub(super) fn to_json(&self) -> Value {
        json!({
            "transport": self.transport,
            "endpoint": self.endpoint,
            "peer": self.peer,
            "seat": self.seat,
        })
    }

    pub(super) fn from_json(value: &Value) -> Option<Self> {
        let field = |name: &str| value[name].as_str().map(str::to_owned);
        Some(Self {
            transport: field("transport")?,
            endpoint: field("endpoint")?,
            peer: field("peer")?,
            seat: field("seat")?,
        })
    }

    pub(super) fn same_endpoint(&self, other: &Self) -> bool {
        self.transport == other.transport && self.endpoint == other.endpoint
    }

    /// Whether the endpoint of a record no longer exists on this machine, so
    /// nothing is left to release and the record is only forgotten. Only an X11
    /// display on a unix socket can be proved gone.
    pub(super) fn endpoint_gone(&self) -> bool {
        if self.transport != "x11" {
            return false;
        }
        x11_socket_path(&self.endpoint).is_some_and(|path| !path.exists())
    }
}

/// The unix socket a local X11 display name listens on.
pub(crate) fn x11_socket_path(display: &str) -> Option<PathBuf> {
    let (host, rest) = display.split_once(':')?;
    if !host.is_empty() && host != "unix" {
        return None;
    }
    let number = rest.split('.').next()?;
    number.parse::<u32>().ok()?;
    Some(PathBuf::from(format!("/tmp/.X11-unix/X{number}")))
}

/// The refusal of an input call that cannot leave a record of what it holds:
/// without one, a killed call leaves keys down that nothing can release.
pub(crate) fn unrecorded(reason: &str) -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionFailed,
        format!("Input cannot be sent because held input cannot be recorded: {reason}"),
    )
    .with_suggestion(
        "Run the command in a session whose XDG_RUNTIME_DIR is private to this user (owned by it, mode 0700) and that has a local display, then retry",
    )
    .with_details(json!({
        "cause": "held_input_unrecorded",
        "physical_delivery_started": false,
    }))
    .with_disposition(DeliverySemantics::not_delivered())
}

/// The refusal of an input call that released what a dead call held and
/// could not remove that call's record. The release itself is reported on the
/// same error; the next call releases the record again.
pub(crate) fn record_not_removed(reason: &str) -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionFailed,
        format!(
            "The held-input record of a dead call could not be removed after its release, so no input was sent: {reason}"
        ),
    )
    .with_suggestion(
        "Make the agent-desktop-input directory under XDG_RUNTIME_DIR writable by this user, then retry",
    )
    .with_details(json!({
        "cause": "held_input_record_not_removed",
        "physical_delivery_started": false,
    }))
    .with_disposition(DeliverySemantics::not_delivered())
}

/// The refusal of an input call whose session has no runtime directory that
/// only this user can enter, so no record of held input can be trusted.
pub(crate) fn no_private_runtime() -> AdapterError {
    unrecorded(
        "the session has no private runtime directory: XDG_RUNTIME_DIR must name a directory, not a symlink, that this user owns with mode 0700",
    )
}

/// The directory of held records under the runtime directory `named`, or
/// `None` when it is unset or not private to this user: a record another
/// user could plant or replace there would be released on this user's
/// display.
pub(crate) fn runtime_root_in(named: Option<OsString>) -> Option<PathBuf> {
    runtime_subdir_in(named, JOURNAL_DIR)
}

/// The directory of held records of this session, or `None` when the session
/// has no runtime directory that only this user can enter.
pub(crate) fn runtime_root() -> Option<PathBuf> {
    runtime_root_in(std::env::var_os("XDG_RUNTIME_DIR"))
}

/// Whether a held-input record could be written, from facts read before any
/// write: the runtime directory, this process's instance, and on X11 a
/// display on a local socket, whose server alone can be proved.
pub(crate) fn recordable_with(
    root: Option<&Path>,
    instance: Option<&str>,
    x11_display: Option<&str>,
) -> Result<(), AdapterError> {
    if root.is_none() {
        return Err(no_private_runtime());
    }
    if instance.is_none_or(str::is_empty) {
        return Err(unrecorded("the input process identity could not be read"));
    }
    if x11_display.is_some_and(|display| x11_socket_path(display).is_none()) {
        return Err(unrecorded(
            "the display is not a local socket, so its server has no proof of identity",
        ));
    }
    Ok(())
}

/// Refuses input that could not leave a held-input record, from what this
/// process reads without touching the display.
pub(crate) fn require_recordable(x11_display: Option<&str>) -> Result<(), AdapterError> {
    let instance = crate::system::process::proc_stat::read_stat(std::process::id())
        .ok()
        .flatten()
        .map(|stat| crate::system::process::process_facts::instance_token(stat.start_time));
    recordable_with(runtime_root().as_deref(), instance.as_deref(), x11_display)
}

#[cfg(test)]
#[path = "held_scope_tests.rs"]
mod tests;
