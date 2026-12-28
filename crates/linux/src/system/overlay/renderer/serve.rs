//! The renderer's loop. It accepts one control per connection, plays it on
//! the stage and answers once the server has the result on screen. Between
//! controls it sleeps until the next session check, the idle limit or the
//! display going away. A peer running the binary that replaced this one is
//! refused and retires this renderer, so the new binary takes the lock.
use std::io;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use agent_desktop_core::AdapterError;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use serde_json::{Value, json};

use super::endpoint::{
    Endpoint, HOLD_CAP, Request, own_executable, own_executable_replaced, parse_request,
    peer_is_trusted, read_line, write_line,
};
use super::lifecycle::{ServeEffect, ServeEvent, ServeState, step};
use super::stage::Stage;
use super::watch::{SessionWatch, classify, read_manifest};
use crate::system::overlay::cursor_overlay::error;

const WATCH_EVERY: Duration = Duration::from_millis(1500);
/// How long the renderer stays with no cursor to draw before it exits.
pub(crate) const IDLE_EXIT: Duration = Duration::from_secs(30);
const CONNECTION_TIMEOUT: Duration = Duration::from_secs(2);
pub(crate) const REFUSED_PEER: &str =
    "the renderer only serves the agent-desktop binary of the user that runs it";

/// The renderer's answer to one control: `{"ok": true}`, or `ok: false`
/// with a `message`.
pub(crate) fn reply(outcome: Result<(), String>) -> Value {
    match outcome {
        Ok(()) => json!({"ok": true}),
        Err(message) => json!({"ok": false, "message": message}),
    }
}

/// The answer to a peer of the binary that replaced this renderer: still
/// refused, and told that the renderer is retiring so the caller respawns.
fn retired_reply() -> Value {
    json!({"ok": false, "message": REFUSED_PEER, "retired": true})
}

/// The two instants the serving loop measures from: when it last read the
/// sessions and since when it has drawn nothing.
#[derive(Debug, Clone, Copy)]
struct Timers {
    watched_at: Instant,
    idle_since: Instant,
}

impl Timers {
    fn started() -> Self {
        let now = Instant::now();
        Self {
            watched_at: now,
            idle_since: now,
        }
    }
}

/// How long the loop may sleep: until the next session check, the idle limit
/// or the end of a hold, whichever is first.
pub(crate) fn poll_timeout(
    now: Instant,
    next_watch: Instant,
    hold_until: Option<Instant>,
) -> Duration {
    let mut timeout = next_watch.saturating_duration_since(now).min(IDLE_EXIT);
    if let Some(until) = hold_until {
        timeout = timeout.min(until.saturating_duration_since(now));
    }
    timeout
}

pub(crate) struct Server {
    stage: Stage,
    listener: UnixListener,
    endpoint: Endpoint,
    state: ServeState,
    watch: SessionWatch,
    timers: Timers,
    own_exe: Option<(PathBuf, (u64, u64))>,
}

impl Server {
    pub(crate) fn new(stage: Stage, listener: UnixListener, endpoint: Endpoint) -> Self {
        Self {
            stage,
            listener,
            endpoint,
            state: ServeState::Ready,
            watch: SessionWatch::default(),
            timers: Timers::started(),
            own_exe: own_executable(),
        }
    }

    /// Serves until idle or until the display goes away. The windows are
    /// gone and the socket removed before this returns, so the caller
    /// releases the lock on a renderer that no longer accepts.
    pub(crate) fn run(mut self) -> Result<(), AdapterError> {
        let served = self.serve();
        if !self.apply(ServeEvent::Closed).contains(&ServeEffect::Exit) {
            return Err(error("The renderer closed without reaching its exit"));
        }
        served
    }

    fn apply(&mut self, event: ServeEvent) -> Vec<ServeEffect> {
        let (next, effects) = step(self.state, event);
        self.state = next;
        if effects.contains(&ServeEffect::DestroyWindows) {
            let _ = self.stage.remove(None);
        }
        if effects.contains(&ServeEffect::CloseEndpoint) {
            let _ = std::fs::remove_file(&self.endpoint.socket);
        }
        effects
    }

