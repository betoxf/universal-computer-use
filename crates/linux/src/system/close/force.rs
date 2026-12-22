use std::time::{Duration, Instant};

use agent_desktop_core::{AdapterError, Deadline, DeliverySemantics};

use super::{Request, refusal};
use crate::system::process::liveness::{self, Liveness};
use crate::system::signal::Sent;
use crate::system::signal::{self, Signal};
use crate::system::window::window_op::window_op_verdict::POLL;

pub(super) const TERM_GRACE: Duration = Duration::from_millis(2_000);

/// The grace between `SIGTERM` and `SIGKILL`: the measured grace, never more
/// than half of what is left of the budget, so `SIGKILL` and its wait still
/// fit.
pub(super) fn grace_within(remaining: Duration) -> Duration {
    TERM_GRACE.min(remaining / 2)
}

/// The process a close acts on and the budget it acts within.
#[derive(Clone, Copy)]
pub(super) struct Target<'a> {
    pub(super) pid: u32,
    pub(super) instance: &'a str,
    pub(super) deadline: Deadline,
    pub(super) started: Instant,
}

impl Target<'_> {
    pub(super) fn liveness(&self) -> Liveness {
        liveness::liveness(self.pid, self.instance)
    }

    pub(super) fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    pub(super) fn remaining(&self) -> Duration {
        self.deadline.remaining()
    }

    pub(super) fn pause(&self) {
        std::thread::sleep(self.deadline.remaining().min(POLL));
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Progress {
    term_at: Option<Duration>,
    grace: Duration,
    killed: bool,
}

impl Progress {
    pub(super) fn sent_anything(&self) -> bool {
        self.term_at.is_some() || self.killed
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Step {
    Finished,
    Send(Signal),
    Wait,
}

/// The next move of the signalling close, from what is known now: a gone
/// process ends it, a stopped one gets `SIGKILL` alone, a live one gets
/// `SIGTERM` and then `SIGKILL` once the grace has passed.
pub(super) fn next_step(progress: &Progress, liveness: Liveness, elapsed: Duration) -> Step {
    match liveness {
        Liveness::Gone => Step::Finished,
        Liveness::Stopped if !progress.killed => Step::Send(Signal::Kill),
        Liveness::Alive if progress.term_at.is_none() => Step::Send(Signal::Term),
        Liveness::Alive if !progress.killed => {
            let since_term = progress
                .term_at
                .map(|at| elapsed.saturating_sub(at))
                .unwrap_or_default();
            if since_term >= progress.grace {
                Step::Send(Signal::Kill)
            } else {
                Step::Wait
            }
        }
        Liveness::Alive | Liveness::Stopped => Step::Wait,
    }
}

/// Folds the result of one send into the progress. `Some` ends the close:
/// the process was gone or replaced, which is benign and never a signal to
/// the stranger.
pub(super) fn record_sent(
    progress: &mut Progress,
    signal: Signal,
    sent: Sent,
    elapsed: Duration,
    remaining: Duration,
) -> Option<bool> {
    match sent {
        Sent::Delivered => {
            match signal {
                Signal::Term => {
                    progress.term_at = Some(elapsed);
                    progress.grace = grace_within(remaining);
                }
                Signal::Kill => progress.killed = true,
            }
            None
        }
        Sent::AlreadyGone | Sent::Replaced => Some(progress.sent_anything()),
    }
}

pub(super) fn send_error(error: AdapterError, progress: &Progress) -> AdapterError {
    if progress.sent_anything() {
        error.with_disposition(DeliverySemantics::delivered_unverified())
    } else {
        error
    }
}

pub(super) fn expired(
    timeout: AdapterError,
    request: &Request<'_>,
    progress: &Progress,
) -> AdapterError {
    if progress.sent_anything() {
        refusal::waited_out(timeout, request, None)
    } else {
        timeout.with_disposition(DeliverySemantics::not_delivered())
    }
}

/// The close that signals: `SIGTERM`, a bounded grace, then `SIGKILL`; a
/// stopped process gets `SIGKILL` alone. `Ok` only once the process is
/// observed gone. The reason it left is never inferred.
pub(super) fn close(target: &Target<'_>, request: &Request<'_>) -> Result<bool, AdapterError> {
    let mut progress = Progress::default();
    loop {
        match next_step(&progress, target.liveness(), target.elapsed()) {
            Step::Finished => return Ok(progress.sent_anything()),
            Step::Send(signal) => {
                if target.remaining().is_zero() && !progress.sent_anything() {
                    return Err(expired(target.deadline.timeout_error(), request, &progress));
                }
                let sent = signal::send(target.pid, target.instance, signal)
                    .map_err(|error| send_error(error, &progress))?;
                let ended = record_sent(
                    &mut progress,
                    signal,
                    sent,
                    target.elapsed(),
                    target.remaining(),
                );
                if let Some(sent_anything) = ended {
                    return Ok(sent_anything);
                }
            }
            Step::Wait => {}
        }
        if target.remaining().is_zero() {
            return Err(expired(target.deadline.timeout_error(), request, &progress));
        }
        target.pause();
    }
}

#[cfg(test)]
#[path = "force_tests.rs"]
mod tests;
