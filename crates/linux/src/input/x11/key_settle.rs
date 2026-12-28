//! How long this process stays on the accessibility bus after its last key.
//!
//! When the last announced AT-SPI client leaves the bus, at-spi2's ATK bridge
//! removes its key listener, and a focused GTK, Chromium or Electron
//! application that is still inside that listener crashes. A process that
//! never announced a listener is not that client, so only a process that
//! announced and sent a key settles, and it settles once, when its last
//! announced client leaves. A client that leaves while another is still
//! announced removes no listener, so it waits for nothing and clears nothing.
//! Safety properties: no key event waits, the last client waits at most
//! `SETTLE`, and a process that announced no listener or sent no key waits for
//! nothing.

use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

pub(crate) const SETTLE: Duration = Duration::from_millis(200);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct KeyClock {
    pub(crate) announced_clients: usize,
    pub(crate) last_key: Option<Instant>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeyEvent {
    Announced,
    KeySent(Instant),
    Released(Instant),
}

static CLOCK: Mutex<KeyClock> = Mutex::new(KeyClock {
    announced_clients: 0,
    last_key: None,
});

/// The one transition function: the wait to pay for `event` in `state`, and
/// the state that follows. Only the last announced client leaving can wait.
pub(crate) fn next(state: KeyClock, event: KeyEvent) -> (Duration, KeyClock) {
    match event {
        KeyEvent::Announced => (
            Duration::ZERO,
            KeyClock {
                announced_clients: state.announced_clients.saturating_add(1),
                ..state
            },
        ),
        KeyEvent::KeySent(at) => (
            Duration::ZERO,
            KeyClock {
                last_key: Some(at),
                ..state
            },
        ),
        KeyEvent::Released(now) => {
            if state.announced_clients == 0 {
                return (Duration::ZERO, state);
            }
            let remaining = state.announced_clients - 1;
            if remaining > 0 {
                return (
                    Duration::ZERO,
                    KeyClock {
                        announced_clients: remaining,
                        ..state
                    },
                );
            }
            let wait = state.last_key.map_or(Duration::ZERO, |at| {
                (at + SETTLE).saturating_duration_since(now).min(SETTLE)
            });
            (wait, KeyClock::default())
        }
    }
}

fn apply(event: KeyEvent) -> Duration {
    let mut clock = CLOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let (wait, after) = next(*clock, event);
    *clock = after;
    wait
}

/// Records that a key event was just sent through the X server.
pub(crate) fn mark_key_sent() {
    apply(KeyEvent::KeySent(Instant::now()));
}

/// One announced accessibility client of this process. The process settles for
/// its last X11 key when the last of them leaves, so an owner must outlive the
/// connection that announced it.
pub(crate) struct AnnouncedClient {
    released: bool,
}

/// Records one announced accessibility client and returns its owner.
pub(crate) fn announce() -> AnnouncedClient {
    apply(KeyEvent::Announced);
    AnnouncedClient { released: false }
}

impl AnnouncedClient {
    fn release(&mut self) -> Duration {
        if self.released {
            return Duration::ZERO;
        }
        self.released = true;
        apply(KeyEvent::Released(Instant::now()))
    }

    /// Releases this client and waits out the settle it owes, which it returns.
    pub(crate) fn release_and_settle(&mut self) -> Duration {
        let wait = self.release();
        if !wait.is_zero() {
            thread::sleep(wait);
        }
        wait
    }
}

impl Drop for AnnouncedClient {
    fn drop(&mut self) {
        self.release_and_settle();
    }
}

#[cfg(test)]
#[path = "key_settle_tests.rs"]
mod tests;
