//! Native echo-paced typing for macOS: one prepared target, chunks posted
//! without a fixed settle, and a field read after each chunk.

use agent_desktop_core::actions::TypingMode;
use agent_desktop_core::typing::{EchoTransport, FieldObservation, TypingEvidence, TypingReport};
use agent_desktop_core::{AdapterError, Deadline, Effect, InteractionPolicy};

use crate::actions::DeliveryTracker;
use crate::actions::physical_keyboard::{
    focused_element_matches, lost_focus, owning_process, prepare_target, require_same_process,
};
use crate::input::keyboard;
use crate::system::process::process_identity::ProcessIdentity;
use crate::tree::AXElement;
use crate::tree::properties::echo_readback::ReadableProbe;

/// Whether this request should run echo pacing at all.
pub(crate) fn should_echo(mode: TypingMode, keyboard: bool) -> bool {
    mode == TypingMode::EchoPaced && keyboard
}

/// Whether a run ended before sending anything, so the blind sender still has
/// to type the text.
pub(crate) fn needs_blind_send(report: &TypingReport) -> bool {
    report.chunks == 0 && matches!(report.evidence, TypingEvidence::Unavailable)
}

/// The field and the process it belongs to, prepared once for a run.
pub(crate) struct PreparedTarget<'a> {
    element: &'a AXElement,
    identity: ProcessIdentity,
    policy: InteractionPolicy,
    deadline: Deadline,
    tracker: DeliveryTracker,
    probe: ReadableProbe,
}

pub(crate) fn prepare<'a>(
    element: &'a AXElement,
    policy: InteractionPolicy,
    deadline: Deadline,
) -> Result<Option<PreparedTarget<'a>>, AdapterError> {
    let Some(probe) = ReadableProbe::prepare(element, deadline) else {
        return Ok(None);
    };
    if policy.is_headed() {
        policy.require(Effect::FocusSteal, "keyboard input")?;
        let mut tracker = DeliveryTracker::default();
        let identity = match prepare_target(element, policy, deadline, &mut tracker) {
            Ok(identity) => identity,
            Err(error) => return Err(tracker.annotate(error)),
        };
        return Ok(Some(PreparedTarget {
            element,
            identity,
            policy,
            deadline,
            tracker,
            probe,
        }));
    }
    let identity = owning_process(element, deadline)?;
    require_same_process(identity)?;
    if !focused_element_matches(element, identity.pid(), deadline)? {
        return Err(lost_focus());
    }
    Ok(Some(PreparedTarget {
        element,
        identity,
        policy,
        deadline,
        tracker: DeliveryTracker::default(),
        probe,
    }))
}

impl PreparedTarget<'_> {
    pub(crate) fn annotate(&self, error: AdapterError) -> AdapterError {
        self.tracker.annotate(error)
    }

    fn recheck_headed(&self) -> Result<(), AdapterError> {
        require_same_process(self.identity)?;
        crate::system::focus::verify_app_focused(self.identity.pid(), self.deadline)?;
        if focused_element_matches(self.element, self.identity.pid(), self.deadline)? {
            Ok(())
        } else {
            Err(lost_focus())
        }
    }

    fn recheck_focused(&self) -> Result<(), AdapterError> {
        require_same_process(self.identity)?;
        if focused_element_matches(self.element, self.identity.pid(), self.deadline)? {
            Ok(())
        } else {
            Err(lost_focus())
        }
    }
}

impl EchoTransport for PreparedTarget<'_> {
    fn send(&mut self, text: &str) -> Result<(), AdapterError> {
        let checked = if self.policy.is_headed() {
            self.recheck_headed()
        } else {
            self.recheck_focused()
        };
        checked.map_err(|error| self.tracker.annotate(error))?;
        if self.deadline.is_expired() {
            return Err(self.tracker.annotate(self.deadline.timeout_error()));
        }
        let pieces = keyboard::text_chunks(text).map_err(|error| self.tracker.annotate(error))?;
        let pid = self.identity.pid();
        for piece in &pieces {
            keyboard::post_unicode_chunk(piece, pid, self.deadline, &mut self.tracker)?;
        }
        Ok(())
    }

    fn observe(&mut self) -> FieldObservation {
        self.probe.observe(self.element, self.deadline)
    }
}

#[cfg(test)]
#[path = "echo_typing_tests.rs"]
mod tests;
