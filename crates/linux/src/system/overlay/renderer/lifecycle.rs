//! The renderer's life as one pure transition function. The client, the
//! process entry and the serving loop each ask [`step`] what to do, so the
//! machine is the code's decision and not a description of it.
//!
//! Properties, each checked over every (state, event) pair in
//! `lifecycle_tests.rs`:
//!
//! - P1: a renderer that loses the lock never serves and never draws.
//! - P2: every transition out of `Drawing` that is not a redraw destroys the
//!   renderer's windows.
//! - P3: from any state, a client meeting refusals spawns at most once.

/// Where one renderer, or the client reaching for it, stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ServeState {
    Absent,
    Stopped,
    Starting,
    Ready,
    Drawing,
    Exiting,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ServeEvent {
    /// Client: the renderer refused the connection, or hung up on it.
    Refused,
    /// Renderer: it holds the exclusive lock.
    LockWon,
    /// Renderer: another renderer holds the lock.
    LockLost,
    /// Renderer: a control left cursor windows on the server.
    Drew,
    /// Renderer: no cursor window is left.
    Cleared,
    /// Renderer: nothing was drawn for the idle limit.
    Idle,
    /// Renderer: the X connection failed.
    DisplayLost,
    /// Renderer: the endpoint is closed and the lock is about to go.
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ServeEffect {
    Spawn,
    Serve,
    DestroyWindows,
    CloseEndpoint,
    Exit,
    KeepWaiting,
}

use ServeEffect::{CloseEndpoint, DestroyWindows, Exit, KeepWaiting, Serve, Spawn};
use ServeEvent::{Cleared, Closed, DisplayLost, Drew, Idle, LockLost, LockWon, Refused};
use ServeState::{Absent, Drawing, Exiting, Ready, Starting, Stopped};

/// The next state and the effects for `event` in `state`. A client starts in
/// `Absent`, knowing of no renderer, and only ever meets `Refused`; a
/// renderer only the other events.
pub(crate) fn step(state: ServeState, event: ServeEvent) -> (ServeState, Vec<ServeEffect>) {
    match (state, event) {
        (Absent | Stopped, Refused) => (Starting, vec![Spawn]),
        (Starting, Refused) => (Starting, vec![KeepWaiting]),
        (Starting, LockWon) => (Ready, vec![Serve]),
        (Starting, LockLost) => (Stopped, vec![Exit]),
        (Ready | Drawing, Drew) => (Drawing, vec![]),
        (Drawing, Cleared) => (Ready, vec![DestroyWindows]),
        (Ready, Idle) => (Exiting, vec![CloseEndpoint]),
        (Ready, DisplayLost) => (Exiting, vec![CloseEndpoint]),
        (Drawing, DisplayLost) => (Exiting, vec![DestroyWindows, CloseEndpoint]),
        (Exiting, Closed) => (Stopped, vec![Exit]),
        _ => (state, vec![]),
    }
}

#[cfg(test)]
#[path = "lifecycle_tests.rs"]
mod tests;
