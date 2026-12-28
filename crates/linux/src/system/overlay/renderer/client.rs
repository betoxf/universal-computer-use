//! The CLI side of the renderer: it sends one control to the renderer of the
//! display, starting the renderer first when none runs, and respawns it once
//! when the one it met was exiting or belonged to a binary that has been
//! replaced on disk.
use std::io;
use std::os::unix::net::UnixStream;
use std::process::{Child, ExitStatus};
use std::time::Duration;

use agent_desktop_core::{AdapterError, CursorOverlayControl, Deadline, ErrorCode};
use serde_json::Value;

use super::endpoint::{
    Endpoint, HOLD_CAP, draw_request, hold_request, read_line, release_request, write_line,
};
use super::lifecycle::{ServeEffect, ServeEvent, ServeState, step};
use super::process;
use crate::input::clipboard::owner::owner_spawn::reap_when_done;

const FIRST_PAUSE: Duration = Duration::from_millis(5);
const LONGEST_PAUSE: Duration = Duration::from_millis(50);

enum Attempt {
    Answered(Value),
    Refused,
}

fn connection_error(fault: impl std::fmt::Display) -> AdapterError {
    AdapterError::new(
        ErrorCode::ActionFailed,
        "The X11 cursor renderer did not answer",
    )
    .with_platform_detail(fault.to_string())
}

/// Whether `control` may start a renderer: only one that draws. A control
/// that removes, hides, shows or follows has nothing to do without one.
pub(crate) fn may_start(control: &CursorOverlayControl) -> bool {
    !(control.is_disable() || control.is_transient() || control.is_caret_follow())
}

fn hung_up(kind: io::ErrorKind) -> bool {
    matches!(
        kind,
        io::ErrorKind::NotFound
            | io::ErrorKind::ConnectionRefused
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::BrokenPipe
            | io::ErrorKind::UnexpectedEof
    )
}

fn retired(reply: &Value) -> bool {
    reply["retired"].as_bool() == Some(true)
}

fn answered(reply: &Value) -> Result<(), AdapterError> {
    match reply["ok"].as_bool() {
        Some(true) => Ok(()),
        _ => Err(AdapterError::new(
            ErrorCode::ActionFailed,
            reply["message"]
                .as_str()
                .unwrap_or("The X11 cursor renderer refused the control"),
        )),
    }
}

fn attempt(
    endpoint: &Endpoint,
    control: &CursorOverlayControl,
    deadline: Deadline,
) -> Result<Attempt, AdapterError> {
    exchange(
        endpoint,
        &draw_request(control).map_err(connection_error)?,
        deadline,
    )
}

fn exchange(
    endpoint: &Endpoint,
    request: &Value,
    deadline: Deadline,
) -> Result<Attempt, AdapterError> {
    let stream = match UnixStream::connect(&endpoint.socket) {
        Ok(stream) => stream,
        Err(fault) if hung_up(fault.kind()) => return Ok(Attempt::Refused),
        Err(fault) => return Err(connection_error(fault)),
    };
    let remaining = deadline.remaining().max(Duration::from_millis(1));
    stream
        .set_write_timeout(Some(remaining))
        .map_err(connection_error)?;
    match write_line(&stream, request).and_then(|()| read_line(&stream, remaining)) {
        Ok(reply) => Ok(Attempt::Answered(reply)),
        Err(fault) if hung_up(fault.kind()) => Ok(Attempt::Refused),
        Err(fault)
            if matches!(
                fault.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
            ) =>
        {
            Err(AdapterError::timeout(
                "The X11 cursor renderer did not answer in time",
            ))
        }
        Err(fault) => Err(connection_error(fault)),
    }
}

/// The renderer this update started, if any. A still-running child is handed
/// to the background reaper however the update ends, and one that exited
/// early fails the update instead of spending the deadline on a renderer
/// that will never serve.
#[derive(Default)]
struct Started {
    child: Option<Child>,
}

