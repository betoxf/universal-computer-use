//! How a Wayland delivery that stopped part way reports what was sent.

use agent_desktop_core::{AdapterError, DeliverySemantics};
use serde_json::json;

use super::edge_send::Batch;
use super::sink::Edge;
use super::virtual_keymap::modifier_of;
use crate::input::physical::frame_active;

#[derive(Default)]
pub(super) struct Progress {
    pub(super) events: u32,
    pub(super) emitted: bool,
    pub(super) keyboard: bool,
}

pub(super) fn with_fields(error: AdapterError, fields: serde_json::Value) -> AdapterError {
    let mut details = error.details.clone().unwrap_or_else(|| json!({}));
    if let (Some(map), Some(extra)) = (details.as_object_mut(), fields.as_object()) {
        map.extend(
            extra
                .iter()
                .map(|(key, value)| (key.clone(), value.clone())),
        );
    }
    error.with_details(details)
}

pub(crate) fn with_progress(mut error: AdapterError, delivered_events: u32) -> AdapterError {
    if delivered_events > 0 || error.disposition == DeliverySemantics::uncertain() {
        if frame_active::is_focus_gate(&error) {
            error = frame_active::focus_lost(error);
        } else {
            error.message = if delivered_events == 0 {
                "A keyboard event was attempted but its delivery could not be confirmed".to_owned()
            } else {
                format!(
                    "At least {delivered_events} keyboard events were confirmed before Wayland delivery stopped (including any bootstrap keys); further delivery is uncertain"
                )
            };
            error.suggestion = Some(
                "Read the target's state before retrying; keyboard input may already have been sent"
                    .to_owned(),
            );
        }
        return with_fields(
            error,
            json!({
                "physical_delivery_started": true,
                "delivered_events": delivered_events,
            }),
        )
        .with_disposition(DeliverySemantics::uncertain());
    }
    if error.disposition != DeliverySemantics::Unknown {
        return error;
    }
    with_fields(error, json!({ "physical_delivery_started": false }))
        .with_disposition(DeliverySemantics::not_delivered())
}

pub(crate) fn pointer_progress(
    error: AdapterError,
    disposition: DeliverySemantics,
) -> AdapterError {
    with_fields(error, json!({ "physical_delivery_started": true }))
        .with_disposition(disposition)
        .with_suggestion("Inspect the target with 'snapshot' before retrying; some physical input may already have been delivered")
}

pub(super) fn attempted(error: AdapterError, progress: &Progress) -> AdapterError {
    if error.disposition != DeliverySemantics::Unknown {
        return error;
    }
    if !progress.keyboard {
        return pointer_progress(error, DeliverySemantics::uncertain());
    }
    with_fields(
        error,
        json!({
            "physical_delivery_started": true,
            "delivered_events": progress.events,
        }),
    )
    .with_disposition(DeliverySemantics::uncertain())
}

pub(super) fn shaped(error: AdapterError, progress: &Progress) -> AdapterError {
    if progress.keyboard {
        return with_progress(error, progress.events);
    }
    if progress.emitted && error.disposition != DeliverySemantics::uncertain() {
        return pointer_progress(error, DeliverySemantics::delivered_unverified());
    }
    error
}

/// Whether a plan sends a key other than a modifier, which is the only kind
/// that needs the shift lead before it.
pub(crate) fn types_keys(batches: &[Batch]) -> bool {
    batches
        .iter()
        .flat_map(|batch| &batch.edges)
        .any(|edge| matches!(edge, Edge::Key { keysym, .. } if modifier_of(*keysym).is_none()))
}
