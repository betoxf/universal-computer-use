//! The settle that follows renderer accessibility activation.
//!
//! The activation attribute reads back as enabled long before the renderer has
//! page content, so the settle watches the web surface itself: it probes with a
//! short backoff, then confirms a populated surface with a matching observation
//! before letting the caller read the tree.

use crate::tree::AXElement;
use agent_desktop_core::Deadline;
use std::time::Duration;

const BACKOFF: [Duration; 5] = [
    Duration::from_millis(15),
    Duration::from_millis(25),
    Duration::from_millis(40),
    Duration::from_millis(60),
    Duration::from_millis(100),
];
const STABILIZE_BEAT: Duration = Duration::from_millis(20);

/// What the settle asks of the caller after one observation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SettleStep {
    /// Pause this long before observing the web surface again.
    ProbeAfter(Duration),
    /// The published surface is populated and stable.
    Ready,
}

/// Decides how long to wait between observations of the web surface and when a
/// populated surface has stopped changing. Pure: it never sleeps itself.
pub(crate) struct SettleState {
    slow_probes: usize,
    populated: Option<usize>,
}

impl SettleState {
    pub(crate) fn new() -> Self {
        Self {
            slow_probes: 0,
            populated: None,
        }
    }

    /// Folds one observation into the settle: an unpopulated surface climbs the
    /// backoff, and a populated surface settles once two consecutive
    /// observations report the same non-zero child count.
    pub(crate) fn observe(&mut self, probe: Option<usize>) -> SettleStep {
        let Some(count) = probe.filter(|count| *count > 0) else {
            self.populated = None;
            return SettleStep::ProbeAfter(self.next_backoff());
        };
        if self.populated == Some(count) {
            SettleStep::Ready
        } else {
            self.populated = Some(count);
            SettleStep::ProbeAfter(STABILIZE_BEAT)
        }
    }

    fn next_backoff(&mut self) -> Duration {
        let delay = BACKOFF[self.slow_probes.min(BACKOFF.len() - 1)];
        self.slow_probes = self.slow_probes.saturating_add(1);
        delay
    }
}

/// Holds the caller until the renderer publishes a populated, stable web
/// surface or the settle cap passes, whichever comes first.
pub(crate) fn wait_for_enhanced_readiness(application: &AXElement, deadline: Deadline) {
    let settle = deadline.capped(super::ENHANCED_SETTLE_CAP);
    let mut state = SettleState::new();
    while !settle.is_expired() {
        let probe = super::renderer_web_surface::web_surface_child_count(application, settle);
        match state.observe(probe) {
            SettleStep::Ready => return,
            SettleStep::ProbeAfter(pause) => std::thread::sleep(pause.min(settle.remaining())),
        }
    }
}

#[cfg(test)]
#[path = "renderer_readiness_tests.rs"]
mod tests;
