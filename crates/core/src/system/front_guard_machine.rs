//! The decisions of the front guard, with no clock and no platform. A headless
//! command must leave the user's front window and focus as it found them. The
//! machine takes what the adapter reads and says what to do next.
//!
//! An intruder is a window of the command's target that now has the focus or
//! the top: a window that did not exist before the command and that the target
//! owns, or a window of the target process. Every other window is the user's:
//! one the user switched to, and one the user opened during the command. The
//! machine never touches those. Only a switch to a window the target cannot own
//! ends the watch for good, and the owner has three answers, not two. A window
//! it owns is an intruder. A window that is not the target's ends the watch.
//! A window that may still turn out to be the target's does neither: a launch
//! names its program first and the process it acted on only when it returns,
//! and raising a window that instance already had is what such a launch does,
//! so the watch keeps looking at it and gives back only once the owner settles.
//! Whether a window is the target's is the owner's answer; the machine decides
//! only from it and from window ids.

use super::front_guard_state::FrontGuardState;
use super::front_view::FrontView;
use super::front_window::FrontWindow;

pub(crate) const MAX_GIVE_BACKS: u8 = 3;

pub(crate) enum Sighting {
    Front(FrontView),
    Unreadable,
    Settled,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Poll,
    Return(FrontWindow),
    Done,
}

enum Verdict {
    Quiet,
    Yielded,
    Intruder(FrontWindow),
}

/// What a window is to the command target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ownership {
    Ours,
    NotOurs,
    /// A launch has not yet named the process it acted on, so a window that
    /// existed before the command may still turn out to be its running
    /// instance.
    Unattributed,
}

/// Says what a window is to the command target, given whether it is new:
/// absent from the view read before the command.
pub(crate) type Owner = Box<dyn Fn(&FrontWindow, bool) -> Ownership + Send>;

pub(crate) struct FrontGuardMachine {
    prior: FrontView,
    owner: Owner,
    state: FrontGuardState,
    give_backs: u8,
    yielded: bool,
    give_back_failed: bool,
    pending_switches: Vec<FrontWindow>,
}

impl FrontGuardMachine {
    pub(crate) fn new(prior: FrontView, owner: Owner) -> Self {
        Self {
            prior,
            owner,
            state: FrontGuardState::Watching,
            give_backs: 0,
            yielded: false,
            give_back_failed: false,
            pending_switches: Vec::new(),
        }
    }

    pub(crate) fn state(&self) -> FrontGuardState {
        self.state
    }

    /// Whether the guard has nothing more to do: the user moved the focus
    /// elsewhere, or a give-back failed for good.
    pub(crate) fn is_over(&self) -> bool {
        self.yielded || self.state == FrontGuardState::GiveBackFailed
    }

    pub(crate) fn prior(&self) -> &FrontView {
        &self.prior
    }

    pub(crate) fn sight(&mut self, sighting: Sighting) -> Step {
        match (self.state, sighting) {
            (FrontGuardState::Watching | FrontGuardState::GivenBack, Sighting::Settled) => {
                self.finish();
                Step::Done
            }
            (FrontGuardState::Watching | FrontGuardState::GivenBack, Sighting::Front(now)) => {
                self.judge(&now)
            }
            (FrontGuardState::Watching | FrontGuardState::GivenBack, Sighting::Unreadable) => {
                Step::Poll
            }
            (FrontGuardState::Intruded, _) => Step::Poll,
            (FrontGuardState::Clean | FrontGuardState::GiveBackFailed, _) => Step::Done,
        }
    }

    /// The result of one give-back: whether the read after it showed the
    /// user's front again.
    pub(crate) fn returned(&mut self, restored: bool) -> Step {
        if self.state != FrontGuardState::Intruded {
            return Step::Done;
        }
        self.give_backs += 1;
        if restored {
            self.give_back_failed = false;
            self.state = FrontGuardState::GivenBack;
            return Step::Poll;
        }
        self.give_back_failed = true;
        if self.give_backs >= MAX_GIVE_BACKS {
            self.state = FrontGuardState::GiveBackFailed;
            return Step::Done;
        }
        self.state = FrontGuardState::Watching;
        Step::Poll
    }

