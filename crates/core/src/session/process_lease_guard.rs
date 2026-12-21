use std::sync::{Condvar, Mutex, MutexGuard};

use crate::session::scoped_lease_queue::ScopedLeaseQueue;
use crate::{AdapterError, Deadline};

static QUEUE: Mutex<ScopedLeaseQueue> = Mutex::new(ScopedLeaseQueue::new());
static CHANGED: Condvar = Condvar::new();

pub struct ProcessLeaseGuard {
    ticket: u64,
    contention_count: u64,
}

fn queue() -> MutexGuard<'static, ScopedLeaseQueue> {
    QUEUE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl ProcessLeaseGuard {
    /// Takes the in-process machine-wide lease in arrival order, blocking on a
    /// condition variable rather than polling, until `deadline`.
    pub fn acquire(deadline: Deadline) -> Result<Self, AdapterError> {
        Self::acquire_apps(&[], deadline)
    }

    /// As [`Self::acquire`], for the application lock stems of one application:
    /// every stem or none of them. No stem is the machine-wide lease.
    pub fn acquire_apps(stems: &[String], deadline: Deadline) -> Result<Self, AdapterError> {
        let mut state = queue();
        let ticket = state.enqueue(stems);
        let mut contention_count = 0_u64;
        loop {
            if state.try_grant(ticket) {
                if deadline.is_expired() {
                    state.release(ticket);
                    CHANGED.notify_all();
                    return Err(timeout(deadline, contention_count));
                }
                return Ok(Self {
                    ticket,
                    contention_count,
                });
            }
            contention_count = 1;
            let remaining = deadline.remaining();
            if remaining.is_zero() {
                state.abandon(ticket);
                CHANGED.notify_all();
                return Err(timeout(deadline, contention_count));
            }
            state = crate::wait::deadline::wait_on(&CHANGED, state, remaining);
        }
    }

    pub fn contention_count(&self) -> u64 {
        self.contention_count
    }
}

impl Drop for ProcessLeaseGuard {
    fn drop(&mut self) {
        queue().release(self.ticket);
        CHANGED.notify_all();
    }
}

fn timeout(deadline: Deadline, contention_count: u64) -> AdapterError {
    crate::session::interaction_lease::interaction_lease_timeout(
        deadline,
        serde_json::json!({
            "kind": "interaction_process_lock_timeout",
            "contention_count": contention_count,
        }),
    )
}
