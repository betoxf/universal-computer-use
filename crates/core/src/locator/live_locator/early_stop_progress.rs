use super::{EarlyStop, LocatorEvidence};

/// What one walk has read against its `EarlyStop`. A match without an element
/// token needs a full-window capture proof, so seeing one disables early stop.
#[derive(Debug, Default)]
pub struct EarlyStopProgress {
    matches_read: u32,
    stopped: bool,
    needs_full_proof: bool,
}

impl EarlyStopProgress {
    pub fn note(&mut self, stop: Option<&EarlyStop>, evidence: &LocatorEvidence) {
        let Some(stop) = stop else {
            return;
        };
        if !stop.is_match(evidence) {
            return;
        }
        if evidence.identifiers.element_token().is_none() {
            self.needs_full_proof = true;
            return;
        }
        self.matches_read += 1;
        self.stopped = !self.needs_full_proof && stop.reached(self.matches_read);
    }

    pub fn stopped(&self) -> bool {
        self.stopped
    }
}
