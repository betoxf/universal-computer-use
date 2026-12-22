//! The mapping of a desktop point to the output that receives it, and the
//! refusals of a pointer that cannot be aimed. Every refusal is raised before
//! any event is sent.

use agent_desktop_core::{AdapterError, DeliverySemantics, ErrorCode, Point};
use serde_json::json;

use crate::system::display::wayland_outputs::{OutputLayout, PointError};
use crate::tree::live_read::pointer_refusal::display_mapping;
use crate::tree::placement::transform::Uncalibrated;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Aim {
    pub(crate) output: String,
    pub(crate) local: Point,
}

fn refused(error: AdapterError, cause: &str) -> AdapterError {
    let mut details = error.details.clone().unwrap_or_else(|| json!({}));
    details["physical_delivery_started"] = false.into();
    details["cause"] = cause.into();
    error
        .with_details(details)
        .with_disposition(DeliverySemantics::not_delivered())
}

pub(crate) fn mapping_unavailable() -> AdapterError {
    let mut error = refused(
        AdapterError::new(
            ErrorCode::ActionNotSupported,
            "The compositor gives no output positions, so a screen point cannot be mapped to an output",
        )
        .with_suggestion("Use a semantic action, or run the app in a sandbox whose output layout is known"),
        "no_output_positions",
    );
    if let Some(details) = error.details.as_mut() {
        details["reason"] = "display_mapping".into();
    }
    error
}

pub(crate) fn aim_at(layout: &OutputLayout, point: &Point) -> Result<Aim, AdapterError> {
    point.validate()?;
    let point = point.clone().pixel();
    let output = layout
        .output_at(point.x as i32, point.y as i32)
        .map_err(|error| match error {
            PointError::MappingUnavailable => mapping_unavailable(),
            PointError::OutsideEveryOutput => refused(
                AdapterError::new(
                    ErrorCode::ActionFailed,
                    "The point lies outside every output of the session",
                )
                .with_suggestion(
                    "Read the display list with 'list-displays' and pick a point inside one",
                ),
                "point_outside_output",
            ),
        })?;
    Ok(Aim {
        output: output.name.clone(),
        local: Point {
            x: point.x - f64::from(output.x),
            y: point.y - f64::from(output.y),
        },
    })
}

pub(crate) fn spans_outputs() -> AdapterError {
    refused(
        AdapterError::new(
            ErrorCode::ActionNotSupported,
            "The gesture crosses from one output to another, which one virtual pointer cannot do",
        )
        .with_suggestion("Keep both ends of the gesture on one output"),
        "gesture_spans_outputs",
    )
}

/// The refusal of a click aimed at an element. The accessibility extents of a
/// native Wayland surface map to compositor coordinates only where the surface
/// transform was calibrated, and the U13 reason says why it was not.
pub(crate) fn uncalibrated_surface(what: &'static str, reason: Uncalibrated) -> AdapterError {
    display_mapping(reason).with_suggestion(format!(
        "{what} at an element needs a measured display mapping, and this Wayland surface has none. Use the semantic action on the element, click a screen point with 'mouse-click', or run the app in a sandbox where the mapping is measured"
    ))
}

#[cfg(test)]
#[path = "pointer_map_tests.rs"]
mod tests;