    fn serve(&mut self) -> Result<(), AdapterError> {
        loop {
            let now = Instant::now();
            if self.stage.expire(now).unwrap_or(false) {
                self.settle();
            }
            self.watch_sessions(now);
            if self.stage.is_empty() {
                if now.saturating_duration_since(self.timers.idle_since) >= IDLE_EXIT
                    && self
                        .apply(ServeEvent::Idle)
                        .contains(&ServeEffect::CloseEndpoint)
                {
                    return Ok(());
                }
            } else {
                self.timers.idle_since = now;
            }
            if self.stage.display_lost() {
                self.apply(ServeEvent::DisplayLost);
                return Err(error("The display closed the renderer's link"));
            }
            let readable = match self.wait(now) {
                Ok(readable) => readable,
                Err(fault) => {
                    self.apply(ServeEvent::DisplayLost);
                    return Err(error(fault));
                }
            };
            if readable {
                while let Ok((stream, _)) = self.listener.accept() {
                    if self.accept(&stream).unwrap_or(false) {
                        self.apply(ServeEvent::DisplayLost);
                        return Ok(());
                    }
                }
            }
        }
    }

    fn wait(&self, now: Instant) -> io::Result<bool> {
        let next = self.timers.watched_at + WATCH_EVERY;
        let timeout = poll_timeout(now, next, self.stage.hold_until());
        let mut fds = [
            PollFd::new(&self.listener, PollFlags::IN),
            PollFd::from_borrowed_fd(self.stage.link(), PollFlags::IN),
        ];
        let timeout = Timespec::try_from(timeout).map_err(io::Error::other)?;
        match poll(&mut fds, Some(&timeout)) {
            Ok(_) => Ok(fds[0].revents().contains(PollFlags::IN)),
            Err(rustix::io::Errno::INTR) => Ok(false),
            Err(errno) => Err(errno.into()),
        }
    }

    fn watch_sessions(&mut self, now: Instant) {
        if now.saturating_duration_since(self.timers.watched_at) < WATCH_EVERY {
            return;
        }
        self.timers.watched_at = now;
        for session in self.stage.sessions() {
            if self
                .watch
                .observe(&session, classify(read_manifest(&session)))
            {
                let _ = self.stage.remove(Some(&session));
            }
        }
        self.watch.keep_only(&self.stage.sessions());
        self.settle();
    }

    fn settle(&mut self) {
        let event = if self.stage.is_empty() {
            ServeEvent::Cleared
        } else {
            ServeEvent::Drew
        };
        self.apply(event);
    }

    /// Whether the binary this renderer runs from was replaced on disk, which
    /// is the one reason to stop serving: the new binary is waiting for the
    /// lock and every later request is for it.
    fn executable_replaced(&self) -> bool {
        let Some((path, id)) = &self.own_exe else {
            return false;
        };
        own_executable_replaced(Some(path.as_path()), Some(*id))
    }

    fn serve_request(&mut self, request: Request) -> Result<(), String> {
        match request {
            Request::Draw(control) => control.validate().and_then(|()| self.stage.apply(&control)),
            Request::Hold { bound } => self.stage.hold(bound.min(HOLD_CAP), Instant::now()),
            Request::Release => self.stage.release(),
        }
        .map_err(|fault| fault.message)
    }

    /// Answers one connection. `Ok(true)` asks the loop to retire: the peer
    /// belongs to the binary that replaced this renderer, and it was just
    /// told to respawn.
    fn accept(&mut self, stream: &UnixStream) -> io::Result<bool> {
        stream.set_nonblocking(false)?;
        stream.set_write_timeout(Some(CONNECTION_TIMEOUT))?;
        if !peer_is_trusted(stream) {
            if self.executable_replaced() {
                write_line(stream, &retired_reply())?;
                return Ok(true);
            }
            return write_line(stream, &reply(Err(REFUSED_PEER.to_owned()))).map(|()| false);
        }
        let outcome = read_line(stream, CONNECTION_TIMEOUT)
            .map_err(|fault| fault.to_string())
            .and_then(parse_request)
            .and_then(|request| self.serve_request(request));
        self.settle();
        write_line(stream, &reply(outcome)).map(|()| false)
    }
}

#[cfg(test)]
#[path = "serve_hold_tests.rs"]
mod hold_tests;
