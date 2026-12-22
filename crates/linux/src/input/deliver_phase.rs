//! The lifecycle of one physical input call as a table of edges. The table
//! is the model's `Next` for the phases the code has: a test compares every
//! phase pair against it.

use agent_desktop_core::AdapterError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Phase {
    Requested,
    Resolved,
    Planned,
    Prepared,
    InFlight,
    /// Raw input never reads the target's postcondition, so no call reaches
    /// this phase; the table keeps it because the model has it.
    #[cfg_attr(not(test), expect(dead_code))]
    Verified,
    Unverified,
    UnknownOrPartial,
    Releasing,
    Finished,
    Refused,
}

#[cfg(test)]
pub(crate) const PHASES: [Phase; 11] = [
    Phase::Requested,
    Phase::Resolved,
    Phase::Planned,
    Phase::Prepared,
    Phase::InFlight,
    Phase::Verified,
    Phase::Unverified,
    Phase::UnknownOrPartial,
    Phase::Releasing,
    Phase::Finished,
    Phase::Refused,
];

/// Whether a call in `from` may move to `to`.
pub(crate) fn advance(from: Phase, to: Phase) -> bool {
    use Phase::{
        Finished, InFlight, Planned, Prepared, Refused, Releasing, Requested, Resolved,
        UnknownOrPartial, Unverified, Verified,
    };
    matches!(
        (from, to),
        (Requested, Resolved)
            | (Resolved, Planned)
            | (Planned, Prepared | Refused)
            | (Prepared, InFlight | Finished | Refused)
            | (InFlight, Verified | Unverified | UnknownOrPartial)
            | (Verified | Unverified | UnknownOrPartial, Releasing)
            | (Releasing, Finished)
    )
}

/// One call's phase. A move the table does not have is an internal error: it
/// means the code took a step the model never checked.
#[derive(Debug)]
pub(crate) struct Lifecycle {
    phase: Phase,
}

impl Lifecycle {
    pub(crate) fn at(phase: Phase) -> Self {
        Self { phase }
    }

    pub(crate) fn phase(&self) -> Phase {
        self.phase
    }

    pub(crate) fn step(&mut self, to: Phase) -> Result<(), AdapterError> {
        if !advance(self.phase, to) {
            return Err(AdapterError::internal(format!(
                "The input delivery moved from {:?} to {to:?}, which the lifecycle does not have",
                self.phase
            )));
        }
        self.phase = to;
        Ok(())
    }
}

#[cfg(test)]
#[path = "deliver_phase_tests.rs"]
mod tests;
