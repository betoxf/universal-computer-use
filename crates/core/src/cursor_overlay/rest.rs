//! Whether the overlay is on screen between controls, and the quiet clock
//! behind its idle rest.
//!
//! Both renderers serve the same controls and must answer the same question
//! about them: does this one put the cursor on screen, or take it off? A
//! `Hide` is not a quiet overlay, it is an absent one, and a renderer that
//! treated the two alike brought the cursor back on the next idle tick.
//! Naming the states here gives each renderer one place to ask.

use super::CursorOverlayControl;
use super::timing::{CURSOR_IDLE_REST_MS, rest_is_due, rest_wait};
use std::time::{Duration, Instant};

/// What the overlay is doing between controls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlayVisibility {
    /// On screen, showing whatever the last control asked for.
    Visible,
    /// Faded away on its own after a quiet period. The next control that
    /// draws brings it back at full strength.
    Resting,
    /// Taken off screen by a `Hide` and left there until a control shows it.
    /// No idle tick draws, fades or times anything while it holds.
    Hidden,
}

/// The overlay's visibility and the quiet time that decides its rest.
pub struct RestState {
    visibility: OverlayVisibility,
    quiet_since: Instant,
    after_ms: u64,
}

impl RestState {
    /// A visible overlay that rests after the default quiet period.
    pub fn new() -> Self {
        Self::with_rest_ms(CURSOR_IDLE_REST_MS)
    }

    pub fn with_rest_ms(after_ms: u64) -> Self {
        Self {
            visibility: OverlayVisibility::Visible,
            quiet_since: Instant::now(),
            after_ms,
        }
    }

    pub fn visibility(&self) -> OverlayVisibility {
        self.visibility
    }

    /// Whether the overlay is off screen and drawing nothing, whether it
    /// rested on its own or a control hid it.
    pub fn is_off_screen(&self) -> bool {
        self.visibility != OverlayVisibility::Visible
    }

    /// Moves the overlay to the state `control` asks for and reports whether a
    /// window has to be brought back: the overlay was off screen, and this
    /// control draws it or shows it. A `Hide` or a `Disable` never asks for
    /// that, so it leaves the overlay off screen instead of waking it.
    pub fn observe(&mut self, control: &CursorOverlayControl) -> bool {
        if !control.wakes_overlay() {
            self.hide();
            return false;
        }
        let waking = self.is_off_screen();
        self.visibility = OverlayVisibility::Visible;
        self.after_ms = control.rest_ms().unwrap_or(self.after_ms);
        waking
    }

    /// Takes the overlay off screen without a control asking for it, for a
    /// renderer that clears its own window.
    pub fn hide(&mut self) {
        self.visibility = OverlayVisibility::Hidden;
    }

    /// Records that the overlay has faded away on its own.
    pub fn rest(&mut self) {
        self.visibility = OverlayVisibility::Resting;
    }

    /// Starts the quiet period a rest is measured from. Only a visible overlay
    /// is timed, so a control that leaves it off screen leaves the clock alone
    /// and cannot restart a rest that has already happened.
    pub fn restart(&mut self) {
        if !self.is_off_screen() {
            self.quiet_since = Instant::now();
        }
    }

    /// How long an idle wait may last before the rest has to be checked. An
    /// overlay that is already off screen waits the whole tick: there is
    /// nothing to check until a control arrives.
    pub fn wait(&self, most: Duration) -> Duration {
        if self.is_off_screen() {
            return most;
        }
        rest_wait(self.after_ms, self.quiet_since.elapsed(), most)
    }

    /// Whether an idle tick should fade the overlay away now.
    pub fn is_due(&self) -> bool {
        !self.is_off_screen() && rest_is_due(self.after_ms, self.quiet_since.elapsed())
    }
}

impl Default for RestState {
    fn default() -> Self {
        Self::new()
    }
}
