//! What a detached consent helper leaves for the commands that follow it: a
//! pending record while its portal request waits for a person, and the result
//! of the last request that ended without a stored grant.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use agent_desktop_core::{Deadline, PermissionState};

use crate::system::display::session_services::{Facts, ServiceFact};
use crate::system::process::{identity::Identity, liveness, process_facts};

const PENDING: &str = "consent-pending";
const RESULT: &str = "consent-result";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConsentResult {
    NotPersisted,
    Refused,
    Unanswered,
}

impl ConsentResult {
    fn name(self) -> &'static str {
        match self {
            Self::NotPersisted => "not_persisted",
            Self::Refused => "refused",
            Self::Unanswered => "unanswered",
        }
    }

    fn of(name: &str) -> Option<Self> {
        [Self::NotPersisted, Self::Refused, Self::Unanswered]
            .into_iter()
            .find(|result| result.name() == name.trim())
    }

    fn explanation(self) -> &'static str {
        match self {
            Self::NotPersisted => {
                "the last request was granted but no restore token was kept: keep 'remember' on in the dialog"
            }
            Self::Refused => "the last request was refused in the dialog",
            Self::Unanswered => "the last request ended with no answer",
        }
    }
}

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        })
}

pub(crate) fn write_pending(dir: &Path, pid: u32, until_ms: u64) -> std::io::Result<()> {
    let instance = process_facts::peer_instance(pid).unwrap_or_default();
    super::grant_token::write_named(
        dir,
        PENDING,
        format!("{pid} {until_ms} {instance}").as_bytes(),
    )
}

/// Whether a helper that was started for a request still waits: it is alive,
/// it is the process the record named, and its bound has not passed.
pub(crate) fn pending_alive(dir: &Path, now: u64) -> bool {
    let Ok(text) = std::fs::read_to_string(dir.join(PENDING)) else {
        return false;
    };
    let mut fields = text.split_whitespace();
    let (Some(pid), Some(until)) = (
        fields.next().and_then(|field| field.parse::<u32>().ok()),
        fields.next().and_then(|field| field.parse::<u64>().ok()),
    ) else {
        return false;
    };
    let instance = fields.next().unwrap_or_default();
    until > now
        && !instance.is_empty()
        && matches!(liveness::identity(pid, instance), Identity::Same)
}

/// Clears the pending record only when it belongs to `pid`, so one request
/// never clears another process's pending bound.
pub(crate) fn clear_pending(dir: &Path, pid: u32) {
    let path = dir.join(PENDING);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    let owner = text
        .split_whitespace()
        .next()
        .and_then(|field| field.parse::<u32>().ok());
    if owner == Some(pid) {
        let _ = std::fs::remove_file(path);
    }
}

/// A pending record for a portal request this process waits on, cleared when
/// the request ends so input is allowed again. A record already there is
/// restored, so one request never clears another request's pending bound.
pub(crate) struct PendingConsent {
    dir: PathBuf,
    previous: Option<String>,
    written: String,
}

impl PendingConsent {
    /// Records this process as waiting until `deadline`, when the session has
    /// a token directory.
    pub(crate) fn start(deadline: Deadline) -> Option<Self> {
        Self::start_in(
            crate::system::permissions::grant_token::token_dir()?,
            deadline,
        )
    }

    pub(super) fn start_in(dir: PathBuf, deadline: Deadline) -> Option<Self> {
        let previous = std::fs::read_to_string(dir.join(PENDING)).ok();
        let until = now_ms().saturating_add(deadline.remaining_ms());
        write_pending(&dir, std::process::id(), until).ok()?;
        let written = std::fs::read_to_string(dir.join(PENDING)).ok()?;
        Some(Self {
            dir,
            previous,
            written,
        })
    }
}

impl Drop for PendingConsent {
    fn drop(&mut self) {
        let current = std::fs::read_to_string(self.dir.join(PENDING)).ok();
        if current.as_deref() != Some(self.written.as_str()) {
            return;
        }
        match &self.previous {
            Some(previous) => {
                let _ = std::fs::write(self.dir.join(PENDING), previous);
            }
            None => clear_pending(&self.dir, std::process::id()),
        }
    }
}

pub(crate) fn write_result(dir: &Path, result: ConsentResult) -> std::io::Result<()> {
    super::grant_token::write_named(dir, RESULT, result.name().as_bytes())
}

pub(crate) fn clear_result(dir: &Path) {
    let _ = std::fs::remove_file(dir.join(RESULT));
}

pub(crate) fn read_result(dir: &Path) -> Option<ConsentResult> {
    ConsentResult::of(&std::fs::read_to_string(dir.join(RESULT)).ok()?)
}

/// What `permissions` says about the portal grant. It matters only where no
/// compositor service carries the input.
pub(crate) fn automation_state(
    facts: &Facts,
    pending: bool,
    last: Option<ConsentResult>,
) -> PermissionState {
    match crate::system::display::session_route::portal_requirement(facts) {
        ServiceFact::Absent => return PermissionState::NotRequired,
        ServiceFact::Unread => return PermissionState::Unknown,
        ServiceFact::Present => {}
    }
    match (facts.portal_grant, pending) {
        (ServiceFact::Present, _) => PermissionState::Granted,
        (_, true) => PermissionState::Denied {
            suggestion: "Consent requested: answer the desktop's dialog, then run 'agent-desktop permissions'".to_owned(),
        },
        (ServiceFact::Unread, false) => PermissionState::Unknown,
        (ServiceFact::Absent, false) => PermissionState::Denied {
            suggestion: match last {
                Some(result) => format!(
                    "Run 'agent-desktop permissions --request' and answer the dialog; {}",
                    result.explanation()
                ),
                None => "Run 'agent-desktop permissions --request' and answer the dialog".to_owned(),
            },
        },
    }
}

#[cfg(test)]
#[path = "consent_record_tests.rs"]
mod tests;
