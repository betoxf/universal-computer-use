use agent_desktop_core::{AdapterError, DeliverySemantics};

use crate::input::physical::frame_active;

#[derive(Debug, Default)]
pub(crate) struct ReleaseState {
    armed: bool,
    delivered: u32,
    started: bool,
}

impl ReleaseState {
    pub(crate) fn resumed(delivered: u32, armed: bool) -> Self {
        Self {
            armed,
            delivered,
            started: delivered > 0,
        }
    }

    pub(crate) fn arm(&mut self) {
        self.armed = true;
    }

    pub(crate) fn disarm(&mut self) {
        self.armed = false;
    }

    pub(crate) fn mark_delivered(&mut self) {
        self.started = true;
        self.delivered = self.delivered.saturating_add(1);
    }

    pub(crate) fn mark_started(&mut self) {
        self.started = true;
    }

    pub(crate) fn delivered(&self) -> u32 {
        self.delivered
    }

    pub(crate) fn should_release(&self) -> bool {
        self.armed
    }

    pub(crate) fn enrich_error(&self, error: AdapterError, suggestion: &str) -> AdapterError {
        let started = self.started
            || error
                .details
                .as_ref()
                .is_some_and(|details| details["physical_delivery_started"] == true);
        if self.delivered == 0 && !started {
            return error.with_disposition(DeliverySemantics::not_delivered());
        }
        let mut details = error
            .details
            .clone()
            .unwrap_or_else(|| serde_json::json!({}));
        if let Some(map) = details.as_object_mut() {
            map.insert("physical_delivery_started".into(), started.into());
            map.insert("delivered_events".into(), self.delivered.into());
        }
        let disposition =
            if self.delivered == 0 || error.disposition == DeliverySemantics::uncertain() {
                DeliverySemantics::uncertain()
            } else {
                DeliverySemantics::delivered_unverified()
            };
        let enriched = error
            .with_disposition(disposition)
            .with_details(details)
            .with_suggestion(suggestion);
        if frame_active::is_focus_gate(&enriched) {
            return frame_active::focus_lost(enriched);
        }
        enriched
    }
}

/// Records on an error that a release of held input was posted, and whether
/// the server answered it. Called only after the release went out.
pub(crate) fn with_emergency_release(error: AdapterError, acknowledged: bool) -> AdapterError {
    let mut details = error
        .details
        .clone()
        .unwrap_or_else(|| serde_json::json!({}));
    if let Some(map) = details.as_object_mut() {
        map.insert("emergency_release_posted".into(), true.into());
        map.insert("emergency_release_acknowledged".into(), acknowledged.into());
    }
    error.with_details(details)
}

#[cfg(test)]
#[path = "release_state_tests.rs"]
mod tests;