    /// Takes a guard that ended clean back to watching, for the part of the
    /// watch that runs after the interaction lease is released.
    pub(crate) fn resume(&mut self) {
        if self.state == FrontGuardState::Clean && !self.yielded {
            self.state = FrontGuardState::Watching;
        }
    }

    fn finish(&mut self) {
        if self.state == FrontGuardState::Watching {
            self.state = if self.give_back_failed {
                FrontGuardState::GiveBackFailed
            } else {
                FrontGuardState::Clean
            };
        }
    }

    fn judge(&mut self, now: &FrontView) -> Step {
        match self.classify(now) {
            Verdict::Quiet => {
                self.give_back_failed = false;
                Step::Poll
            }
            Verdict::Yielded => {
                self.yielded = true;
                self.give_back_failed = false;
                self.finish();
                Step::Done
            }
            Verdict::Intruder(_) if self.give_backs >= MAX_GIVE_BACKS => {
                self.state = FrontGuardState::GiveBackFailed;
                Step::Done
            }
            Verdict::Intruder(intruder) => {
                self.state = FrontGuardState::Intruded;
                Step::Return(intruder)
            }
        }
    }

    fn owns(&self, window: &FrontWindow, is_new: bool) -> Ownership {
        (self.owner)(window, is_new)
    }

    /// Keeps the window of a switch the launch may still turn out to own, so a
    /// later switch the launch makes cannot take the focus back from the user.
    fn note_switch(&mut self, focused: &FrontWindow, prior_focus: &FrontWindow) {
        let switched = focused.id != prior_focus.id && self.prior.has_window(&focused.id);
        if switched
            && self.owns(focused, false) == Ownership::Unattributed
            && !self
                .pending_switches
                .iter()
                .any(|known| known.id == focused.id)
        {
            self.pending_switches.push(focused.clone());
        }
    }

    /// Settles the kept switches against the owner as it stands now: a window
    /// that turns out to be ours was the launch's, and one that turns out not to
    /// be ours was the user's, which ends the watch for good.
    fn settle_switches(&mut self) -> bool {
        let mut moved = false;
        let mut kept = Vec::with_capacity(self.pending_switches.len());
        for window in std::mem::take(&mut self.pending_switches) {
            match self.owns(&window, false) {
                Ownership::Ours => {}
                Ownership::NotOurs => {
                    moved = true;
                    kept.push(window);
                }
                Ownership::Unattributed => kept.push(window),
            }
        }
        self.pending_switches = kept;
        moved
    }

    fn classify(&mut self, now: &FrontView) -> Verdict {
        let Some(prior_focus) = self.prior.focused.clone() else {
            return Verdict::Yielded;
        };
        if !now.windows.is_empty() && !now.has_window(&prior_focus.id) {
            return Verdict::Yielded;
        }
        if let Some(focused) = now.focused.as_ref() {
            self.note_switch(focused, &prior_focus);
        }
        let user_moved_focus = self.settle_switches()
            || now.focused.as_ref().is_some_and(|focused| {
                focused.id != prior_focus.id
                    && self.prior.has_window(&focused.id)
                    && self.owns(focused, false) == Ownership::NotOurs
            });
        if user_moved_focus {
            return Verdict::Yielded;
        }
        let displaced = |window: &FrontWindow| {
            window.id != prior_focus.id
                && self
                    .prior
                    .top
                    .as_ref()
                    .is_none_or(|top| top.id != window.id)
                && self.owns(window, !self.prior.has_window(&window.id)) == Ownership::Ours
        };
        let intruder = [now.focused.as_ref(), now.top.as_ref()]
            .into_iter()
            .flatten()
            .find(|window| displaced(window));
        match intruder {
            Some(window) if self.pending_switches.is_empty() => Verdict::Intruder(window.clone()),
            _ => Verdict::Quiet,
        }
    }
}

#[cfg(test)]
#[path = "front_guard_machine_tests.rs"]
mod tests;
