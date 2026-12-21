//! The one poll loop behind every wait: a step, a deadline decision, a pause.

use super::wait_scheduler::WaitScheduler;
use crate::{AppError, Deadline, ErrorCode};
use serde_json::{Value, json};

/// What one poll of a wait observed.
pub(crate) enum PollOutcome<T> {
    Ready(T),
    Retry(Option<Value>),
    Timeout,
    Fatal(AppError),
}

/// The evidence a retried poll leaves for a timeout payload.
pub(crate) fn retry_detail(error: &crate::AdapterError) -> Value {
    json!({ "code": error.code.as_str(), "message": error.message })
}

/// Whether a window poll reads again: absence is retried until the deadline
/// because a window cannot exist before its application registers.
pub(crate) fn is_retryable_window_poll_error(error: &crate::AdapterError) -> bool {
    error.is_retryable_poll_failure()
        || (matches!(
            error.code,
            ErrorCode::AppNotFound | ErrorCode::WindowNotFound
        ) && error.permits_retry_by_default())
}

enum PollPause<'a> {
    Scheduler(&'a mut WaitScheduler),
    Clock,
}

/// Where the deadline gates the reads of a wait.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ReadGate {
    /// Never before a read, so one more read may start after a pause the
    /// deadline ended.
    Never,
    /// Before every read, the first included.
    Always,
    /// Before every read but the first, so a wait with no time left still
    /// reports the state it finds now.
    AfterFirst,
}

impl ReadGate {
    fn gates_read(self, reads: usize) -> bool {
        match self {
            Self::Never => false,
            Self::Always => true,
            Self::AfterFirst => reads > 0,
        }
    }
}

/// A poll loop over one wait condition.
pub(crate) struct PollLoop<'a> {
    deadline: Deadline,
    pause: PollPause<'a>,
    gate: ReadGate,
    reads: usize,
    last_error: Option<Value>,
}

impl<'a> PollLoop<'a> {
    /// Polls on the adapter's wakeup subscription, which falls back to the clock.
    pub(crate) fn scheduler(deadline: Deadline, scheduler: &'a mut WaitScheduler) -> Self {
        Self::after_each_step(deadline, PollPause::Scheduler(scheduler))
    }

    pub(crate) fn clock(deadline: Deadline) -> Self {
        Self::after_each_step(deadline, PollPause::Clock)
    }

    /// Checks the deadline before each step, for a wait that must not start a
    /// read it cannot report.
    pub(crate) fn checked_before_step(mut self) -> Self {
        self.gate = ReadGate::Always;
        self
    }

    /// Reads the state once before the deadline can end the wait, then checks
    /// the deadline before every later read, so a wait with no time left still
    /// reports what it finds and never reports on a read a pause outlived.
    pub(crate) fn probe_first(mut self) -> Self {
        self.gate = ReadGate::AfterFirst;
        self
    }

    /// Seeds the evidence a timeout reports before the first poll runs.
    pub(crate) fn seeded_with(mut self, last_error: Option<Value>) -> Self {
        self.last_error = last_error;
        self
    }

    /// Runs `step` until it settles, then reports the wait's own timeout.
    pub(crate) fn run<T>(
        mut self,
        mut step: impl FnMut() -> PollOutcome<T>,
        on_timeout: impl FnOnce(Option<Value>) -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        loop {
            if self.gate.gates_read(self.reads) && self.deadline.is_expired() {
                return on_timeout(self.last_error);
            }
            self.reads += 1;
            match step() {
                PollOutcome::Ready(value) => return Ok(value),
                PollOutcome::Fatal(error) => return Err(error),
                PollOutcome::Timeout => return on_timeout(self.last_error),
                PollOutcome::Retry(detail) => {
                    self.last_error = detail.or(self.last_error.take());
                    if self.deadline.is_expired() {
                        return on_timeout(self.last_error);
                    }
                    self.pause_between_polls();
                }
            }
        }
    }

    fn after_each_step(deadline: Deadline, pause: PollPause<'a>) -> Self {
        Self {
            deadline,
            pause,
            gate: ReadGate::Never,
            reads: 0,
            last_error: None,
        }
    }

    fn pause_between_polls(&mut self) {
        match &mut self.pause {
            PollPause::Scheduler(scheduler) => scheduler.wait(self.deadline),
            PollPause::Clock => self.deadline.pause(crate::wait::deadline::POLL_INTERVAL),
        }
    }
}

/// The loop most waits run: pause on the scheduler, re-check after each step.
pub(crate) fn poll_until<T>(
    deadline: Deadline,
    scheduler: &mut WaitScheduler,
    step: impl FnMut() -> PollOutcome<T>,
    on_timeout: impl FnOnce(Option<Value>) -> Result<T, AppError>,
) -> Result<T, AppError> {
    PollLoop::scheduler(deadline, scheduler).run(step, on_timeout)
}

#[cfg(test)]
#[path = "wait_poll_tests.rs"]
mod tests;
