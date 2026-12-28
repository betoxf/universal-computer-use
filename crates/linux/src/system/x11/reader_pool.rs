//! The bounded pool that admits at most a fixed number of concurrent display reads.

use std::sync::{Condvar, Mutex};

use agent_desktop_core::Deadline;

pub(super) type Deferred<T> = (&'static ReaderPool, Box<dyn FnOnce() -> T + Send>);

pub(super) struct ReaderPool {
    pub(super) limit: usize,
    pub(super) active: Mutex<usize>,
    pub(super) condvar: Condvar,
}

pub(super) struct Permit(&'static ReaderPool);

impl Drop for Permit {
    fn drop(&mut self) {
        let mut active = self
            .0
            .active
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        *active -= 1;
        drop(active);
        self.0.condvar.notify_one();
    }
}

impl ReaderPool {
    pub(super) const fn new(limit: usize) -> Self {
        Self {
            limit,
            active: Mutex::new(0),
            condvar: Condvar::new(),
        }
    }

    pub(super) fn try_acquire(&'static self) -> Option<Permit> {
        let mut active = self
            .active
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if *active >= self.limit {
            return None;
        }
        *active += 1;
        drop(active);
        Some(Permit(self))
    }

    pub(super) fn wait_for_permit(&'static self, deadline: Deadline) -> Option<Permit> {
        let mut active = self
            .active
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        loop {
            if *active < self.limit {
                *active += 1;
                return Some(Permit(self));
            }
            let remaining = deadline.remaining();
            if remaining.is_zero() {
                return None;
            }
            let (guard, _) = self
                .condvar
                .wait_timeout(active, remaining)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            active = guard;
        }
    }
}