impl Started {
    fn track(&mut self, child: Child) {
        self.hand_to_reaper();
        self.child = Some(child);
    }

    fn exited(&mut self) -> Option<ExitStatus> {
        let status = self
            .child
            .as_mut()
            .and_then(|child| child.try_wait().ok().flatten());
        if status.is_some() {
            self.child = None;
        }
        status
    }

    fn hand_to_reaper(&mut self) {
        if let Some(child) = self.child.take() {
            let _ = reap_when_done(child);
        }
    }
}

impl Drop for Started {
    fn drop(&mut self) {
        self.hand_to_reaper();
    }
}

/// Asks the renderer of `display`, when one runs, to unmap every overlay
/// window until the capture releases it or `bound` passes, capped at
/// `HOLD_CAP`; the renderer maps them again by itself at the bound. `true`
/// when a renderer answered, so its windows are held; `false` when none runs,
/// which leaves nothing of this renderer to hold.
pub(crate) fn hold_for_capture(
    display: &str,
    bound: Duration,
    deadline: Deadline,
) -> Result<bool, AdapterError> {
    let endpoint = Endpoint::for_current(display)?;
    match exchange(&endpoint, &hold_request(bound.min(HOLD_CAP)), deadline)? {
        Attempt::Answered(reply) => answered(&reply).map(|()| true),
        Attempt::Refused => Ok(false),
    }
}

/// Ends the hold a capture took. A renderer that is gone or does not answer
/// has nothing held any more: it ends its own hold at the bound.
pub(crate) fn release_capture(display: &str, deadline: Deadline) {
    if let Ok(endpoint) = Endpoint::for_current(display) {
        let _ = exchange(&endpoint, &release_request(), deadline);
    }
}

/// Plays `control` on the renderer for `display`. Capture holds the same
/// lock, so a screenshot never sees a cursor drawn while it conceals them.
pub(crate) fn update(
    display: &str,
    control: &CursorOverlayControl,
    deadline: Deadline,
) -> Result<(), AdapterError> {
    if control
        .style()
        .is_some_and(|style| !style.images().is_empty())
    {
        return Err(AdapterError::not_supported("custom cursor images on X11"));
    }
    let endpoint = Endpoint::for_current(display)?;
    let _exclusive =
        crate::system::overlay::cursor_overlay::exclusive(deadline, "cursor overlay update")?;
    let mut started = Started::default();
    let mut state = ServeState::Absent;
    let mut pause = FIRST_PAUSE;
    let finished = || {
        if control.is_disable() {
            crate::system::overlay::cursor_overlay::remove_retained(display, control.session_id())
        } else {
            Ok(())
        }
    };
    loop {
        match attempt(&endpoint, control, deadline)? {
            Attempt::Answered(reply) if reply["ok"].as_bool() == Some(true) => {
                return finished();
            }
            Attempt::Answered(reply) if retired(&reply) => state = ServeState::Absent,
            Attempt::Answered(reply) => return answered(&reply),
            Attempt::Refused => {}
        }
        if !may_start(control) {
            return finished();
        }
        let (next, effects) = step(state, ServeEvent::Refused);
        state = next;
        if effects.contains(&ServeEffect::Spawn) {
            let Some(child) = process::start(display)? else {
                return Err(AdapterError::not_supported(
                    "the X11 cursor overlay needs the agent-desktop binary to start its renderer",
                ));
            };
            started.track(child);
        }
        if let Some(status) = started.exited() {
            return Err(connection_error(format!(
                "renderer exited before serving ({status})"
            )));
        }
        if deadline.is_expired() {
            return Err(AdapterError::timeout(
                "The X11 cursor renderer did not start in time",
            ));
        }
        std::thread::sleep(pause.min(deadline.remaining()));
        pause = (pause * 2).min(LONGEST_PAUSE);
    }
}

#[cfg(test)]
#[path = "client_tests.rs"]
mod tests;
