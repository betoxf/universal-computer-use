use agent_desktop_core::{AdapterError, DeliverySemantics, ErrorCode, Point};
use serde_json::json;

use crate::tree::live_read::pointer_refusal::display_mapping;
use crate::tree::placement::Placement;
use crate::tree::placement::extents::{admits, pixel};
use crate::tree::placement::transform::{
    Calibration, Quarter, Space, SurfaceEpoch, Transform, Uncalibrated,
};

fn not_visible() -> AdapterError {
    AdapterError::new(
        ErrorCode::StaleRef,
        "The pointer point is outside the target's proven visible area",
    )
    .with_suggestion("Reveal the target and find it again before sending pointer input")
    .with_details(json!({
        "kind": "pointer_target_not_visible",
        "physical_delivery_started": false,
    }))
    .with_disposition(DeliverySemantics::not_delivered())
}

enum Aim {
    Offset((i32, i32), Quarter),
    Measured(Calibration),
}

impl Aim {
    fn logical(&self, device: (i32, i32)) -> Option<(i32, i32)> {
        match self {
            Self::Measured(calibration) => calibration.to_logical(device),
            Self::Offset(origin, scale) => Some(scale.unscale_point((
                device.0.checked_sub(origin.0)?,
                device.1.checked_sub(origin.1)?,
            ))),
        }
    }
}

fn aim_of(placed: &Placement) -> Result<Option<Aim>, AdapterError> {
    if let Some(origin) = placed.popup_origin {
        return Ok(Some(Aim::Offset(origin, Quarter::UNIT)));
    }
    let Some(window) = placed.x11 else {
        return match placed.transform {
            Some(Transform::Uncalibrated(reason)) => Err(display_mapping(reason)),
            _ => Ok(None),
        };
    };
    let calibration = match placed.transform {
        Some(Transform::Calibrated(calibration)) => calibration,
        Some(Transform::Uncalibrated(reason)) => return Err(display_mapping(reason)),
        None => return Err(display_mapping(Uncalibrated::NoNativeEvidence)),
    };
    if calibration.space() == Space::Window {
        return Ok(Some(Aim::Measured(calibration)));
    }
    Ok(Some(Aim::Offset(window.client_origin, calibration.scale())))
}

/// The point was aimed through one epoch. A fresh read of another epoch means
/// the window moved or rescaled since, and the point is no longer the target's.
pub(crate) fn require_aimed_epoch(
    aimed: Option<&SurfaceEpoch>,
    fresh: Option<&Transform>,
) -> Result<(), AdapterError> {
    match (aimed, fresh.and_then(Transform::calibration)) {
        (Some(aimed), Some(fresh)) if fresh.epoch() != *aimed => Err(not_visible()),
        _ => Ok(()),
    }
}

pub(crate) fn validate(
    point: &Point,
    placed: &Placement,
    has_container: bool,
) -> Result<(), AdapterError> {
    let hidden = placed.frame_iconified == Some(true) || placed.x11.is_some_and(|w| w.hidden);
    if hidden {
        return Err(not_visible());
    }
    let aim = aim_of(placed)?.ok_or_else(not_visible)?;
    let inside = || {
        let (node, frame) = (placed.node?, placed.frame?);
        let point = aim.logical(pixel(point.x, point.y)?)?;
        if !admits(node, point) || !admits(frame, point) {
            return None;
        }
        if has_container && !admits(placed.container?, point) {
            return None;
        }
        Some(())
    };
    inside().ok_or_else(not_visible)
}

#[cfg(test)]
#[path = "physical_aim_tests.rs"]
mod tests;
