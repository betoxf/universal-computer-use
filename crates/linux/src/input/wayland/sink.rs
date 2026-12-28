//! The one seam between the Wayland delivery driver and a compositor input
//! service. A sink sends the edges of a batch and reports; it never journals,
//! gates or sleeps. `edge_send::drive` is its only caller.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use agent_desktop_core::{AdapterError, Deadline};

use crate::input::held_scope::HeldScope;

const IDLE: Duration = Duration::from_secs(5);
const STOP_BUDGET_MS: u64 = 1_000;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Edge {
    Key { keysym: u32, down: bool },
    Button { code: u32, down: bool },
    MotionAbsolute { output: String, x: f64, y: f64 },
    MotionRelative { dx: f64, dy: f64 },
    Axis { dx: f64, dy: f64 },
    Frame,
    Sync,
}

impl Edge {
    pub(crate) fn is_press(&self) -> bool {
        matches!(
            self,
            Self::Key { down: true, .. } | Self::Button { down: true, .. }
        )
    }

    pub(crate) fn is_release(&self) -> bool {
        matches!(
            self,
            Self::Key { down: false, .. } | Self::Button { down: false, .. }
        )
    }

    pub(crate) fn keysym(&self) -> Option<u32> {
        match self {
            Self::Key { keysym, .. } => Some(*keysym),
            _ => None,
        }
    }

    pub(crate) fn counts_as_event(&self) -> bool {
        matches!(self, Self::Key { .. } | Self::Button { .. })
    }

    pub(crate) fn needs_gate(&self) -> bool {
        self.is_press()
            || matches!(
                self,
                Self::MotionAbsolute { .. } | Self::MotionRelative { .. } | Self::Axis { .. }
            )
    }
}

/// Which compositor input service a delivery goes through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SinkKind {
    RemoteDesktop,
    VirtualDevices,
    PortalEis,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct SinkNeed {
    pub(crate) keyboard: bool,
    pub(crate) pointer_output: Option<String>,
    /// The size of the only output of the layout, when it has exactly one.
    pub(crate) sole_output_size: Option<(u32, u32)>,
    /// The keysyms the plan sends, so a sink can refuse before any edge.
    pub(crate) keysyms: Vec<u32>,
}

/// The output a pointer plan lands on, with what the layout says about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PointerTarget {
    pub(crate) output: String,
    pub(crate) sole_output_size: Option<(u32, u32)>,
}

impl PointerTarget {
    #[cfg(test)]
    pub(crate) fn named(output: String) -> Self {
        Self {
            output,
            sole_output_size: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Emitted {
    Sent,
    AlreadyClear,
}

pub(crate) trait WaylandSink {
    /// Connects, binds or creates the session, and reports the proof of the
    /// endpoint that a held record names.
    fn open(&mut self, need: &SinkNeed, deadline: Deadline) -> Result<HeldScope, AdapterError>;

    /// One flush per batch. `Edge::Sync` is a round trip.
    fn emit(&mut self, batch: &[Edge], deadline: Deadline) -> Result<Emitted, AdapterError>;

    /// Confirms what was sent, then stops the session or leaves it open for
    /// the slot. `Ok` after `keep == false` asserts that the service released
    /// every key the session held, because the driver then clears the keys
    /// from its record. That holds for Mutter, which releases a session's
    /// keys when the session stops (P6-21), and does not hold for a wlroots
    /// virtual keyboard, whose destruction releases nothing (P6-103): such a
    /// sink sends the key ups itself before it returns `Ok`.
    fn finish(&mut self, keep: bool, deadline: Deadline) -> Result<(), AdapterError>;
}

/// A session kept open with the scope its journal records name.
pub(crate) struct Kept<S> {
    pub(crate) sink: S,
    pub(crate) scope: HeldScope,
}

pub(crate) enum Taken<S> {
    Fresh(S),
    Expired(S),
    Empty,
}

/// The one session an earlier delivery of this process left open. It is
/// stopped after five idle seconds and before the process exits.
pub(crate) struct SessionSlot<S: WaylandSink> {
    held: Mutex<Option<(Kept<S>, Instant)>>,
    generation: AtomicU64,
}

fn stop_quietly<S: WaylandSink>(mut kept: Kept<S>) {
    if let Ok(deadline) = Deadline::detached_after(STOP_BUDGET_MS) {
        let _ = kept.sink.finish(false, deadline);
    }
}

impl<S: WaylandSink> SessionSlot<S> {
    pub(crate) const fn new() -> Self {
        Self {
            held: Mutex::new(None),
            generation: AtomicU64::new(0),
        }
    }

    pub(crate) fn put(&self, value: Kept<S>) {
        *self.held.lock().unwrap_or_else(PoisonError::into_inner) = Some((value, Instant::now()));
    }

    pub(crate) fn pop(&self, idle: Duration) -> Taken<Kept<S>> {
        match self
            .held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            Some((value, since)) if since.elapsed() < idle => Taken::Fresh(value),
            Some((value, _)) => Taken::Expired(value),
            None => Taken::Empty,
        }
    }

    /// The session an earlier delivery left open, when it is recent enough
    /// that the compositor still holds its keyboard for it.
    pub(crate) fn take(&self) -> Option<Kept<S>> {
        self.generation.fetch_add(1, Ordering::SeqCst);
        match self.pop(IDLE) {
            Taken::Fresh(kept) => Some(kept),
            Taken::Expired(kept) => {
                stop_quietly(kept);
                None
            }
            Taken::Empty => None,
        }
    }

    /// Stops the kept session now, for a process that is about to end, so a
    /// delayed compositor teardown cannot take the keyboard from the next one.
    pub(crate) fn end(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        if let Taken::Fresh(kept) | Taken::Expired(kept) = self.pop(Duration::ZERO) {
            stop_quietly(kept);
        }
    }
}

impl<S: WaylandSink + Send + 'static> SessionSlot<S> {
    pub(crate) fn keep(&'static self, kept: Kept<S>) {
        self.put(kept);
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let _ = thread::Builder::new()
            .name("wayland-session-reaper".to_owned())
            .spawn(move || {
                thread::sleep(IDLE + Duration::from_millis(100));
                if self.generation.load(Ordering::SeqCst) == generation
                    && let Taken::Fresh(kept) | Taken::Expired(kept) = self.pop(Duration::ZERO)
                {
                    stop_quietly(kept);
                }
            });
    }
}

#[cfg(test)]
#[path = "sink_tests.rs"]
mod tests;
