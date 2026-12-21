//! The part of a front watch that runs after the command's closure has returned,
//! beside the work its caller still owes once it has released the interaction
//! lease (a witness read, the overlays an action raised). An action can make the
//! application spawn a helper whose window maps a moment later (a settings
//! dialog run by a child process). While a process the target spawned after
//! the capture is still running and has shown no window, the watch goes on for
//! a short grace, and every give-back takes its own short lease instead of holding
//! the caller's.

use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use super::front_guard::{POLL, give_back, read};
use super::front_guard_machine::{FrontGuardMachine, Sighting, Step};
use super::front_outcome::FrontOutcome;
use super::front_shared::FrontShared;
use super::front_view::FrontView;
use crate::{Deadline, adapter::PlatformAdapter};

/// How often the descendants are listed once the lease is gone.
const DESCENDANT_POLL: Duration = Duration::from_millis(100);
/// How long the watch goes on after the helper's window has been seen or given
/// back, for a second window or a regrab.
const AFTER_WINDOW_SETTLE: Duration = Duration::from_millis(250);
const GIVE_BACK_LEASE_MS: u64 = 2_000;

/// How the rest of a watch ended.
pub(crate) struct FrontResolution {
    pub outcome: FrontOutcome,
    /// Set when the watch ran out with a spawned process alive and no window
    /// of it seen: a window may still follow.
    pub pending_reason: Option<&'static str>,
}

/// What the watch knows of the helper a click spawned once the settle is over.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum HelperWatch {
    /// No spawned process is running.
    Gone,
    /// A spawned process is running and has shown no window since the instant.
    Windowless(Instant),
    /// A window of a spawned process was seen or given back at the instant.
    Windowed(Instant),
}

impl HelperWatch {
    /// What the watch does next, at `now`: `grace_ends` is how long a
    /// windowless helper is waited for, `hard_ends` the command's deadline.
    fn verdict(
        self,
        now: Instant,
        grace_ends: Instant,
        hard_ends: Instant,
    ) -> Option<Option<&'static str>> {
        match self {
            Self::Gone => Some(None),
            Self::Windowed(at) => {
                (now >= hard_ends || now.duration_since(at) >= AFTER_WINDOW_SETTLE).then_some(None)
            }
            Self::Windowless(_) => (now >= grace_ends).then_some(Some("child_window_pending")),
        }
    }
}

pub(crate) struct FrontPending {
    machine: FrontGuardMachine,
    shared: Arc<FrontShared>,
    deadline: Deadline,
    ends_at: Instant,
    last_view: FrontView,
    grace: Duration,
}

impl FrontPending {
    /// The rest of a watch. `ends_at` is the earliest instant it may end: the
    /// settle after the dispatch was acknowledged, and not before the closure
    /// returned.
    pub(super) fn start(
        machine: FrontGuardMachine,
        shared: Arc<FrontShared>,
        deadline: Deadline,
        ends_at: Instant,
        grace: Duration,
    ) -> Self {
        Self {
            machine,
            shared,
            deadline,
            ends_at,
            last_view: FrontView::default(),
            grace,
        }
    }

    /// The same watch with a deadline of its own, for a caller whose command
    /// has used up the lease's.
    pub(crate) fn with_deadline(mut self, deadline: Deadline) -> Self {
        self.deadline = deadline;
        self
    }

    /// Runs `work`, the reads the caller owes after releasing the lease, with
    /// the watch going on beside it on its own thread. The watch ends when
    /// `work` is done and the settle has run, so it adds no time when `work`
    /// outlasts the settle. A helper the target spawned, still running with no
    /// window shown, keeps it going after that, up to a cap.
    pub(crate) fn run_around<R>(
        self,
        adapter: &dyn PlatformAdapter,
        work: impl FnOnce() -> R,
    ) -> (R, FrontResolution) {
        let done = OnceLock::new();
        std::thread::scope(|scope| {
            let watching = scope.spawn(|| self.watch(adapter, &done));
            let signal = super::front_guard::SignalOnDrop::new(&done, watching.thread().clone());
            let value = work();
            drop(signal);
            let resolution = watching.join().unwrap_or(FrontResolution {
                outcome: FrontOutcome::Off,
                pending_reason: None,
            });
            (value, resolution)
        })
    }

