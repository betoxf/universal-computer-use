//! The session this server acts in: pinned at startup, adopted from its own `session start`, or none.

use serde_json::Value;
use std::process::{Command, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::catalog::Tool;

/// Where the server's session comes from. `Pinned` is chosen by the operator with `--session` or
/// `AGENT_DESKTOP_SESSION` and never changes; `Adopted` is the id of the last `session start` this server ran.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Binding {
    Pinned,
    Unbound,
    Adopted(String),
}

/// A successful `session start` or `session end` the server ran, with the id its envelope reported.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Event<'a> {
    Started(&'a str),
    Ended(&'a str),
}

/// The only transition, with the session it asks the server to end. A pinned server ignores every event. A
/// start adopts its id; the session it replaces is returned so the server does not leave it running. An end,
/// or a refusal naming an ended session, releases the adopted id when it is that id.
pub(crate) fn next(binding: Binding, event: Event<'_>) -> (Binding, Option<String>) {
    match (binding, event) {
        (Binding::Pinned, _) => (Binding::Pinned, None),
        (Binding::Adopted(old), Event::Started(id)) if old != id => {
            (Binding::Adopted(id.to_owned()), Some(old))
        }
        (_, Event::Started(id)) => (Binding::Adopted(id.to_owned()), None),
        (Binding::Adopted(bound), Event::Ended(id)) if bound == id => (Binding::Unbound, None),
        (binding, Event::Ended(_)) => (binding, None),
    }
}

/// The server's binding, shared by every call thread.
pub(crate) struct BoundSession(Mutex<Binding>);

impl BoundSession {
    /// `pinned` is true when the server was started with a session of its own, by flag or environment.
    pub(crate) fn new(pinned: bool) -> Self {
        Self(Mutex::new(match pinned {
            true => Binding::Pinned,
            false => Binding::Unbound,
        }))
    }

    /// The global flags a call runs with: the server's own, then `--session` when it holds an adopted id. The
    /// `session start`, `list` and `gc` tools name their targets themselves and never take it, so a dead
    /// binding cannot block them.
    pub(crate) fn globals(&self, tool: &Tool, base: &[String]) -> Vec<String> {
        let mut globals = base.to_vec();
        let names_own_target = tool.path.first().is_some_and(|head| head == "session")
            && tool.path != ["session", "end"];
        if let (false, Binding::Adopted(id)) = (names_own_target, &*self.lock()) {
            globals.push(format!("--session={id}"));
        }
        globals
    }

    /// Feeds the transition from a finished call's envelope and returns the session a new start replaced, which the
    /// caller ends with `end_session`. A failed call changes nothing, except a refusal that names an ended session, which releases it.
    pub(crate) fn observe(&self, tool: &Tool, envelope: &Value) -> Option<String> {
        let event = if envelope["ok"] == Value::Bool(true) {
            let id = envelope["data"]["session_id"].as_str()?;
            if tool.path == ["session", "start"] {
                Event::Started(id)
            } else if tool.path == ["session", "end"] {
                Event::Ended(id)
            } else {
                return None;
            }
        } else if envelope["error"]["details"]["kind"] == "session_ended" {
            let id = envelope["error"]["details"]["session_id"].as_str()?;
            Event::Ended(id)
        } else {
            return None;
        };
        let mut binding = self.lock();
        let (updated, replaced) = next(std::mem::replace(&mut *binding, Binding::Unbound), event);
        *binding = updated;
        replaced
    }

    /// Ends the adopted session, so its cursor overlay renderer stops with the server instead of outliving it.
    pub(crate) fn end_on_shutdown(&self) {
        if let Binding::Adopted(id) = &*self.lock() {
            end_session(id);
        }
    }

    fn lock(&self) -> MutexGuard<'_, Binding> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub(crate) fn end_session(id: &str) {
    let ended = std::env::current_exe().and_then(|exe| {
        Command::new(exe)
            .args(["session", "end", id])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
    });
    if !ended.is_ok_and(|status| status.success()) {
        crate::diagnostic::note(format_args!(
            "agent-desktop mcp: could not end session {id}"
        ));
    }
}

#[cfg(test)]
#[path = "bound_session_tests.rs"]
mod tests;
