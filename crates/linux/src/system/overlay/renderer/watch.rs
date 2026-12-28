//! Whether the sessions the renderer draws for are still live. A session can
//! end without a `disable` reaching the renderer: a crashed agent, a
//! `session gc`, an operator who stops. Its cursors then go by themselves.
//!
//! The manifest is read directly rather than through core's reader, which
//! turns an unreadable or half-written file into the same answer as a
//! deleted session. A missing manifest, a recorded end or a disabled overlay
//! ends the session after two readings in a row; an unreadable one ends it
//! after [`UNREADABLE_LIMIT`], so an overlay never outlives its session for
//! good.
use std::collections::HashMap;
use std::io::{self, Read};

use serde_json::Value;

const MAX_MANIFEST_BYTES: u64 = 64 * 1024;
const FINISHED_LIMIT: u8 = 2;
/// Consecutive unreadable manifests that count as a finished session.
pub(crate) const UNREADABLE_LIMIT: u8 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionReading {
    Live,
    Finished,
    Unreadable,
}

pub(crate) fn classify(raw: io::Result<Vec<u8>>) -> SessionReading {
    let body = match raw {
        Ok(body) => body,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return SessionReading::Finished,
        Err(_) => return SessionReading::Unreadable,
    };
    let Ok(value) = serde_json::from_slice::<Value>(&body) else {
        return SessionReading::Unreadable;
    };
    if value.get("ended_at").is_some_and(|ended| !ended.is_null()) {
        return SessionReading::Finished;
    }
    match value
        .get("cursor_overlay")
        .map(|overlay| overlay.get("enabled").and_then(Value::as_bool))
    {
        Some(Some(true)) => SessionReading::Live,
        Some(None) => SessionReading::Unreadable,
        _ => SessionReading::Finished,
    }
}

/// The manifest of `session`, read within a size limit.
pub(crate) fn read_manifest(session: &str) -> io::Result<Vec<u8>> {
    let directory = agent_desktop_core::session::session_dir(session)
        .map_err(|error| io::Error::other(error.to_string()))?;
    let file =
        std::fs::File::open(directory.join(agent_desktop_core::session::SESSION_MANIFEST_FILE))?;
    let mut body = Vec::new();
    file.take(MAX_MANIFEST_BYTES + 1).read_to_end(&mut body)?;
    if body.len() as u64 > MAX_MANIFEST_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the session manifest exceeds the size limit",
        ));
    }
    Ok(body)
}

/// Counts each session's consecutive readings that were not live.
#[derive(Debug, Default)]
pub(crate) struct SessionWatch {
    not_live: HashMap<String, u8>,
}

impl SessionWatch {
    /// Records `reading` for `session` and answers whether the session is
    /// now over. A live reading starts the count again.
    pub(crate) fn observe(&mut self, session: &str, reading: SessionReading) -> bool {
        let limit = match reading {
            SessionReading::Live => {
                self.not_live.remove(session);
                return false;
            }
            SessionReading::Finished => FINISHED_LIMIT,
            SessionReading::Unreadable => UNREADABLE_LIMIT,
        };
        let count = self.not_live.entry(session.to_owned()).or_default();
        *count = count.saturating_add(1);
        *count >= limit
    }

    pub(crate) fn keep_only(&mut self, sessions: &[String]) {
        self.not_live
            .retain(|session, _| sessions.contains(session));
    }
}

#[cfg(test)]
#[path = "watch_tests.rs"]
mod tests;