    /// The rest of the watch with no work beside it.
    #[cfg(test)]
    pub(crate) fn finish(self, adapter: &dyn PlatformAdapter) -> FrontResolution {
        self.run_around(adapter, || ()).1
    }

    fn watch(
        mut self,
        adapter: &dyn PlatformAdapter,
        work_done: &OnceLock<Instant>,
    ) -> FrontResolution {
        self.machine.resume();
        let mut over = false;
        while !over {
            if work_done.get().is_some() && Instant::now() >= self.ends_at {
                break;
            }
            over = self.look(adapter).0 == Step::Done;
            if !over {
                std::thread::park_timeout(POLL);
            }
        }
        let helper_pending = !over
            && FrontOutcome::from_state(self.machine.state()) == FrontOutcome::Clean
            && self.helper_still_running(adapter);
        let reason = if helper_pending {
            self.wait_for_helper_window(adapter)
        } else {
            None
        };
        let _ = self.machine.sight(Sighting::Settled);
        FrontResolution {
            outcome: FrontOutcome::from_state(self.machine.state()),
            pending_reason: reason,
        }
    }

    fn helper_still_running(&self, adapter: &dyn PlatformAdapter) -> bool {
        self.shared.list_descendants(adapter)
    }

    /// One read of the front and what it asks for: a give-back under a lease
    /// of its own for an intruder. Says whether a window of a spawned helper is
    /// in view or was given back. The descendants are listed again only when
    /// the front has changed.
    fn look(&mut self, adapter: &dyn PlatformAdapter) -> (Step, bool) {
        let Ok(view) = read(adapter) else {
            return (Step::Poll, false);
        };
        self.shared.prefetch(adapter, &view);
        if self.last_view != view {
            self.last_view.clone_from(&view);
            self.helper_still_running(adapter);
        }
        let mut seen = view.owners.iter().any(|pid| self.shared.owns_spawned(*pid));
        let mut step = self.machine.sight(Sighting::Front(view));
        while let Step::Return(intruder) = step {
            seen = true;
            let restored = self.give_back_under_own_lease(adapter, &intruder);
            step = self.machine.returned(restored);
        }
        (step, seen)
    }

    /// Watches while a spawned helper is running: until it shows a window and
    /// the settle after it has run, until it exits, or until it has stayed
    /// windowless for its grace or the command's deadline. Returns why it ran
    /// out, when it did.
    fn wait_for_helper_window(&mut self, adapter: &dyn PlatformAdapter) -> Option<&'static str> {
        let hard_ends = Instant::now() + self.deadline.remaining();
        let grace_ends = Instant::now() + self.grace.min(self.deadline.remaining());
        let mut helper = HelperWatch::Windowless(Instant::now());
        let mut listed = Instant::now();
        loop {
            let now = Instant::now();
            if let Some(reason) = helper.verdict(now, grace_ends, hard_ends) {
                return reason;
            }
            if now.duration_since(listed) >= DESCENDANT_POLL {
                listed = now;
                if !self.helper_still_running(adapter) {
                    helper = HelperWatch::Gone;
                    continue;
                }
            }
            let (step, seen) = self.look(adapter);
            if seen && !matches!(helper, HelperWatch::Windowed(_)) {
                helper = HelperWatch::Windowed(Instant::now());
            }
            if step == Step::Done {
                return None;
            }
            std::thread::sleep(POLL);
        }
    }

    /// A give-back after the caller's lease is gone takes a short lease of its
    /// own; a lease it cannot get in time is a give-back that did not happen.
    fn give_back_under_own_lease(
        &self,
        adapter: &dyn PlatformAdapter,
        intruder: &super::front_window::FrontWindow,
    ) -> bool {
        let Ok(deadline) = Deadline::detached_after(GIVE_BACK_LEASE_MS) else {
            return false;
        };
        let Ok(lease) = adapter.acquire_interaction_lease(deadline) else {
            return false;
        };
        give_back(adapter, &lease, &self.machine, intruder)
    }
}
